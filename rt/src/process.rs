// Native service arguments are arena values. Never accept a raw address from
// Blood. Build native arrays, strings and records for the duration of a call.
use super::*;
use libc::{posix_spawn_file_actions_t as Actions, posix_spawnattr_t as Attrs};
use std::ptr;

#[cfg(target_os = "macos")]
extern "C" {
    fn posix_spawn_file_actions_addinherit_np(actions: *mut Actions, fd: i32) -> i32;
    fn sandbox_init_with_parameters(
        profile: *const i8,
        flags: u64,
        parameters: *const *const i8,
        error: *mut *mut i8,
    ) -> i32;
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}
pub(super) fn array(id: V) -> io::Result<Vec<V>> {
    if id == NONE || id < H {
        return Err(invalid());
    }
    access(id, |o| match o {
        Obj::L(l) => Ok(l.clone()),
        _ => Err(invalid()),
    })
}
fn cstr(id: V) -> io::Result<CString> {
    if id == NONE || id < H || !matches_type_string(id) {
        return Err(invalid());
    }
    Ok(CString::new(text(id))?)
}
struct Strings {
    _owned: Vec<CString>,
    ptrs: Vec<*const libc::c_char>,
}
impl Strings {
    fn new(id: V) -> io::Result<Self> {
        Self::from_values(&array(id)?)
    }
    fn from_values(values: &[V]) -> io::Result<Self> {
        let owned = values
            .iter()
            .copied()
            .map(cstr)
            .collect::<io::Result<Vec<_>>>()?;
        let mut ptrs = owned.iter().map(|s| s.as_ptr()).collect::<Vec<_>>();
        ptrs.push(ptr::null());
        Ok(Self {
            _owned: owned,
            ptrs,
        })
    }
}
fn arg(v: V) -> io::Result<i32> {
    integer(v).map(|n| n as i32).ok_or_else(invalid)
}
fn errno() -> V {
    let code = io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(libc::EINVAL);
    raise(set(obj(), "code", code as V))
}
fn pair(v: V, fds: [i32; 2]) {
    set(v, "first", fds[0] as V);
    set(v, "second", fds[1] as V);
}

// Opaque posix_spawn objects must retain identity when the wrapper is cloned.
// Their Rust owners also release them if the caller returns early.
pub struct Files(Actions);
pub struct Settings(Attrs);
impl Drop for Files {
    fn drop(&mut self) {
        unsafe {
            libc::posix_spawn_file_actions_destroy(&mut self.0);
        }
    }
}
impl Drop for Settings {
    fn drop(&mut self) {
        unsafe {
            libc::posix_spawnattr_destroy(&mut self.0);
        }
    }
}

