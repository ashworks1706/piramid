//! File replacement that survives a crash: every rename is followed by a sync of its directory.

use std::fs;
use std::path::Path;

use piramid_core::error::Result;

/// Fsync the directory holding path.
pub(crate) fn sync_parent_dir(path: &str) -> Result<()> {
    let parent = match Path::new(path).parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

// the thing i didnt know: the name of a file is saved in the folder, not in the file. so if you
// only sync the file, the rename itself can still get lost. thats why we sync the folder too.
/// Rename from over to and sync the directory, so the rename is durable once this returns.
pub(crate) fn replace_file(from: &str, to: &str) -> Result<()> {
    fs::rename(from, to)?;
    sync_parent_dir(to)
}

/// Path of the temporary file [write_atomic] writes before renaming it over path.
pub(crate) fn tmp_path(path: &str) -> String {
    format!("{path}.tmp")
}

// the bad way: open the file, write over it, crash in the middle -> half old, half new, all
// broken.
// the good way:
// 1. write everything to a second file (x.tmp)
// 2. fsync, so its really there
// 3. rename it over the old one
// a rename happens completely or not at all. so at every moment there is one good file.
/// Replaces the file at path atomically, so a crash leaves either the old or the new bytes.
pub(crate) fn write_atomic(path: &str, bytes: &[u8]) -> Result<()> {
    let tmp_path = tmp_path(path);
    let file = fs::File::create(&tmp_path)?;
    std::io::Write::write_all(&mut &file, bytes)?;
    file.sync_all()?;
    drop(file);
    replace_file(&tmp_path, path)
}

/// Remove path, treating a missing file as removed.
pub(crate) fn remove_if_present(path: &str) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}
