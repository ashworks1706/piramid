//! Faulting pages in before first use, whichever way the bytes are read.

// the first read of a file is slow, because it comes from the disk. so read everything once at
// the start and throw it away. now the os has it in memory, and the first real query is not the
// unlucky one.

use std::fs;
use std::io::{BufReader, Read};

use memmap2::MmapMut;
use piramid_core::error::Result;

/// Bytes read per call when warming a file.
const READ_BYTES: usize = 4 * 1024 * 1024;

/// Bytes the operating system loads at once.
const PAGE_BYTES: usize = 4096;

/// Reads a file front to back so its pages are resident before first use.
pub fn warm_file(path: &str) -> Result<()> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let mut reader = BufReader::new(file);
    let mut buffer = vec![0u8; READ_BYTES];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        std::hint::black_box(&buffer[..read]);
    }
    Ok(())
}

/// Touch each page of the mmap to fault it into memory.
pub(crate) fn warm_mmap(mmap: &MmapMut) {
    // one byte per page is enough, the os always loads the whole 4 KB page. and black_box is
    // there so the compiler doesnt say "you never use this" and removes the read.
    for offset in (0..mmap.len()).step_by(PAGE_BYTES) {
        std::hint::black_box(mmap[offset]);
    }
    // The stride can skip the tail page.
    if let Some(last) = mmap.last() {
        std::hint::black_box(*last);
    }
}