fn spawn(op: &str, args: &[V]) -> io::Result<V> {
    let (&owner, rest) = args.split_first().ok_or_else(invalid)?;
    let id = get(owner, "@handle");
    // SAFETY: only initialized actions and attributes live in the maps.
    // The maps are borrowed only for the syscall. posix_spawnp copies the
    // argument vector and all pointer targets are live until it returns.
    let status = unsafe {
        match (op, rest) {
            ("actions_init", []) => {
                let mut files = std::mem::MaybeUninit::uninit();
                let rc = libc::posix_spawn_file_actions_init(files.as_mut_ptr());
                if rc == 0 {
                    set(owner, "@handle", owner);
                    with(|s| s.actions.insert(owner, Files(files.assume_init())));
                }
                rc
            }
            ("attrs_init", []) => {
                let mut attrs = std::mem::MaybeUninit::uninit();
                let rc = libc::posix_spawnattr_init(attrs.as_mut_ptr());
                if rc == 0 {
                    set(owner, "@handle", owner);
                    with(|s| s.attrs.insert(owner, Settings(attrs.assume_init())));
                }
                rc
            }
            ("actions_destroy", []) => {
                if with(|s| s.actions.remove(&id)).is_some() {
                    0
                } else {
                    libc::EINVAL
                }
            }
            ("attrs_destroy", []) => {
                if with(|s| s.attrs.remove(&id)).is_some() {
                    0
                } else {
                    libc::EINVAL
                }
            }
            ("actions_dir", [path]) => {
                extern "C" {
                    fn posix_spawn_file_actions_addchdir_np(
                        actions: *mut Actions,
                        path: *const libc::c_char,
                    ) -> i32;
                }
                let path = cstr(*path)?;
                with(|s| {
                    s.actions.get_mut(&id).map_or(libc::EINVAL, |f| {
                        posix_spawn_file_actions_addchdir_np(&mut f.0, path.as_ptr())
                    })
                })
            }
            ("actions_open", [fd, path, flags, mode]) => {
                let path = cstr(*path)?;
                with(|s| {
                    s.actions.get_mut(&id).map_or(libc::EINVAL, |f| {
                        libc::posix_spawn_file_actions_addopen(
                            &mut f.0,
                            *fd as i32,
                            path.as_ptr(),
                            *flags as i32,
                            *mode as _,
                        )
                    })
                })
            }
            ("actions_dup", [from, to]) => with(|s| {
                s.actions.get_mut(&id).map_or(libc::EINVAL, |f| {
                    libc::posix_spawn_file_actions_adddup2(&mut f.0, *from as i32, *to as i32)
                })
            }),
            #[cfg(target_os = "macos")]
            ("posix_spawn_file_actions_addinherit_np", [fd]) => with(|s| {
                s.actions.get_mut(&id).map_or(libc::EINVAL, |f| {
                    posix_spawn_file_actions_addinherit_np(&mut f.0, *fd as i32)
                })
            }),
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            ("posix_spawn_file_actions_addclosefrom_np", [fd]) => with(|s| {
                s.actions.get_mut(&id).map_or(libc::EINVAL, |f| {
                    libc::posix_spawn_file_actions_addclosefrom_np(&mut f.0, *fd as i32)
                })
            }),
            ("attrs_pgroup", [group]) => with(|s| {
                s.attrs.get_mut(&id).map_or(libc::EINVAL, |f| {
                    libc::posix_spawnattr_setpgroup(&mut f.0, *group as i32)
                })
            }),
            ("attrs_flags", [flags]) => with(|s| {
                s.attrs.get_mut(&id).map_or(libc::EINVAL, |f| {
                    libc::posix_spawnattr_setflags(&mut f.0, *flags as i16)
                })
            }),
            ("attrs_sigmask", [sig]) => {
                let mask = unix::sigset(*sig)?;
                with(|s| {
                    s.attrs.get_mut(&id).map_or(libc::EINVAL, |f| {
                        libc::posix_spawnattr_setsigmask(&mut f.0, &mask)
                    })
                })
            }
            ("spawn_attrs", [exe, files, attrs, argv, env]) => {
                let exe = cstr(*exe)?;
                let argv = Strings::new(*argv)?;
                let env = Strings::new(*env)?;
                let files = get(*files, "@handle");
                let attrs = get(*attrs, "@handle");
                let mut pid = 0;
                let rc = with(|s| {
                    let (Some(f), Some(a)) = (s.actions.get(&files), s.attrs.get(&attrs)) else {
                        return libc::EINVAL;
                    };
                    libc::posix_spawnp(
                        &mut pid,
                        exe.as_ptr(),
                        &f.0,
                        &a.0,
                        argv.ptrs.as_ptr().cast(),
                        env.ptrs.as_ptr().cast(),
                    )
                });
                if rc == 0 {
                    set(owner, "value", pid as V);
                }
                rc
            }
            _ => return Err(invalid()),
        }
    };
    Ok(int(status as i128))
}

