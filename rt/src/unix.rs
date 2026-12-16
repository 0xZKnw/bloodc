use super::*;
use std::os::unix::fs::{symlink, PermissionsExt};
pub fn invoke(op: &str, args: &[V]) -> io::Result<V> {
    let bad = || io::Error::from(io::ErrorKind::InvalidInput);
    match (op, args) {
        ("llistxattr", [path, dst]) => return xattr(*path, None, *dst),
        ("lgetxattr", [path, key, dst]) => return xattr(*path, Some(*key), *dst),
        ("arc4random", []) => {
            let mut bytes = [0; 4];
            fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
            return Ok(u32::from_ne_bytes(bytes) as V);
        }
        ("chmod", [path, mode]) => {
            fs::set_permissions(text(*path), fs::Permissions::from_mode(*mode as u32))?
        }
        ("link", [src, dst]) => fs::hard_link(text(*src), text(*dst))?,
        ("lchown", [path, uid, gid]) => {
            std::os::unix::fs::lchown(text(*path), Some(*uid as u32), Some(*gid as u32))?
        }
        ("symlink", [target, link]) => symlink(text(*target), text(*link))?,
        ("utimensat", [fd, path, times, flags]) => {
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

fn xattr(path: V, key: Option<V>, dst: V) -> io::Result<V> {
    let path = CString::new(text(path))?;
    let key = key.map(|k| CString::new(text(k))).transpose()?;
    let bad = || io::Error::from(io::ErrorKind::InvalidInput);
    if dst < H || dst == NONE {
        return Err(bad());
    }
    access(dst, |o| {
        let mut temp = Vec::new();
        let data = match o {
            Obj::B(v) => v,
            Obj::L(v) => {
                temp = vec![0; v.len()];
                &mut temp
            }
            _ => return Err(bad()),
        };
        let p = path.as_ptr();
        let buf = data.as_mut_ptr();
        let len = data.len();
        // SAFETY: paths are live C strings. Both platforms receive the exact
        // buffer capacity and must never follow an image symlink.
        let n = unsafe {
            #[cfg(target_os = "linux")]
            match key {
                None => libc::llistxattr(p, buf.cast(), len),
                Some(k) => libc::lgetxattr(p, k.as_ptr(), buf.cast(), len),
            }
            #[cfg(target_os = "macos")]
            match key {
                None => libc::listxattr(p, buf.cast(), len, libc::XATTR_NOFOLLOW),
                Some(k) => libc::getxattr(p, k.as_ptr(), buf.cast(), len, 0, libc::XATTR_NOFOLLOW),
            }
        };
        if n < 0 {
            Err(io::Error::last_os_error())
        } else {
            let n = n as usize;
            if n > len {
                return Err(bad());
            }
            if let Obj::L(v) = o {
                for (item, byte) in v.iter_mut().zip(&temp[..n]) {
                    *item = V::from(*byte);
                }
            }
            Ok(n as V)
        }
    })
}

pub fn guard_bits() -> V {
    [libc::SIGHUP, libc::SIGINT, libc::SIGTERM]
        .into_iter()
        .fold(0, |mask, sig| mask | (1 << (sig - 1)))
}

// The Blood representation is 16 u64 words, regardless of the host sigset_t.
// Convert via the libc API so Darwin's smaller sigset_t uses the same bit order.
pub fn signals(op: &str, how: V, input: V, output: V) -> io::Result<V> {
    let pending = op == "std.sys.ProcSys.sigpending";
    let dst = words(if pending { how } else { output })?;
    // SAFETY: sigemptyset initializes the local set and both syscalls write
    // only a native sigset_t. Inspect the output only on success.
    unsafe {
        let mut old = std::mem::zeroed();
        let rc = if pending {
            libc::sigpending(&mut old)
        } else {
            let set = sigset(input)?;
            libc::pthread_sigmask(how as i32, &set, &mut old)
        };
        if rc != 0 {
            return Ok(int(rc as i128));
        }
        let mut mask = 0u64;
        for sig in 1..=64 {
            if libc::sigismember(&old, sig) == 1 {
                mask |= 1 << (sig - 1);
            }
        }
        let value = int(mask as i128);
        access(dst, |o| {
            if let Obj::L(l) = o {
                l.fill(0);
                l[0] = value;
            }
        });
    }
    Ok(0)
}

fn words(v: V) -> io::Result<V> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
    if v < H || v == NONE {
        return Err(invalid());
    }
    let id = get(v, "words");
    if id < H || id == NONE || !access(id, |o| matches!(o,Obj::L(l) if l.len()==16)) {
        return Err(invalid());
    }
    Ok(id)
}
pub fn sigset(input: V) -> io::Result<libc::sigset_t> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
    unsafe {
        let src = words(input)?;
        let bits = access(src, |o| {
            if let Obj::L(l) = o {
                l.clone()
            } else {
                unreachable!()
            }
        });
        let mut set = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for (i, word) in bits.into_iter().enumerate() {
            let mut mask = integer(word).ok_or_else(invalid)? as u64;
            while mask != 0 {
                let sig = i as i32 * 64 + mask.trailing_zeros() as i32 + 1;
                if libc::sigaddset(&mut set, sig) != 0 {
                    return Err(invalid());
                }
                mask &= mask - 1;
            }
        }
        Ok(set)
    }
}

// Publish only a complete owner-readable file. link(2) gives competing
// creators a single winner without exposing a partially written key.
pub(super) fn publish<T>(
    path: &str,
    replace: bool,
    fill: impl FnOnce(&mut std::fs::File) -> std::io::Result<T>,
) -> std::io::Result<T> {
    use std::{
        fs,
        os::unix::fs::OpenOptionsExt,
        path::Path,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = Path::new(path);
    let tmp = path.with_file_name(format!(
        ".bloodc-tmp-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut dst = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = (|| {
        let value = fill(&mut dst)?;
        dst.sync_all()?;
        if replace {
            fs::rename(&tmp, path)?;
        } else {
            fs::hard_link(&tmp, path)?;
        }
        Ok(value)
    })();
    if !replace || result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
