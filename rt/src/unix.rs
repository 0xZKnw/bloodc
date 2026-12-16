use super::*;
use std::os::unix::fs::{symlink, PermissionsExt};
pub fn invoke(op: &str, args: V) -> io::Result<V> {
    let args = access(args, |o| if let Obj::L(v) = o { v.clone() } else { vec![] });
    let bad = || io::Error::from(io::ErrorKind::InvalidInput);
    match (op, args.as_slice()) {
        ("unix.chmod", [path, mode]) => {
            fs::set_permissions(text(*path), fs::Permissions::from_mode(*mode as u32))?
        }
        ("unix.symlink", [target, link]) => symlink(text(*target), text(*link))?,
        ("unix.utimensat", [fd, path, times, flags]) => {
            let path = CString::new(text(*path)).map_err(|_| bad())?;
            let value = |key| {
                let v = get(*times, key);
                if v >= H {
                    Err(bad())
                } else {
                    Ok(v as i64)
                }
            };
            let ts = [
                libc::timespec {
                    tv_sec: value("atime_sec")?,
                    tv_nsec: value("atime_nsec")?,
                },
                libc::timespec {
                    tv_sec: value("mtime_sec")?,
                    tv_nsec: value("mtime_nsec")?,
                },
            ];
            // Both pointers are live for the duration of the synchronous call.
            if unsafe { libc::utimensat(*fd as i32, path.as_ptr(), ts.as_ptr(), *flags as i32) }
                != 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        _ => return Err(bad()),
    }
    Ok(0)
}