pub fn invoke(op: &str, packed: V) -> io::Result<V> {
    let args = array(packed)?;
    if let Some(name) = op.strip_prefix("std.sys.ProcSys.") {
        if matches!(name, "pipe" | "pipe2" | "kill" | "wait" | "signal") {
            return posix::proc(name, &args);
        }
        return spawn(name, &args);
    }
    let name = op.strip_prefix("unix.").ok_or_else(invalid)?;
    let checked = name.starts_with("checked.");
    let name = name.strip_prefix("checked.").unwrap_or(name);
    if matches!(
        name,
        "arc4random"
            | "utimensat"
            | "symlink"
            | "chmod"
            | "lchown"
            | "link"
            | "llistxattr"
            | "lgetxattr"
    ) {
        return unix::invoke(name, &args);
    }
    if name.starts_with("posix_spawn_") {
        return spawn(name, &args);
    }
    // SAFETY: all transfers use bounded native storage. The only variadic
    // fcntl command exposed here accepts an integer, never a pointer.
    let rc = unsafe {
        match (name, args.as_slice()) {
            ("getuid", []) => return Ok(libc::getuid() as V),
            ("getgid", []) => return Ok(libc::getgid() as V),
            ("fork", []) => libc::fork(),
            ("_exit", [code]) => libc::_exit(arg(*code)?),
            ("pipe", [dst]) => {
                let mut fds = [-1; 2];
                let rc = libc::pipe(fds.as_mut_ptr());
                if rc == 0 {
                    pair(*dst, fds);
                }
                rc
            }
            ("socketpair", [domain, kind, proto, dst]) => {
                let mut fds = [-1; 2];
                let rc =
                    libc::socketpair(arg(*domain)?, arg(*kind)?, arg(*proto)?, fds.as_mut_ptr());
                if rc == 0 {
                    set(*dst, "read", fds[0] as V);
                    set(*dst, "write", fds[1] as V);
                    pair(*dst, fds);
                }
                rc
            }
            ("close", [fd]) => libc::close(arg(*fd)?),
            ("open", [path, flags, mode]) => {
                libc::open(cstr(*path)?.as_ptr(), arg(*flags)?, arg(*mode)?)
            }
            ("fcntl", [fd, cmd, value]) if *cmd == libc::F_SETFD as V => {
                libc::fcntl(arg(*fd)?, libc::F_SETFD, arg(*value)?)
            }
            ("chdir", [path]) => libc::chdir(cstr(*path)?.as_ptr()),
            ("umask", [mask]) => libc::umask(*mask as _) as i32,
            ("setpgid", [pid, group]) => libc::setpgid(arg(*pid)?, arg(*group)?),
            ("kill", [pid, sig]) => libc::kill(arg(*pid)?, arg(*sig)?),
            ("execve", [path, args, env]) => {
                let path = cstr(*path)?;
                let argv = Strings::new(*args)?;
                let env = Strings::new(*env)?;
                libc::execve(path.as_ptr(), argv.ptrs.as_ptr(), env.ptrs.as_ptr())
            }
            ("poll", [event, 1, ms]) => {
                let mut fd = libc::pollfd {
                    fd: arg(get(*event, "fd"))?,
                    events: get(*event, "events") as i16,
                    revents: 0,
                };
                let rc = libc::poll(&mut fd, 1, arg(*ms)?);
                if rc >= 0 {
                    set(*event, "ready", int(fd.revents as i128));
                }
                rc
            }
            ("read", [fd, buf]) => return posix::invoke("std.os.Libc.read", *fd, *buf, NONE),
            ("dup2", [fd, to]) => libc::dup2(arg(*fd)?, arg(*to)?),
            ("socket", [domain, kind, proto]) => {
                libc::socket(arg(*domain)?, arg(*kind)?, arg(*proto)?)
            }
            ("execvp", [file, argv]) => {
                let file = cstr(*file)?;
                let handles = array(get(*argv, "ptrs"))?;
                let count = handles.iter().position(|v| *v == 0).ok_or_else(invalid)?;
                if count == 0 || count >= 1024 {
                    return Err(invalid());
                }
                let args = Strings::from_values(&handles[..count])?;
                libc::execvp(file.as_ptr(), args.ptrs.as_ptr())
            }
            #[cfg(target_os = "linux")]
            ("clearenv", []) => libc::clearenv(),
            ("setenv", [key, val, replace]) => {
                libc::setenv(cstr(*key)?.as_ptr(), cstr(*val)?.as_ptr(), arg(*replace)?)
            }
            #[cfg(target_os = "linux")]
            ("umount2", [dir, flags]) => libc::umount2(cstr(*dir)?.as_ptr(), arg(*flags)?),
            #[cfg(target_os = "linux")]
            ("syscall", [155, root, old]) => libc::syscall(
                libc::SYS_pivot_root,
                cstr(*root)?.as_ptr(),
                cstr(*old)?.as_ptr(),
            ) as i32,
            #[cfg(target_os = "linux")]
            ("ioctl", [fd, op @ (0x8913 | 0x8914), req]) => {
                let mut native: libc::ifreq = std::mem::zeroed();
                let name = bytes(get(*req, "name"));
                if name.len() != native.ifr_name.len() || !name.contains(&0) {
                    return Err(invalid());
                }
                for (x, y) in native.ifr_name.iter_mut().zip(name) {
                    *x = y as _;
                }
                native.ifr_ifru.ifru_flags = get(*req, "flags") as _;
                let rc = libc::ioctl(arg(*fd)?, *op as _, &mut native);
                if rc == 0 {
                    set(*req, "flags", native.ifr_ifru.ifru_flags as u16 as V);
                }
                rc
            }
            ("read", [fd, word, 4]) => {
                let mut data = [0u8; 4];
                let rc = libc::read(arg(*fd)?, data.as_mut_ptr().cast(), 4);
                if rc == 4 {
                    set(*word, "value", int(i32::from_ne_bytes(data) as i128));
                }
                rc as i32
            }
            ("write", [fd, data]) => {
                let data = bytes(*data);
                libc::write(arg(*fd)?, data.as_ptr().cast(), data.len()) as i32
            }
            ("write", [fd, word, 4]) => {
                let data = arg(get(*word, "value"))?.to_ne_bytes();
                libc::write(arg(*fd)?, data.as_ptr().cast(), 4) as i32
            }
            ("send", [fd, word, 4, flags]) => {
                let data = arg(get(*word, "value"))?.to_ne_bytes();
                libc::send(arg(*fd)?, data.as_ptr().cast(), 4, arg(*flags)?) as i32
            }
            ("waitpid", [pid, status, options]) => {
                let mut value = 0;
                let rc = libc::waitpid(arg(*pid)?, &mut value, arg(*options)?);
                if rc > 0 {
                    set(*status, "value", int(value as i128));
                }
                rc
            }
            ("waitid", [kind, pid, info, flags]) => {
                let mut data: libc::siginfo_t = std::mem::zeroed();
                let rc = libc::waitid(*kind as _, *pid as _, &mut data, arg(*flags)?);
                if rc == 0 {
                    let words = get(*info, "words");
                    call("assign", words, 0, data.si_signo as V)?;
                }
                rc
            }
            #[cfg(target_os = "macos")]
            ("renamex_np", [from, to, flags]) => {
                libc::renamex_np(cstr(*from)?.as_ptr(), cstr(*to)?.as_ptr(), *flags as _)
            }
            #[cfg(target_os = "macos")]
            ("sandbox_init_with_parameters", [profile, 0, parameters, 0]) => {
                let profile = cstr(*profile)?;
                let params = Strings::new(*parameters)?;
                if params._owned.len() % 2 != 0 {
                    return Err(invalid());
                }
                sandbox_init_with_parameters(
                    profile.as_ptr(),
                    0,
                    params.ptrs.as_ptr(),
                    ptr::null_mut(),
                )
            }
            #[cfg(target_os = "linux")]
            ("renameat2", [d1, from, d2, to, flags]) => libc::renameat2(
                arg(*d1)?,
                cstr(*from)?.as_ptr(),
                arg(*d2)?,
                cstr(*to)?.as_ptr(),
                *flags as _,
            ),
            #[cfg(target_os = "linux")]
            ("unshare", [flags]) => libc::unshare(arg(*flags)?),
            #[cfg(target_os = "linux")]
            ("mount", [src, dst, kind, flags, data]) => libc::mount(
                cstr(*src)?.as_ptr(),
                cstr(*dst)?.as_ptr(),
                cstr(*kind)?.as_ptr(),
                *flags as _,
                cstr(*data)?.as_ptr().cast(),
            ),
            #[cfg(target_os = "linux")]
            ("chroot", [path]) => libc::chroot(cstr(*path)?.as_ptr()),
            #[cfg(target_os = "linux")]
            ("sethostname", [name, n]) => {
                let name = cstr(*name)?;
                if *n as usize > name.as_bytes().len() {
                    return Err(invalid());
                }
                libc::sethostname(name.as_ptr(), *n as usize)
            }
            #[cfg(target_os = "linux")]
            ("prctl", [key, a, 0, 0, 0]) if matches!(*key, 28 | 38) => {
                libc::prctl(*key as i32, *a, 0u64, 0u64, 0u64)
            }
            _ => return Err(io::ErrorKind::Unsupported.into()),
        }
    };
    if rc < 0 && checked {
        return Err(io::Error::last_os_error());
    }
    if rc < 0 && matches!(name, "read" | "poll" | "waitpid" | "waitid" | "execve") {
        return Ok(errno());
    }
    Ok(int(rc as i128))
}

