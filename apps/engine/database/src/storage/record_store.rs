//! The append-only data file documents are written to and read from.

// append only: we never change something in the middle, we only write at the end. a document
// changed? write the new version at the end and point to that one. the old one stays there as
// garbage until compaction cleans up.
//
// why so wasteful? because its simple and safe. if we crash in the middle of a write, the old
// version is still there, untouched.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};

use memmap2::MmapMut;
use piramid_core::config::CollectionConfig;
use piramid_core::error::{Result, StorageError};
use piramid_core::Document;
use uuid::Uuid;

use crate::storage::codec;
use crate::storage::sidecars::{
    create_mmap, ensure_file_size, grow_mmap_if_needed, mapped_or_file_len, warm_mmap, EntryPointer,
};

/// Size a new data file starts with when it is not memory-mapped.
const UNMAPPED_INITIAL_BYTES: u64 = 1024 * 1024;

/// A collection's data file, memory-mapped when the configuration allows.
pub struct RecordStore {
    data_file: File,
    // mmap = the file looks like normal memory. we write to a slice and the os brings it to the
    // disk when it has time.
    mmap: Option<MmapMut>,
    // the file is bigger than whats in it, so "end of the file" is not where we write. we
    // remember the real end ourselves.
    append_cursor: u64,
}

impl RecordStore {
    /// Open or create the data file at path, appending after the furthest record in offsets.
    pub fn open(
        path: &str,
        config: &CollectionConfig,
        offsets: &HashMap<Uuid, EntryPointer>,
    ) -> Result<Self> {
        let data_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;

        let initial_bytes = initial_bytes(config);
        ensure_file_size(&data_file, initial_bytes)?;

        let mmap = if config.memory.use_mmap {
            Some(create_mmap(&data_file)?)
        } else {
            None
        };

        Ok(Self {
            data_file,
            mmap,
            append_cursor: end_of_records(offsets),
        })
    }

    /// Write bytes at the end of the file and return where they landed.
    pub fn append(&mut self, bytes: &[u8]) -> Result<EntryPointer> {
        let length = record_length(bytes.len())?;
        let offset = self.append_cursor;
        let required_bytes = offset + u64::from(length);
        grow_mmap_if_needed(&mut self.mmap, &self.data_file, required_bytes)?;
        self.write_at(offset, bytes)?;
        self.append_cursor = required_bytes;
        Ok(EntryPointer::new(offset, length))
    }

    /// Encodes a document to the bytes it is stored as; errors if a pointer could not address them.
    pub fn encode_document(document: &Document) -> Result<Vec<u8>> {
        let bytes = codec::encode(document)?;
        record_length(bytes.len())?;
        Ok(bytes)
    }

    // same as append, but the file grows once for the whole batch and not a little bit for every
    // document.
    /// Write the bytes of each document at the end of the file, in order, and return where each landed.
    pub fn append_batch(&mut self, documents: &[(Uuid, Vec<u8>)]) -> Result<Vec<EntryPointer>> {
        let lengths = documents
            .iter()
            .map(|(_, bytes)| record_length(bytes.len()))
            .collect::<Result<Vec<u32>>>()?;
        let total_bytes: u64 = lengths.iter().copied().map(u64::from).sum();
        let required_bytes = self.append_cursor + total_bytes;
        grow_mmap_if_needed(&mut self.mmap, &self.data_file, required_bytes)?;

        let mut pointers = Vec::with_capacity(documents.len());
        for ((_, bytes), length) in documents.iter().zip(lengths) {
            let offset = self.append_cursor;
            self.write_at(offset, bytes)?;
            self.append_cursor += u64::from(length);
            pointers.push(EntryPointer::new(offset, length));
        }
        Ok(pointers)
    }

    /// Read and decode the document at pointer.
    pub fn read_document(&self, pointer: &EntryPointer) -> Result<Document> {
        let bytes = self.read_bytes(pointer).map_err(|error| {
            StorageError::ReadFailed(format!(
                "failed to read document at offset {} length {}: {error}",
                pointer.offset, pointer.length
            ))
        })?;
        codec::decode(&bytes).map_err(|error| {
            StorageError::CorruptedData(format!(
                "failed to decode document at offset {} length {}: {error}",
                pointer.offset, pointer.length
            ))
            .into()
        })
    }

    /// Offset one past the last byte written.
    pub fn used_bytes(&self) -> u64 {
        self.append_cursor
    }

    /// Length of the mapping, or of the file when it is not mapped.
    pub fn mapped_len(&self) -> Result<usize> {
        Ok(mapped_or_file_len(self.mmap.as_deref(), &self.data_file)? as usize)
    }

    /// Fault the mapped file into the page cache. Does nothing when it is not mapped.
    pub fn warm_page_cache(&self) {
        if let Some(mmap) = self.mmap.as_ref() {
            warm_mmap(mmap);
        }
    }

    /// Flush the mapping and fsync the file.
    pub fn sync(&self) -> Result<()> {
        if let Some(mmap) = self.mmap.as_ref() {
            mmap.flush()?;
        }
        self.data_file.sync_all()?;
        Ok(())
    }

    fn read_bytes(&self, pointer: &EntryPointer) -> Result<Vec<u8>> {
        let offset = pointer.offset as usize;
        let length = pointer.length as usize;
        if let Some(mmap) = self.mmap.as_ref() {
            return match offset.checked_add(length).filter(|&end| end <= mmap.len()) {
                Some(end) => Ok(mmap[offset..end].to_vec()),
                None => Err(StorageError::CorruptedData(format!(
                    "pointer offset {offset} length {length} lies outside the {} byte mapping",
                    mmap.len()
                ))
                .into()),
            };
        }

        let mut file = self.data_file.try_clone()?;
        let mut buffer = vec![0u8; length];
        file.seek(SeekFrom::Start(pointer.offset))?;
        file.read_exact(&mut buffer)?;
        Ok(buffer)
    }

    fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<()> {
        if let Some(mmap) = self.mmap.as_mut() {
            let start = offset as usize;
            let end = start + bytes.len();
            mmap[start..end].copy_from_slice(bytes);
        } else {
            self.data_file.seek(SeekFrom::Start(offset))?;
            self.data_file.write_all(bytes)?;
        }
        Ok(())
    }
}

/// The length of a record as a pointer stores it, or an error when it does not fit in a u32.
pub fn record_length(bytes: usize) -> Result<u32> {
    u32::try_from(bytes).map_err(|_| {
        StorageError::InvalidVectorData("encoded document exceeds 4 GiB".into()).into()
    })
}

// after a restart nobody tells us where the end was. but we know where every document is, so the
// end of the furthest one is it.
fn end_of_records(offsets: &HashMap<Uuid, EntryPointer>) -> u64 {
    offsets
        .values()
        .map(|pointer| pointer.offset + u64::from(pointer.length))
        .max()
        .unwrap_or(0)
}

fn initial_bytes(config: &CollectionConfig) -> u64 {
    if config.memory.use_mmap {
        config.memory.initial_mmap_size as u64
    } else {
        UNMAPPED_INITIAL_BYTES
    }
}
