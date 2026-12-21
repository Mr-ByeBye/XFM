//! Volume metadata for folder size, trash and mounted shares.
use std::{
    collections::HashSet,
    ffi::OsStr,
    io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};
pub(super) fn mounts() -> io::Result<Vec<(PathBuf, u32)>> {
    let mut count = 32;
    while count <= 8192 {
        let mut rows = Vec::<libc::statfs>::with_capacity(count);
        // SAFETY: only the initialized prefix of the private buffer is read. No pointers escape this scope.
        let used = unsafe {
            libc::getfsstat(
                rows.as_mut_ptr(),
                (count * size_of::<libc::statfs>()) as i32,
                libc::MNT_NOWAIT,
            )
        };
        if used < 0 {
            return Err(io::Error::last_os_error());
        }
        if used as usize >= count {
            count *= 2;
            continue;
        }
        unsafe { rows.set_len(used as usize) };
        return Ok(rows
            .iter()
            .map(|v| {
                let name: Vec<u8> = v
                    .f_mntonname
                    .iter()
                    .take_while(|n| **n != 0)
                    .map(|n| *n as u8)
                    .collect();
                (PathBuf::from(OsStr::from_bytes(&name)), v.f_flags)
            })
            .collect());
    }
    Err(io::ErrorKind::OutOfMemory.into())
}
pub(super) fn boundaries() -> io::Result<HashSet<PathBuf>> {
    Ok(mounts()?.into_iter().map(|(p, _)| p).collect())
}
pub(super) fn identity(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let local = mounts()
        .ok()?
        .into_iter()
        .filter(|(p, _)| path.starts_with(p))
        .max_by_key(|(p, _)| p.as_os_str().len())?
        .1
        & libc::MNT_LOCAL as u32
        != 0;
    if !local {
        return None;
    }
    Some(std::fs::symlink_metadata(path).ok()?.dev().to_string())
}