pub(super) fn command(program: V) -> V {
    let cmd = obj();
    set(cmd, "program", program);
    set(cmd, "args", list(vec![]));
    set(cmd, "timeout_ns", 0);
    cmd
}

fn prepare(cmd: V) -> io::Result<std::process::Command> {
    use std::process::Command;
    let mut child = Command::new(text(get(cmd, "program")));
    child.args(array(get(cmd, "args"))?.into_iter().map(text));
    let cwd = text(get(cmd, "cwd"));
    if !cwd.is_empty() {
        child.current_dir(cwd);
    }
    let env = get(cmd, "env");
    if env != NONE {
        child.env_clear();
        for entry in array(env)? {
            let s = text(entry);
            let (k, v) = s.split_once('=').ok_or_else(invalid)?;
            child.env(k, v);
        }
    }
    Ok(child)
}
pub(super) fn run(cmd: V, check: bool) -> io::Result<V> {
    use std::{
        process::Stdio,
        time::{Duration, Instant},
    };
    let mut child = prepare(cmd)?;
    let limit = Duration::from_nanos(bits(get(cmd, "timeout_ns")));
    let mut child = child
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let read = |mut stream: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes)?;
            Ok::<_, io::Error>(string_lossy(&bytes))
        })
    };
    fn string_lossy(data: &[u8]) -> String {
        String::from_utf8_lossy(data).into_owned()
    }
    let stdout = read(Box::new(child.stdout.take().ok_or_else(invalid)?));
    let stderr = read(Box::new(child.stderr.take().ok_or_else(invalid)?));
    let start = Instant::now();
    if !limit.is_zero() {
        while child.try_wait()?.is_none() {
            if start.elapsed() >= limit {
                let _ = child.kill();
                child.wait()?;
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    let status = child.wait()?;
    let out = obj();
    set(
        out,
        "stdout",
        string(stdout.join().map_err(|_| invalid())??),
    );
    set(
        out,
        "stderr",
        string(stderr.join().map_err(|_| invalid())??),
    );
    let result = posix::status(status);
    if let Some(sig) = integer(get(result, "number")) {
        set(result, "signal", sig as V);
    }
    set(out, "timed_out", 0);
    set(out, "status", result);
    if check && !status.success() {
        return Ok(raise(out));
    }
    Ok(out)
}

#[test]
fn command_status_and_failures() {
    let c = command(string("/bin/sh"));
    set(
        c,
        "args",
        list(vec![string("-c"), string("printf '%s' \"$A\"; exit 7")]),
    );
    set(c, "env", list(vec![string("A=example")]));
    let r = run(c, false).unwrap();
    assert_eq!(text(get(r, "stdout")), "example");
    assert_eq!(get(r, "timed_out"), 0);
    assert_eq!(get(get(r, "status"), "code"), 7);
    let absent = command(string("/missing/bloodc/test/program"));
    assert_eq!(
        run(absent, true).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}

#[derive(Default)]
pub(super) struct Supervisor {
    pub(super) children: Map<V, std::process::Child>,
    pub(super) watchers: Map<V, signal_hook::iterator::Signals>,
}
pub(super) fn supervise(op: &str, a: V, b: V) -> io::Result<V> {
    use std::os::unix::{fs::PermissionsExt, process::CommandExt};
    use std::process::Stdio;
    Ok(match op {
        "std.sys.Signal.number" => a,
        "std.sys.Signals.open" => {
            let mut numbers = Vec::new();
            for signal in array(a)? {
                numbers.push(match text(signal).as_str() {
                    "std.sys.Signal.Term" => libc::SIGTERM,
                    "std.sys.Signal.Int" => libc::SIGINT,
                    _ => return Err(invalid()),
                })
            }
            let signals = signal_hook::iterator::Signals::new(numbers)?;
            let id = obj();
            with(|s| s.supervisor.watchers.insert(id, signals));
            id
        }
        "std.sys.Signals.try_recv" => with(|s| {
            s.supervisor
                .watchers
                .get_mut(&a)
                .map(|w| w.pending().next().map_or(NONE, |v| v as V))
        })
        .ok_or_else(invalid)?,
        "std.sys.Signals.close" => {
            with(|s| s.supervisor.watchers.remove(&a)).ok_or_else(invalid)?;
            0
        }
        "std.sys.which" => {
            let name = text(a);
            let path = env::var_os("PATH").unwrap_or_default();
            env::split_paths(&path)
                .map(|dir| dir.join(&name))
                .find(|p| {
                    p.metadata()
                        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                })
                .map_or(NONE, |p| string(p.to_string_lossy()))
        }
        "std.sys.spawn_stdin" => {
            let mut cmd = prepare(a)?;
            let stream = |key| -> io::Result<Stdio> {
                let path = get(get(a, key), "path");
                if path == NONE {
                    return Ok(Stdio::piped());
                }
                Ok(Stdio::from(fs::File::create_new(text(path))?))
            };
            let child = cmd
                .process_group(0)
                .stdin(Stdio::piped())
                .stdout(stream("stdout")?)
                .stderr(stream("stderr")?)
                .spawn()?;
            let id = obj();
            with(|s| s.supervisor.children.insert(id, child));
            id
        }
        "std.sys.PipeChild.pid" => {
            with(|s| s.supervisor.children.get(&a).map(|c| c.id() as V)).ok_or_else(invalid)?
        }
        "std.sys.PipeChild.close" => {
            let child = with(|s| s.supervisor.children.remove(&a)).ok_or_else(invalid)?;
            let output = child.wait_with_output()?;
            let out = set(obj(), "status", posix::status(output.status));
            set(
                out,
                "stdout",
                string(String::from_utf8_lossy(&output.stdout)),
            );
            set(
                out,
                "stderr",
                string(String::from_utf8_lossy(&output.stderr)),
            )
        }
        "std.sys.Process.kill" => {
            let pid = arg(a)?;
            if pid <= 0 || b != 0 {
                return Err(invalid());
            }
            let done = with(|s| {
                s.supervisor
                    .children
                    .values_mut()
                    .find(|c| c.id() == pid as u32)
                    .map(|c| c.try_wait())
            })
            .transpose()?
            .flatten();
            if done.is_some() {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            // SAFETY: signal zero only checks whether this positive pid exists.
            if unsafe { libc::kill(pid, 0) } < 0 {
                return Err(io::Error::last_os_error());
            }
            0
        }
        _ => return Err(invalid()),
    })
}

#[test]
fn supervisor_reaps_child_and_captures_output() {
    let cmd = command(string("/bin/echo"));
    push(get(cmd, "args"), string("test"));
    let child = supervise("std.sys.spawn_stdin", cmd, NONE).unwrap();
    assert!(supervise("std.sys.PipeChild.pid", child, NONE).unwrap() > 0);
    let out = supervise("std.sys.PipeChild.close", child, NONE).unwrap();
    assert_eq!(text(get(out, "stdout")), "test\n");
    assert_eq!(get(get(out, "status"), "code"), 0);
    assert!(supervise("std.sys.PipeChild.close", child, NONE).is_err());
}

#[test]
fn spawn_resolves_bare_names_and_preserves_explicit_paths() {
    let actions = obj();
    let attrs = obj();
    assert_eq!(spawn("actions_init", &[actions]).unwrap(), 0);
    assert_eq!(spawn("attrs_init", &[attrs]).unwrap(), 0);
    for (name, success) in [
        ("true", true),
        ("/usr/bin/true", true),
        ("./missing-bloodc-dir/true", false),
    ] {
        let pid = obj();
        let program = string(name);
        let rc = spawn(
            "spawn_attrs",
            &[
                pid,
                program,
                actions,
                attrs,
                list(vec![program]),
                list(vec![]),
            ],
        )
        .unwrap();
        if success {
            assert_eq!(rc, 0);
            let child = get(pid, "value") as libc::pid_t;
            assert!(child > 0);
            let mut status = 0;
            // SAFETY: this test owns the child and provides writable status storage.
            assert_eq!(unsafe { libc::waitpid(child, &mut status, 0) }, child);
            assert!(libc::WIFEXITED(status));
            assert_eq!(libc::WEXITSTATUS(status), 0);
        } else {
            assert_eq!(rc, libc::ENOENT as V);
            assert_eq!(get(pid, "value"), NONE);
        }
    }
    assert_eq!(spawn("attrs_destroy", &[attrs]).unwrap(), 0);
    assert_eq!(spawn("actions_destroy", &[actions]).unwrap(), 0);
}

#[test]
fn checked_unix_io_preserves_buffer_length_and_errno() {
    let dst = obj();
    let pair_args = list(vec![libc::AF_UNIX as V, libc::SOCK_STREAM as V, 0, dst]);
    call("unix.checked.socketpair", pair_args, NONE, NONE).unwrap();
    let rx = get(dst, "read");
    let tx = get(dst, "write");
    assert_ne!(rx, tx);
    let send = list(vec![tx, new(Obj::B(vec![42]))]);
    assert_eq!(invoke("unix.checked.write", send).unwrap(), 1);
    let buffer = list(vec![0, 98]);
    assert_eq!(
        invoke("unix.checked.read", list(vec![rx, buffer])).unwrap(),
        1
    );
    assert_eq!(bytes(buffer), [42, 98]);
    for fd in [rx, tx] {
        invoke("unix.close", list(vec![fd])).unwrap();
    }
    let bad = invoke("unix.checked.read", list(vec![int(-1), buffer])).unwrap_err();
    assert_eq!(bad.raw_os_error(), Some(libc::EBADF));
    let invalid_args = set(obj(), "ptrs", list(vec![string("missing terminator")]));
    assert!(invoke("unix.checked.execvp", list(vec![string(""), invalid_args])).is_err());
}
