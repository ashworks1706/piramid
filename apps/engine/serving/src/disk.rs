//! Filesystem capacity probing, the one unsafe site in piramid-serving.

// how much space is left? rust has nothing for this in its standard library, so we ask the
// operating system directly in c. thats why its unsafe, and why its alone in its own small file.

use piramid_core::error::Result;

/// Size and free space of one filesystem, in bytes. Both are None off Unix.
#[derive(Debug, Default, Clone, Copy)]
pub struct DiskSpace {
    /// Size of the filesystem.
    pub total_bytes: Option<u64>,
    /// Bytes this process may still write.
    pub available_bytes: Option<u64>,
}

/// Available bytes on the filesystem backing path.
pub fn free_bytes(path: &str) -> Result<Option<u64>> {
    read_space(path).map(|space| space.available_bytes)
}

/// Size and free space of the filesystem backing path.
#[cfg(target_family = "unix")]
pub fn read_space(path: &str) -> Result<DiskSpace> {
    use piramid_core::error::ServerError;

    let c_path = std::ffi::CString::new(path)
        .map_err(|_| ServerError::Internal("data_dir contains an interior NUL byte".into()))?;

    // SAFETY: statvfs(3) fills every field before it is read, and c_path outlives the call.
    #[allow(unsafe_code)]
    let (status, stat) = unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        let status = libc::statvfs(c_path.as_ptr(), &mut stat);
        (status, stat)
    };
    // c has no Result. 0 means it worked, and for everything else the reason is in errno.
    if status != 0 {
        return Err(std::io::Error::last_os_error().into());
    }

    // fsblkcnt_t and f_frsize are u64 on Linux and narrower on other targets.
    #[allow(clippy::unnecessary_cast)]
    let (block_bytes, total_blocks, available_blocks) = (
        stat.f_frsize as u64,
        stat.f_blocks as u64,
        stat.f_bavail as u64,
    );
    Ok(DiskSpace {
        total_bytes: Some(total_blocks.saturating_mul(block_bytes)),
        available_bytes: Some(available_blocks.saturating_mul(block_bytes)),
    })
}

/// Reports nothing: this platform has no statvfs.
#[cfg(not(target_family = "unix"))]
pub fn read_space(_path: &str) -> Result<DiskSpace> {
    Ok(DiskSpace::default())
}
