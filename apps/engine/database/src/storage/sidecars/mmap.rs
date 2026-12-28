//! Memory-mapped file helpers backing the collection record store.
use std::fs::File;

use memmap2::{MmapMut, MmapOptions};
use piramid_core::error::Result;

pub fn ensure_file_size(file: &File, min_bytes: u64) -> Result<()> {
    let current_bytes = file.metadata()?.len();
    if current_bytes < min_bytes {
        file.set_len(min_bytes)?;
    }
    Ok(())
}

/// Creates a mutable memory map over a file. Call [ensure_file_size] first.
#[allow(unsafe_code)]
pub fn create_mmap(file: &File) -> Result<MmapMut> {
    // SAFETY: the caller holds exclusive ownership of the file for the life of the mapping.
    unsafe { Ok(MmapOptions::new().map_mut(file)?) }
}

pub fn grow_mmap_if_needed(
    mmap: &mut Option<MmapMut>,
    file: &File,
    required_bytes: u64,
) -> Result<()> {
    let current_bytes = mapped_or_file_len(mmap.as_deref(), file)?;
    if required_bytes > current_bytes {
        // double it and not just "as much as we need". otherwise every single insert has to
        // unmap, grow and map again. with doubling that happens less and less often.
        let new_bytes = required_bytes.saturating_mul(2);
        if mmap.is_some() {
            // first let go of the old map, then grow the file, then map it new.
            drop(mmap.take());
            file.set_len(new_bytes)?;
            *mmap = Some(create_mmap(file)?);
        } else {
            file.set_len(new_bytes)?;
        }
    }
    Ok(())
}

/// Bytes currently addressable: the length of the mapping, or of the file when there is none.
pub fn mapped_or_file_len(mmap: Option<&[u8]>, file: &File) -> Result<u64> {
    match mmap {
        Some(mmap) => Ok(mmap.len() as u64),
        None => Ok(file.metadata()?.len()),
    }
}
