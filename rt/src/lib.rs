mod unix;
mod wire;
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::BTreeMap as Map,
    env,
    ffi::{CStr, CString},
    fs,
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};
type V = u64;
type TemporaryDirs = Map<V, String>;
const NONE: V = V::MAX;
const H: V = 1 << 63;
#[derive(Clone, Debug)]
enum Obj {
    F(f64),
    Cell(V),
    S(String),
    B(Vec<u8>),
    L(Vec<V>),
    M(Map<String, V>),
}
#[derive(Default)]
struct State {
    objs: Vec<Obj>,
    error: V,
    files: Map<V, fs::File>,
    temps: TemporaryDirs,
    frames: Vec<Vec<V>>,
}
thread_local! {static ST:RefCell<State>=RefCell::default();}
fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    ST.with(|s| f(&mut s.borrow_mut()))
}
fn new(o: Obj) -> V {
    with(|s| {
        s.objs.push(o);
        H + s.objs.len() as V - 1
    })
}
fn access<T>(v: V, f: impl FnOnce(&mut Obj) -> T) -> T {
    with(|s| f(&mut s.objs[(v - H) as usize]))
}
fn string(s: impl Into<String>) -> V {
    new(Obj::S(s.into()))
}
fn list(a: Vec<V>) -> V {
    new(Obj::L(a))
}
fn obj() -> V {
    new(Obj::M(Map::new()))
}
fn set(a: V, k: &str, v: V) -> V {
    access(a, |o| {
        if let Obj::M(m) = o {
            m.insert(k.into(), v);
        } else {
            panic!("{k}")
        }
    });
    a
}
fn get(a: V, k: &str) -> V {
    access(a, |o| {
        if let Obj::M(m) = o {
            *m.get(k).unwrap_or(&NONE)
        } else {
            NONE
        }
    })
}
// Compare values across independently allocated vectors and records.
fn equal(a: V, b: V) -> bool {
    if a == b {
        return true;
    }
    if a < H || b < H || a == NONE || b == NONE {
        return false;
    }
    with(|st| {
        let mut todo = vec![(a, b)];
        let mut seen = std::collections::BTreeSet::new();
        while let Some((a, b)) = todo.pop() {
            if a == b {
                continue;
            }
            if a < H || b < H || a == NONE || b == NONE {
                return false;
            }
            match (&st.objs[(a - H) as usize], &st.objs[(b - H) as usize]) {
                (Obj::S(x), Obj::S(y)) if x == y => (),
                (Obj::B(x), Obj::B(y)) if x == y => (),
                (Obj::F(x), Obj::F(y)) if x == y => (),
                (Obj::L(x), Obj::L(y)) if x.len() == y.len() => {
                    if seen.insert((a, b)) {
                        todo.extend(x.iter().copied().zip(y.iter().copied()));
                    }
                }
                (Obj::M(x), Obj::M(y)) if x.keys().eq(y.keys()) => {
                    if seen.insert((a, b)) {
                        todo.extend(x.values().copied().zip(y.values().copied()));
                    }
                }
                _ => return false,
            }
        }
        true
    })
}
fn text(a: V) -> String {
    if a == NONE {
        return String::new();
    }
    if a < H {
        return a.to_string();
    }
    access(a, |o| match o {
        Obj::S(s) => s.clone(),
        Obj::F(n) => n.to_string(),
        _ => format!("{o:?}"),
    })
}
fn bytes(a: V) -> Vec<u8> {
    access(a, |o| match o {
        Obj::S(s) => s.as_bytes().to_vec(),
        Obj::B(b) => b.clone(),
        _ => panic!("bytes"),
    })
}
fn len(a: V) -> V {
    access(a, |o| match o {
        Obj::S(s) => s.len(),
        Obj::B(b) => b.len(),
        Obj::L(l) => l.len(),
        Obj::M(m) => m.len(),
        Obj::Cell(_) | Obj::F(_) => panic!("float length"),
    }) as V
}
fn push(a: V, b: V) {
    let s = if matches_type_string(a) {
        text(b)
    } else {
        String::new()
    };
    access(a, |o| match o {
        Obj::S(v) => v.push_str(&s),
        Obj::B(v) => v.push(b as u8),
        Obj::L(v) => v.push(b),
        _ => panic!(),
    })
}
fn matches_type_string(a: V) -> bool {
    access(a, |o| matches!(o, Obj::S(_)))
}
fn norm(p: &str) -> String {
    let mut path = PathBuf::new();
    for c in Path::new(p).components() {
        match c {
            Component::ParentDir => {
                path.pop();
            }
            Component::CurDir => {}
            _ => path.push(c),
        }
    }
    path.to_string_lossy().into_owned()
}
fn attrs(path: &str) -> io::Result<V> {
    let p = CString::new(path)?;
    let mut names = vec![0u8; 65536];
    let mut out = vec![];
    // Both calls are bounded by the allocated buffers. Keep symlinks intact.
    unsafe {
        #[cfg(target_os = "macos")]
        let n = libc::listxattr(
            p.as_ptr(),
            names.as_mut_ptr().cast(),
            names.len(),
            libc::XATTR_NOFOLLOW,
        );
        #[cfg(target_os = "linux")]
        let n = libc::llistxattr(p.as_ptr(), names.as_mut_ptr().cast(), names.len());
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        for key in names[..n as usize]
            .split(|x| *x == 0)
            .filter(|k| !k.is_empty())
        {
            let k = CString::new(key)?;
            let mut data = vec![0; 65536];
            #[cfg(target_os = "macos")]
            let n = libc::getxattr(
                p.as_ptr(),
                k.as_ptr(),
                data.as_mut_ptr().cast(),
                data.len(),
                0,
                libc::XATTR_NOFOLLOW,
            );
            #[cfg(target_os = "linux")]
            let n = libc::lgetxattr(p.as_ptr(), k.as_ptr(), data.as_mut_ptr().cast(), data.len());
            if n < 0 {
                return Err(io::Error::last_os_error());
            }
            data.truncate(n as usize);
            out.push(set(
                set(obj(), "name", string(k.to_string_lossy())),
                "value",
                new(Obj::B(data)),
            ));
        }
    }
    Ok(list(out))
}
fn raise(e: V) -> V {
    with(|s| s.error = e);
    NONE
}
fn call(op: &str, a: V, b: V, c: V) -> io::Result<V> {
    let t = || text(a);
    let u = || text(b);
    let yes = |x: bool| x as V;
    Ok(match op {
        "pop" => access(a, |o| match o {
            Obj::L(v) => v.pop().unwrap_or(NONE),
            Obj::B(v) => v.pop().map(V::from).unwrap_or(NONE),
            _ => NONE,
        }),
        "std.text.join" => {
            let items = access(a, |o| if let Obj::L(v) = o { v.clone() } else { vec![] });
            string(items.into_iter().map(text).collect::<Vec<_>>().join(&u()))
        }

        "variant" => {
            if a < H || a == NONE || matches_type_string(a) {
                a
            } else {
                get(a, "@tag")
            }
        }
        "fatal" => {
            eprintln!("{}", t());
            std::process::exit(1)
        }
        "sqrt" => new(Obj::F(number(a).sqrt())),
        "exp" => new(Obj::F(number(a).exp())),
        "sin" => new(Obj::F(number(a).sin())),
        "cos" => new(Obj::F(number(a).cos())),
        "std.f32.is_finite" => yes(number(a).is_finite()),

        "std.Ord.cmp" | "std.text.cmp" => string(format!("Ordering.{:?}", t().cmp(&u()))),
        "eq_ignore_ascii_case" => yes(t().eq_ignore_ascii_case(&u())),
        "replace" => string(t().replace(&u(), &text(c))),
        "std.json.push_str" | "push_i64" | "push_u64" => {
            let val = if op == "std.json.push_str" {
                serde_json::to_string(&u())?
            } else {
                u()
            };
            access(a, |o| {
                if let Obj::B(buf) = o {
                    buf.extend(val.as_bytes())
                }
            });
            0
        }
        "std.f64.from_bits" => new(Obj::F(f64::from_bits(a))),
        "format_float" => {
            let val = serde_json::to_vec(&number(b))?;
            let n = val.len() as V;
            access(a, |o| *o = Obj::B(val));
            n
        }
        "to_i64" => a,

        "read_record" | "write_record" => wire::convert(a, b, op == "read_record")?,
        "std.sys.temp_dir" => string(env::temp_dir().to_string_lossy()),
        "parse_bytes" => serde_json::from_slice(&bytes(a))
            .map(|v| wire::dynamic(&v))
            .unwrap_or(NONE),
        "is_list" => yes(a >= H && a != NONE && access(a, |o| matches!(o, Obj::L(_)))),
        "at" => {
            if a < H || a == NONE {
                NONE
            } else {
                access(a, |o| {
                    if let Obj::L(v) = o {
                        v.get(b as usize).copied().unwrap_or(NONE)
                    } else {
                        NONE
                    }
                })
            }
        }
        "parse_json" => wire::dynamic(&serde_json::from_str(&t())?),
        "lookup" => {
            if a == NONE || a < H {
                NONE
            } else if access(a, |o| matches!(o, Obj::L(_))) {
                access(a, |o| {
                    if let Obj::L(v) = o {
                        v.get(b as usize).copied().unwrap_or(NONE)
                    } else {
                        NONE
                    }
                })
            } else {
                get(a, &u())
            }
        }
        "is_bool" => yes(a == 0 || a == 1),
        "is_object" => yes(a >= H && a != NONE && access(a, |o| matches!(o, Obj::M(_)))),
        "object_keys" | "object_values" => {
            if a < H || a == NONE {
                NONE
            } else {
                let pairs = access(a, |o| {
                    if let Obj::M(m) = o {
                        m.clone()
                    } else {
                        Map::new()
                    }
                });
                if op == "object_keys" {
                    list(pairs.into_keys().map(string).collect())
                } else {
                    list(pairs.into_values().collect())
                }
            }
        }
        "ensure_str" => {
            let k = u();
            let val = get(a, &k);
            if val == NONE {
                set(a, &k, c);
                c
            } else {
                val
            }
        }
        "std.json.find_escape" => {
            let bs = bytes(a);
            bs.iter()
                .enumerate()
                .skip(b as usize)
                .find(|(_, x)| **x == 34 || **x == 92 || **x < 32)
                .map(|(i, _)| i)
                .unwrap_or(bs.len()) as V
        }
        "std.num.parse_f64" => t().parse::<f64>().map(|v| new(Obj::F(v))).unwrap_or(NONE),
        "is_str" => yes(a >= H && a != NONE && matches_type_string(a)),
        "std.json.object" => obj(),
        "finish" => a,
        "std.text.lower" => string(t().to_lowercase()),
        "std.text.repeat" => string(t().repeat(b as usize)),
        "std.sys.Stdio.is_tty" => yes(unsafe { libc::isatty(a as i32) == 1 }),
        "splitn" => list(t().splitn(c as usize, &u()).map(string).collect()),

        "ref" => new(Obj::Cell(a)),
        "deref" => access(a, |o| {
            if let Obj::Cell(x) = o {
                *x
            } else {
                panic!("mut argument")
            }
        }),
        "update" => {
            access(a, |o| *o = Obj::Cell(b));
            0
        }
        "repeat" => list(vec![a; b as usize]),
        "to_bits" => (number(a) as f32).to_bits() as V,
        "std.f32.from_bits" => new(Obj::F(f32::from_bits(a as u32) as f64)),
        "std.f32.floor" => new(Obj::F(number(a).floor())),

        "float" => new(Obj::F(f64::from_bits(a))),
        "to_f64" => new(Obj::F(number(a))),
        "to_f32" => new(Obj::F(number(a) as f32 as f64)),
        "to_u64" => number(a) as u64,
        "to_u32" => number(a) as u32 as V,
        "to_u8" => number(a) as u8 as V,
        "neg" => new(Obj::F(-number(a))),
        "log2" => new(Obj::F(number(a).log2())),
        "abs" => new(Obj::F(number(a).abs())),
        "std.f64.hypot" => new(Obj::F(number(a).hypot(number(b)))),
        "std.f64.atan2" => new(Obj::F(number(a).atan2(number(b)))),
        "std.f64.pow" => new(Obj::F(number(a).powf(number(b)))),
        "std.f64.exp2" => new(Obj::F(number(a).exp2())),
        "std.f64.trunc" => new(Obj::F(number(a).trunc())),
        "max" if a < H && b < H => a.max(b),
        "min" if a < H && b < H => a.min(b),
        "max" | "std.f64.max" | "std.f32.max" => new(Obj::F(number(a).max(number(b)))),
        "min" | "std.f64.min" | "std.f32.min" => new(Obj::F(number(a).min(number(b)))),
        "floor" | "std.f64.floor" => new(Obj::F(number(a).floor())),
        "std.f64.ceil" => new(Obj::F(number(a).ceil())),
        "std.f32.sqrt" | "std.f64.sqrt" => new(Obj::F(number(a).sqrt())),
        "std.f32.cos" | "std.f64.cos" => new(Obj::F(number(a).cos())),
        "is_finite" | "std.f64.is_finite" => yes(number(a).is_finite()),
        "std.f32.sin" | "std.f64.sin" => new(Obj::F(number(a).sin())),
        "std.f64.exp" => new(Obj::F(number(a).exp())),
        "+" | "-" | "*" | "/" | "<" | ">" | "<=" | ">=" => {
            let (l, r) = (number(a), number(b));
            match op {
                "<" => yes(l < r),
                ">" => yes(l > r),
                "<=" => yes(l <= r),
                ">=" => yes(l >= r),
                _ if a < H && b < H => match op {
                    "+" => a + b,
                    "-" => a - b,
                    "*" => a * b,
                    _ => a / b,
                },
                _ => new(Obj::F(match op {
                    "+" => l + r,
                    "-" => l - r,
                    "*" => l * r,
                    _ => l / r,
                })),
            }
        }
        "bounds" => list(vec![a, b]),
        "std.text.find_byte_in" => {
            let (lo, hi) = access(b, |o| {
                if let Obj::L(v) = o {
                    (v[0] as usize, v[1] as usize)
                } else {
                    panic!()
                }
            });
            let data = bytes(a);
            data[lo..hi]
                .iter()
                .position(|x| *x == c as u8)
                .map(|i| i + lo)
                .unwrap_or(hi) as V
        }

        "enter" => {
            with(|s| s.frames.push(vec![]));
            0
        }
        "leave" => {
            for id in with(|s| s.frames.pop().unwrap()) {
                with(|s| s.files.remove(&id));
                if let Some(p) = with(|s| s.temps.remove(&id)) {
                    let _ = fs::remove_dir_all(p);
                }
            }
            0
        }
        "defer" => {
            with(|s| s.frames.last_mut().unwrap().push(a));
            0
        }
        "error" => with(|s| s.error),
        "catch" => with(|s| std::mem::take(&mut s.error)),
        "fail" => raise(a),
        "execute_plan" => raise(set(
            obj(),
            "why",
            string("unsupported: only local tagged scratch builds"),
        )),
        "obj" | "Map.new" | "Set.new" => obj(),
        "list" => list(vec![]),
        "std.bytes.Bytes.with_capacity" => new(Obj::B(vec![])),
        "bytes" | "Vec.filled" => new(Obj::B(vec![0; a as usize])),
        "get" => get(a, &u()),
        "set" => set(a, &u(), c),
        "range" => list((a..b).collect()),
        "index" | "byte" => access(a, |o| match o {
            Obj::L(l) => l[b as usize],
            Obj::B(v) => v[b as usize] as V,
            Obj::S(s) => s.as_bytes()[b as usize] as V,
            _ => panic!(),
        }),
        "assign" => {
            access(a, |o| match o {
                Obj::L(l) => l[b as usize] = c,
                Obj::B(v) => v[b as usize] = c as u8,
                _ => panic!(),
            });
            c
        }
        "slice" => {
            if matches_type_string(a) {
                string(
                    t().get(b as usize..c as usize)
                        .ok_or(io::ErrorKind::InvalidInput)?,
                )
            } else {
                new(Obj::B(bytes(a)[b as usize..c as usize].to_vec()))
            }
        }
        "clone" => new(access(a, |o| o.clone())),
        "length" => {
            if access(a, |o| matches!(o, Obj::M(_))) {
                get(a, "len")
            } else {
                len(a)
            }
        }
        "is_none" => yes(a == NONE),
        "is_some" => yes(a != NONE),
        "std.time.wall_ns" => std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos() as V,
        "std.sys.Env.arg" => env::args().nth(a as usize + 1).map(string).unwrap_or(NONE),
        "len" => len(a),
        "push" => {
            push(a, b);
            a
        }
        "push_str" | "push_bytes" => {
            let v = bytes(b);
            access(a, |o| {
                if let Obj::B(x) = o {
                    x.extend(v)
                }
            });
            a
        }
        "sort" => {
            let mut l = access(a, |o| {
                if let Obj::L(x) = o {
                    std::mem::take(x)
                } else {
                    panic!()
                }
            });
            l.sort_by_key(|v| text(*v));
            access(a, |o| *o = Obj::L(l));
            a
        }
        "clear" => {
            access(a, |o| *o = Obj::B(vec![]));
            a
        }
        "insert" if access(a, |o| matches!(o, Obj::L(_))) => access(a, |o| {
            if let Obj::L(l) = o {
                if b as usize <= l.len() {
                    l.insert(b as usize, c);
                    1
                } else {
                    0
                }
            } else {
                0
            }
        }),
        "insert" => {
            let k = u();
            let fresh = get(a, &k) == NONE;
            set(a, &k, if c == NONE { 1 } else { c });
            yes(fresh)
        }
        "get_view" | "get_cloned" => get(a, &u()),
        "contains" => {
            let s = u();
            let (mut found, l) = access(a, |o| match o {
                Obj::M(m) => (m.contains_key(&s), vec![]),
                Obj::S(x) => (x.contains(&s), vec![]),
                Obj::L(l) => (false, l.clone()),
                _ => panic!(),
            });
            found |= l.iter().any(|v| text(*v) == s);
            yes(found)
        }
        "starts_with" => yes(t().starts_with(&u())),
        "ends_with" => yes(t().ends_with(&u())),
        "std.text.split" | "split" => list(t().split(&u()).map(string).collect()),
        "split_whitespace" => list(t().split_whitespace().map(string).collect()),
        "trim" => string(t().trim()),
        "split_once" => t()
            .split_once(&u())
            .map(|(x, y)| set(set(obj(), "before", string(x)), "after", string(y)))
            .unwrap_or(NONE),
        "concat" => string(t() + &u()),
        "eq" => yes(equal(a, b)),
        "std.bytes.eq" => yes(bytes(a) == bytes(b)),
        "std.text.parse_u64" => t().parse::<u64>().ok().filter(|v| *v < H).unwrap_or(NONE),
        "std.text.strip_prefix" => t().strip_prefix(&u()).map(string).unwrap_or(NONE),
        "std.text.to_bytes" => new(Obj::B(bytes(a))),
        "std.text.decimal_len" => t().len() as V,
        "std.text.ascii_lower_str" => string(t().to_ascii_lowercase()),
        "std.text.is_ascii_lower" => yes((a as u8).is_ascii_lowercase()),
        "std.text.is_ascii_digit" => yes((a as u8).is_ascii_digit()),
        "std.text.is_ascii_alnum" => yes((a as u8).is_ascii_alphanumeric()),
        "std.crypto.sha256" => new(Obj::B(Sha256::digest(bytes(a)).to_vec())),
        "std.enc.hex_32" => string(
            bytes(a)
                .iter()
                .map(|v| format!("{v:02x}"))
                .collect::<String>(),
        ),
        "std.json.encode" if a < H => string(a.to_string()),
        "std.json.encode" if a == NONE => string("null"),
        "std.json.encode" if access(a, |o| matches!(o, Obj::F(_))) => string(t()),
        "std.json.encode" => {
            let l = access(a, |o| {
                if let Obj::L(x) = o {
                    Some(x.clone())
                } else {
                    None
                }
            });
            string(if let Some(l) = l {
                serde_json::to_string(&l.into_iter().map(text).collect::<Vec<_>>())?
            } else {
                serde_json::to_string(&t())?
            })
        }
        "std.json.decode" => serde_json::from_str::<Vec<String>>(&t())
            .map(|l| list(l.into_iter().map(string).collect()))
            .unwrap_or(NONE),
        "std.os.linux" => yes(cfg!(target_os = "linux")),
        "std.Vec.new" | "Vec.new" => list(vec![]),
        "Vec.with_capacity" => list(Vec::with_capacity(a.min(16384) as usize)),
        "std.bytes.of_str" => new(Obj::B(bytes(a))),
        "std.bytes.Bytes.new" => new(Obj::B(vec![])),
        "std.text.from_utf8_lossy" => string(String::from_utf8_lossy(&bytes(a))),
        "push_byte" => {
            push(a, b);
            a
        }
        "std.os.args" => list(env::args().skip(1).map(string).collect()),
        "std.sys.Process.ignore_sigpipe" => 0,
        "std.sys.Stdio.eprintln" => {
            eprintln!("{}", t());
            0
        }
        "std.sys.Stdio.write_out" => {
            io::stdout().write_all(&bytes(a))?;
            0
        }
        "std.sys.Env.var" => env::var(t()).map(string).unwrap_or(NONE),
        "std.sys.home_dir" => env::var("HOME").map(string).unwrap_or(NONE),
        "std.path.normalize" => string(norm(&t())),
        "std.path.join" => string(Path::new(&t()).join(u()).to_string_lossy()),
        "std.path.parent" => Path::new(&t())
            .parent()
            .map(|x| string(x.to_string_lossy()))
            .unwrap_or(NONE),
        "std.path.file_name" => Path::new(&t())
            .file_name()
            .map(|x| string(x.to_string_lossy()))
            .unwrap_or(NONE),
        "std.sys.Fs.resolve" => {
            let mut p = env::current_dir()?.join(t());
            let mut rest = vec![];
            while !p.try_exists()? {
                rest.push(p.file_name().ok_or(io::ErrorKind::NotFound)?.to_owned());
                p.pop();
            }
            let mut p = p.canonicalize()?;
            p.extend(rest.into_iter().rev());
            string(p.to_string_lossy())
        }
        "std.sys.Fs.stat" => {
            let s = fs::symlink_metadata(t())?;
            let id = obj();
            for (k, v) in [
                ("dev", s.dev()),
                ("inode", s.ino()),
                ("mode", s.mode() as V),
                ("len", s.len()),
            ] {
                set(id, k, v);
            }
            set(
                id,
                "kind",
                string(if s.is_dir() {
                    "Dir"
                } else if s.is_file() {
                    "File"
                } else if s.is_symlink() {
                    "Symlink"
                } else {
                    "Other"
                }),
            )
        }
        "std.sys.Fs.list" => {
            let mut v = vec![];
            for e in fs::read_dir(t())? {
                v.push(set(obj(), "name", string(e?.file_name().to_string_lossy())))
            }
            list(v)
        }
        "std.sys.Fs.read_link" => string(fs::read_link(t())?.to_string_lossy()),
        "attributes" => attrs(&t())?,
        "std.sys.Fs.read" => new(Obj::B(fs::read(t())?)),
        "std.sys.Fs.read_text" => string(fs::read_to_string(t())?),
        "std.sys.Fs.exists" => yes(Path::new(&t()).try_exists()?),
        "std.sys.Fs.make_dir_all" => {
            fs::create_dir_all(t())?;
            0
        }
        "unix.utimensat" | "unix.symlink" | "unix.chmod" => unix::invoke(op, a)?,
        "std.os.AT_FDCWD" => libc::AT_FDCWD as u32 as V,
        "std.os.AT_SYMLINK_NOFOLLOW" => libc::AT_SYMLINK_NOFOLLOW as V,
        "std.ffi.CStr.from_str" => {
            CString::new(t()).map_err(|_| io::ErrorKind::InvalidInput)?;
            a
        }
        "std.sys.io" => set(set(obj(), "kind", a), "path", b),
        "std.sys.Fs.create_dir" => {
            fs::create_dir(t())?;
            0
        }
        "std.sys.Fs.create_dir_mode" => {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(b as u32).create(t())?;
            0
        }
        "std.sys.Fs.copy_file" => {
            use std::os::unix::fs::OpenOptionsExt;
            let mut src = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(t())?;
            let mut dst = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(u())?;
            io::copy(&mut src, &mut dst)?
        }
        "std.sys.Fs.remove" => {
            fs::remove_file(t())?;
            0
        }
        "std.sys.Fs.rename" => {
            fs::rename(t(), u())?;
            0
        }
        "std.sys.Fs.write" => {
            let path = t();
            let tmp = Path::new(&path).with_extension(format!("new-{}", std::process::id()));
            fs::File::create_new(&tmp)?.write_all(&bytes(b))?;
            fs::rename(tmp, path)?;
            0
        }
        "std.os.temp_dir" => {
            let p = format!("{}/{}-{}", t(), u(), std::process::id());
            fs::create_dir(&p)?;
            let id = string(p.clone());
            with(|s| s.temps.insert(id, p));
            id
        }
        "std.sys.Fs.open" => {
            let file = if u() == "Read" {
                fs::File::open(t())?
            } else {
                fs::File::create_new(t())?
            };
            let id = obj();
            with(|s| s.files.insert(id, file));
            id
        }
        "std.sys.Fs.close" => {
            with(|s| s.files.remove(&a));
            0
        }
        "std.sys.Fs.write_all" => {
            let data = bytes(b);
            with(|s| s.files.get_mut(&a).unwrap().write_all(&data))?;
            0
        }
        "std.sys.Fs.read_some" => {
            let mut v = vec![0; 262144];
            let n = with(|s| s.files.get_mut(&a).unwrap().read(&mut v))?;
            v.truncate(n);
            access(b, |o| *o = Obj::B(v));
            n as V
        }
        _ => panic!("unresolved runtime symbol {op}"),
    })
}

#[no_mangle]
pub unsafe extern "C" fn rt(p: *const i8, a: V, b: V, c: V) -> V {
    if *p == b':' as i8 {
        // Literal size comes from the compiler and can include embedded NULs.
        return string(
            std::str::from_utf8(std::slice::from_raw_parts(p.add(1).cast(), a as usize)).unwrap(),
        );
    }
    let op = CStr::from_ptr(p.cast()).to_str().unwrap();
    call(op, a, b, c)
        .unwrap_or_else(|e| raise(set(set(obj(), "kind", string(e.to_string())), "path", a)))
}

fn number(n: V) -> f64 {
    if n < H {
        n as f64
    } else {
        access(n, |o| {
            if let Obj::F(x) = o {
                *x
            } else {
                panic!("expected number")
            }
        })
    }
}

#[no_mangle]
pub extern "C" fn blood_exit(code: V) -> i32 {
    let e = with(|s| s.error);
    if e == 0 {
        return code as i32;
    }
    for key in ["why", "message", "kind"] {
        let v = get(e, key);
        if v != NONE {
            eprintln!("{}", text(v));
            break;
        }
    }
    1
}

mod bridge;
