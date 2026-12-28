//! Write-ahead log: one JSON entry per line, each with a monotonic sequence number.

// WAL = write ahead log. its a diary: first write down what you are going to do, then do it. if
// the power goes out in the middle, open the diary and do the last lines again.
//
// json and one line each, so you can just open it and read it.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::PathBuf;

use super::entry::WalEntry;
use piramid_core::error::Result;
#[derive(serde::Serialize, serde::Deserialize, Debug)]
struct WalHeader {
    version: u32,
}

const WAL_VERSION: u32 = 1;

/// A collection's write-ahead log file, or a stand-in that writes nothing when logging is off.
pub struct Wal {
    file: Option<BufWriter<File>>,
    path: PathBuf,
    /// Sequence number the next logged entry receives.
    pub next_seq: u64,
    // flush = give it to the os. fsync = wait until its really on the disk. with only a flush, a
    // crash of our program loses nothing, but a power cut can lose the last entries. fsync is
    // safe for that too, but every single write waits for the disk.
    /// Calls fsync after every entry.
    sync_on_write: bool,
}

impl Wal {
    /// Create a WAL writer starting at the provided sequence.
    pub fn new(path: PathBuf, next_seq: u64, sync_on_write: bool) -> Result<Self> {
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let mut wal = Wal {
            file: Some(BufWriter::new(file)),
            path,
            next_seq,
            sync_on_write,
        };
        wal.ensure_header()?;
        Ok(wal)
    }

    /// A WAL that writes nothing, used when logging is disabled.
    pub fn disabled(path: PathBuf, next_seq: u64) -> Self {
        Wal {
            file: None,
            path,
            next_seq,
            sync_on_write: false,
        }
    }

    /// Bytes currently on disk, or None when logging is disabled.
    pub fn size_bytes(&self) -> Result<Option<u64>> {
        if self.file.is_none() {
            return Ok(None);
        }
        Ok(Some(std::fs::metadata(&self.path)?.len()))
    }

    // every entry has a number that only goes up. the last checkpoint says "everything until 120
    // is saved", so start at 121.
    /// Replay entries with a seq greater than min_seq.
    pub fn replay(&self, min_seq: u64) -> Result<Vec<WalEntry>> {
        if self.file.is_none() {
            return Ok(Vec::new());
        }

        let file = File::open(&self.path)?;
        let reader = BufReader::new(file);
        let mut entries = Vec::new();

        for line in reader.lines() {
            let line = line?;
            if line.is_empty() {
                continue;
            }
            if let Ok(header) = serde_json::from_str::<WalHeader>(&line) {
                if header.version != WAL_VERSION {
                    return Err(piramid_core::error::PiramidError::other(format!(
                        "Unsupported WAL version {}, expected {}",
                        header.version, WAL_VERSION
                    )));
                }
                continue;
            }
            let entry: WalEntry = serde_json::from_str(&line)?;
            let entry_seq = match &entry {
                WalEntry::Insert { seq, .. }
                | WalEntry::Update { seq, .. }
                | WalEntry::Delete { seq, .. }
                | WalEntry::Checkpoint { seq, .. } => *seq,
            };
            if entry_seq <= min_seq {
                continue;
            }
            entries.push(entry);
        }

        Ok(entries)
    }

    /// Appends an entry, assigning it the next sequence number.
    pub fn log(&mut self, entry: &mut WalEntry) -> Result<()> {
        match entry {
            WalEntry::Insert { seq, .. }
            | WalEntry::Update { seq, .. }
            | WalEntry::Delete { seq, .. }
            | WalEntry::Checkpoint { seq, .. } => {
                *seq = self.next_seq;
            }
        }
        if let Some(file) = &mut self.file {
            let json = serde_json::to_string(entry)?;
            writeln!(file, "{json}")?;
            file.flush()?;
            if self.sync_on_write {
                file.get_ref().sync_all()?;
            }
        }
        self.next_seq += 1;
        Ok(())
    }

    /// Append a checkpoint entry stamped with timestamp.
    pub fn checkpoint(&mut self, timestamp: u64) -> Result<()> {
        let mut entry = WalEntry::Checkpoint { timestamp, seq: 0 };
        self.log(&mut entry)?;
        Ok(())
    }

    // everything in here is saved somewhere else now, so the diary can start with an empty page.
    // otherwise it grows forever and every start replays the whole life of the collection.
    /// Truncates the log and starts again. Safe only after a checkpoint.
    pub fn rotate(&mut self) -> Result<()> {
        if self.file.is_none() {
            return Ok(());
        }
        drop(self.file.take());
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&self.path)?;
        file.sync_all()?;
        self.file = Some(BufWriter::new(file));
        self.ensure_header()?;
        Ok(())
    }

    /// Drain buffered entries to the kernel without fsync.
    pub fn flush(&mut self) -> Result<()> {
        if let Some(file) = &mut self.file {
            file.flush()?;
        }
        Ok(())
    }

    /// Writes the version header if the file is empty.
    fn ensure_header(&mut self) -> Result<()> {
        if self.file.is_none() {
            return Ok(());
        }
        let metadata = std::fs::metadata(&self.path)?;
        if metadata.len() == 0 {
            if let Some(writer) = &mut self.file {
                let header = WalHeader {
                    version: WAL_VERSION,
                };
                let json = serde_json::to_string(&header)?;
                writeln!(writer, "{json}")?;
                writer.flush()?;
            }
        }
        Ok(())
    }
}
