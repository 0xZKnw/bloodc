// Unix adapters for the standard process and event-loop services.
use super::*;
use std::os::unix::process::ExitStatusExt;
fn invalid() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}
fn fd(v: V) -> io::Result<i32> {
    integer(v)
        .and_then(|i| i.try_into().ok())
        .ok_or_else(invalid)
}
fn checked(n: i32) -> io::Result<V> {
    if n < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(n as V)
    }
}
pub(super) fn status(exit: std::process::ExitStatus) -> V {
    if let Some(code) = exit.code() {
        set(set(obj(), "@tag", string("Code")), "code", code as V)
    } else if let Some(sig) = exit.signal() {
        set(set(obj(), "@tag", string("Signal")), "number", sig as V)
    } else {
        string("Unknown")
    }
}
pub(super) fn invoke(op: &str, a: V, b: V, c: V) -> io::Result<V> {
    Ok(match op {
        "std.os.EINTR" => libc::EINTR as V,
        "std.os.ENOSYS" => libc::ENOSYS as V,
        "std.os.O_RDONLY" => libc::O_RDONLY as V,
        "std.os.O_CLOEXEC" => libc::O_CLOEXEC as V,
        "std.sys.READABLE" => libc::POLLIN as V,
        "std.sys.WRITABLE" => libc::POLLOUT as V,
        "std.sys.WNOHANG" => libc::WNOHANG as V,
        "std.sys.interest" => a,
        "std.sys.inherited_env" => list(
            env::vars()
                .map(|(k, v)| string(format!("{k}={v}")))
                .collect(),
        ),
        "std.sys.wait_exit" => status(std::process::ExitStatus::from_raw(fd(a)?)),
        "std.sys.Poll.open" => obj(),
        "std.sys.Poll.register" => {
            let [poller, id, token, events] =
                process::array(a)?.try_into().map_err(|_| invalid())?;
            set(
                poller,
                &fd(id)?.to_string(),
                set(set(obj(), "token", token), "events", events),
            );
            0
        }
        "std.sys.Poll.deregister" => {
            let key = fd(b)?.to_string();
            access(a, |o| {
                if let Obj::M(m) = o {
                    m.remove(&key);
                }
            });
            0
        }
        "std.sys.Poll.close" => call("clear", a, NONE, NONE)?,
        "std.sys.Poll.wait" => {
            let Obj::M(entries) = access(a, |o| o.clone()) else {
                return Err(invalid());
            };
            let mut fds = Vec::new();
            for (key, value) in &entries {
                fds.push(libc::pollfd {
                    fd: key.parse().map_err(|_| invalid())?,
                    events: get(*value, "events") as i16,
                    revents: 0,
                });
            }
            let ms = if c == NONE {
                -1
            } else {
                bits(c).div_ceil(1000000).min(i32::MAX as u64) as i32
            };
            // SAFETY: the vector contains exactly len initialized pollfd records.
            checked(unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, ms) })?;
            call("clear", b, NONE, NONE)?;
            for (p, value) in fds.into_iter().zip(entries.values()) {
                if p.revents == 0 {
                    continue;
                }
                let ev = set(obj(), "token", get(*value, "token"));
                for (field, mask) in [
                    ("readable", libc::POLLIN),
                    ("writable", libc::POLLOUT),
                    ("hangup", libc::POLLHUP),
                    ("error", libc::POLLERR | libc::POLLNVAL),
                ] {
                    set(ev, field, (p.revents & mask != 0) as V);
                }
                push(b, ev);
            }
            len(b)
        }
        "std.os.Libc.read" => {
            let mut data = vec![0; len(b) as usize];
            // SAFETY: data is writable for data.len() bytes.
            let n = unsafe { libc::read(fd(a)?, data.as_mut_ptr().cast(), data.len()) };
            if n < 0 {
                return Err(io::Error::last_os_error());
            }
            access(b, |o| match o {
                Obj::L(v) => {
                    for (x, y) in v.iter_mut().zip(&data[..n as usize]) {
                        *x = V::from(*y)
                    }
                    Ok(())
                }
                Obj::B(v) => {
                    v[..n as usize].copy_from_slice(&data[..n as usize]);
                    Ok(())
                }
                _ => Err(invalid()),
            })?;
            n as V
        }
        "std.os.Libc.write" => {
            let data = bytes(b);
            // SAFETY: data remains live during write.
            let n = unsafe { libc::write(fd(a)?, data.as_ptr().cast(), data.len()) };
            if n < 0 {
                return Err(io::Error::last_os_error());
            }
            n as V
        }
        // SAFETY: these commands take only integers, no pointers supplied by Blood.
        "std.os.fcntl_nonblocking" | "std.sys.close_on_exec" => unsafe {
            let d = fd(a)?;
            let (get, set, bit, on) = if op == "std.sys.close_on_exec" {
                (libc::F_GETFD, libc::F_SETFD, libc::FD_CLOEXEC, true)
            } else {
                (libc::F_GETFL, libc::F_SETFL, libc::O_NONBLOCK, b != 0)
            };
            let old = checked(libc::fcntl(d, get))? as i32;
            checked(libc::fcntl(d, set, if on { old | bit } else { old & !bit }))?
        },
        "std.sys.close_raw" => {
            let d = fd(a)?;
            if d >= 0 {
                unsafe { libc::close(d) };
            }
            0
        }
        _ => return Err(invalid()),
    })
}
pub(super) fn proc(name: &str, args: &[V]) -> io::Result<V> {
    // SAFETY: waitpid/pipe receive aligned local output storage. Signal
    // disposition is restricted to ignoring SIGPIPE, never a guest callback.
    unsafe {
        match (name, args) {
            ("wait", [pid, out, flags]) => {
                let mut value = 0;
                let rc = checked(libc::waitpid(fd(*pid)?, &mut value, fd(*flags)?))?;
                if rc != 0 {
                    set(*out, "value", int(value as i128));
                }
                Ok(rc)
            }
            ("signal", [13, 1]) => {
                if libc::signal(libc::SIGPIPE, libc::SIG_IGN) == libc::SIG_ERR {
                    return Err(io::Error::last_os_error());
                }
                Ok(0)
            }
            ("kill", [pid, sig]) => checked(libc::kill(fd(*pid)?, fd(*sig)?)),
            ("pipe", [out]) | ("pipe2", [out, _]) => {
                let mut ends = [0; 2];
                #[cfg(target_os = "linux")]
                let rc = if name == "pipe2" {
                    libc::pipe2(ends.as_mut_ptr(), fd(args[1])?)
                } else {
                    libc::pipe(ends.as_mut_ptr())
                };
                #[cfg(not(target_os = "linux"))]
                let rc = if name == "pipe2" {
                    return Err(io::ErrorKind::Unsupported.into());
                } else {
                    libc::pipe(ends.as_mut_ptr())
                };
                checked(rc)?;
                set(*out, "read", ends[0] as V);
                set(*out, "write", ends[1] as V);
                Ok(0)
            }
            _ => Err(invalid()),
        }
    }
}
