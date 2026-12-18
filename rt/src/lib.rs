#[cfg(unix)]
mod archive;
mod arena;
mod cli;
#[cfg(unix)]
mod codec;
mod graph;
#[cfg(unix)]
mod http;
mod lanes;
#[cfg(unix)]
mod net;
mod numeric;
#[cfg(unix)]
mod posix;
#[cfg(unix)]
mod process;
mod scan;
#[cfg(unix)]
mod shared;
#[cfg(unix)]
mod tasks;
mod xml;
#[cfg(unix)]
mod zip;
use numeric::{bits, int, integer};
#[cfg(unix)]
mod unix;
#[cfg(target_arch = "wasm32")]
mod wasm;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
mod wire;
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::BTreeMap as Map,
    env,
    ffi::{CStr, CString},
    fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};
type V = u64;
const NONE: V = V::MAX;
const H: V = 1 << 63;
#[derive(Clone, Debug)]
enum Obj {
    #[cfg(unix)]
    Mailbox(std::sync::Arc<tasks::Mailbox>),
    #[cfg(unix)]
    Shared(std::sync::Arc<shared::Shared>),
    Sha256(Box<Sha256>),
    Sha512(Box<sha2::Sha512>),
    F(f64),
    Int(i128),
    Cell(V),
    S(String),
    // Number of Some constructors around an absent innermost value.
    NestedNone(u64),
    B(Vec<u8>),
    L(Vec<V>),
    M(Map<String, V>),
}
#[derive(Default)]
struct State {
    roots: arena::Roots,
    scan: scan::Index,
    #[cfg(unix)]
    tasks: tasks::Tasks,
    #[cfg(unix)]
    held: Vec<shared::Held>,
    #[cfg(unix)]
    supervisor: process::Supervisor,
    #[cfg(unix)]
    sockets: Map<V, net::Socket>,
    layers: Map<String, V>,
    bindings: Vec<Map<String, V>>,
    boxes: Map<V, V>,
    next_box: V,
    objs: Vec<Obj>,
    #[cfg(unix)]
    actions: Map<V, process::Files>,
    #[cfg(unix)]
    attrs: Map<V, process::Settings>,
    error: V,
    files: Map<V, fs::File>,
}
thread_local! {static ST:RefCell<State>=RefCell::default();}
fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    ST.with(|s| f(&mut s.borrow_mut()))
}
fn new(o: Obj) -> V {
    with(|s| {
        if let Some(i) = s.roots.free.pop() {
            s.objs[i] = o;
            H + i as V
        } else {
            s.objs.push(o);
            H + s.objs.len() as V - 1
        }
    })
}
fn access<T>(v: V, f: impl FnOnce(&mut Obj) -> T) -> T {
    with(|s| {
        let slot = (v - H) as usize;
        s.scan.invalidate(slot);
        f(&mut s.objs[slot])
    })
}
fn inspect<T>(v: V, f: impl FnOnce(&Obj) -> T) -> T {
    with(|s| f(&s.objs[(v - H) as usize]))
}
fn string(s: impl Into<String>) -> V {
    new(Obj::S(s.into()))
}
fn list(a: Vec<V>) -> V {
    new(Obj::L(a))
}
fn option_depth(v: V) -> Option<u64> {
    if v == NONE {
        return Some(0);
    }
    if v < H {
        return None;
    }
    access(v, |o| {
        if let Obj::NestedNone(n) = o {
            Some(*n)
        } else {
            None
        }
    })
}

fn obj() -> V {
    new(Obj::M(Map::new()))
}
fn set(a: V, k: &str, v: V) -> V {
    access(a, |o| {
        if let Obj::M(m) = o {
            if let Some(slot) = m.get_mut(k) {
                *slot = v;
            } else {
                m.insert(k.into(), v);
            }
        } else {
            panic!("{k}")
        }
    });
    a
}
fn field(a: V, k: &str) -> V {
    if k == "items" && a >= H && a != NONE && access(a, |o| matches!(o, Obj::B(_) | Obj::L(_))) {
        a
    } else {
        get(a, k)
    }
}
fn get(a: V, k: &str) -> V {
    if a < H || a == NONE {
        return NONE;
    }
    inspect(a, |o| {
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
                (Obj::B(x), Obj::S(y)) | (Obj::S(y), Obj::B(x)) if x == y.as_bytes() => (),
                (Obj::B(x), Obj::B(y)) if x == y => (),
                (Obj::Int(x), Obj::Int(y)) if x == y => (),
                (Obj::NestedNone(x), Obj::NestedNone(y)) if x == y => (),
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
        Obj::Int(n) => n.to_string(),
        _ => format!("{o:?}"),
    })
}
fn bytes(a: V) -> Vec<u8> {
    access(a, |o| match o {
        Obj::S(s) => s.as_bytes().to_vec(),
        Obj::B(b) => b.clone(),
        Obj::L(v) => v.iter().map(|n| *n as u8).collect(),
        _ => panic!("bytes"),
    })
}
// jv_string resumes scanning the same document after each string or
// escape. Borrow its storage so looking for one byte never copies the input.
fn find_escape<T: Copy + Into<V>>(data: &[T], start: V) -> V {
    let mut i = start.min(data.len() as V) as usize;
    while i < data.len() {
        let c = data[i].into() as u8;
        if matches!(c, 0..=31 | b'"' | b'\\') {
            break;
        }
        i += 1;
    }
    i as V
}

#[cfg(kani)]
#[kani::proof]
#[kani::unwind(8)]
fn first_json_escape() {
    let data: [u8; 6] = kani::any();
    let start: u64 = kani::any();
    let end = find_escape(&data, start);
    assert!(end <= 6 && end >= start.min(6));
    for (i, c) in data.into_iter().enumerate() {
        let special = c < 32 || c == 34 || c == 92;
        if i as u64 >= start && (i as u64) < end {
            assert!(!special);
        }
        if i as u64 == end {
            assert!(special);
        }
    }
    kani::cover!(start == 0 && end == 5);
    kani::cover!(start == u64::MAX && end == 6);
}

#[test]
fn json_escape_offsets_and_backings() {
    let data = b"a\\b\"c\n";
    for id in [
        new(Obj::B(data.to_vec())),
        string(std::str::from_utf8(data).unwrap()),
        list(data.iter().copied().map(V::from).collect()),
    ] {
        for (start, want) in [(0, 1), (1, 1), (2, 3), (4, 5), (5, 5), (6, 6), (V::MAX, 6)] {
            assert_eq!(call("std.json.find_escape", id, start, 0).unwrap(), want);
        }
    }
    assert_eq!(find_escape(b"", 0), 0);
    for c in 0..=u8::MAX {
        let expected = if c < 32 || c == 34 || c == 92 { 0 } else { 1 };
        assert_eq!(find_escape(&[c], 0), expected);
    }
}

fn len(a: V) -> V {
    inspect(a, |o| match o {
        Obj::S(s) => s.len(),
        Obj::B(b) => b.len(),
        Obj::L(l) => l.len(),
        Obj::M(m) => m.len(),
        _ => panic!("length of non-collection"),
    }) as V
}
fn push(a: V, b: V) {
    let s = if matches_type_string(a) {
        text(b)
    } else {
        String::new()
    };
    // Appending leaves every indexed prefix unchanged.
    with(|st| match &mut st.objs[(a - H) as usize] {
        Obj::S(v) => v.push_str(&s),
        Obj::B(v) => v.push(b as u8),
        Obj::L(v) => v.push(b),
        _ => panic!(),
    })
}
fn matches_type_string(a: V) -> bool {
    inspect(a, |o| matches!(o, Obj::S(_)))
}
fn norm(p: &str) -> String {
    let mut path = PathBuf::new();
    for c in Path::new(p).components() {
        match c {
            Component::ParentDir => {
                if path.file_name().is_some() {
                    path.pop();
                } else if !path.has_root() {
                    path.push("..");
                }
            }
            Component::CurDir => {}
            _ => path.push(c),
        }
    }
    if path.as_os_str().is_empty() {
        return ".".into();
    }
    path.to_string_lossy().into_owned()
}

#[test]
fn lexical_normalization_preserves_relative_roots() {
    for (input, expected) in [
        (".", "."),
        ("./.", "."),
        ("a/..", "."),
        ("a/../../b", "../b"),
        ("../../a", "../../a"),
        ("/../x", "/x"),
    ] {
        assert_eq!(norm(input), expected);
        assert_eq!(norm(&norm(input)), expected);
    }
}
fn raise(e: V) -> V {
    with(|s| s.error = e);
    NONE
}
fn malformed() -> V {
    malformed_at(0)
}
fn malformed_at(at: usize) -> V {
    raise(set(
        set(obj(), "@tag", string("std.Malformed")),
        "at",
        at as V,
    ))
}
// Keep common operators out of the platform and library dispatch paths.
fn call(op: &str, a: V, b: V, c: V) -> io::Result<V> {
    let yes = |x: bool| x as V;
    Ok(match op {
        "index" | "byte" => inspect(a, |o| match o {
            Obj::L(l) => l[b as usize],
            Obj::B(v) => v[b as usize] as V,
            Obj::S(s) => s.as_bytes()[b as usize] as V,
            _ => panic!(),
        }),
        "ref" => new(Obj::Cell(a)),
        "deref" => access(a, |o| {
            if let Obj::Cell(x) = o {
                *x
            } else {
                panic!("mut argument")
            }
        }),
        "update" if access(a, |o| matches!(o, Obj::Cell(_))) => {
            access(a, |o| *o = Obj::Cell(b));
            0
        }
        "to_u64" => int(integer(a).map_or_else(|| number(a) as u64, |x| x as u64) as i128),
        "to_u32" => integer(a).map_or_else(|| number(a) as u32, |x| x as u32) as V,
        "to_u8" => integer(a).map_or_else(|| number(a) as u8, |x| x as u8) as V,
        "length" => {
            if access(a, |o| matches!(o, Obj::M(_))) {
                get(a, "len")
            } else {
                len(a)
            }
        }
        "chars" => list(text(a).chars().map(|ch| ch as V).collect()),
        "is_none" => yes(a == NONE),
        "is_some" => yes(a != NONE),
        "len" => len(a),
        "push" => {
            push(a, b);
            a
        }
        "signed" => int(a as i64 as i128),
        "std.enc.HEX_VALUES" => new(Obj::B(
            (0..=255u8)
                .map(|x| (x as char).to_digit(16).unwrap_or(255) as u8)
                .collect(),
        )),
        "std.bytes.load_u64_be" => {
            let data = bytes(a);
            let slice = data
                .get(b as usize..)
                .and_then(|s| s.first_chunk::<8>())
                .ok_or(io::ErrorKind::InvalidInput)?;
            int(u64::from_be_bytes(*slice) as i128)
        }
        "uint" => int(a as i128),
        "raw" => bits(a),
        "&" | "|" | "^" => numeric::bitwise(op, a, b)?,
        "complement" => {
            let n = integer(a).ok_or(io::ErrorKind::InvalidInput)?;
            if !matches!(b, 8 | 16 | 32 | 64) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            int(if c == 1 { !n } else { !n & ((1_i128 << b) - 1) })
        }
        "+" | "-" | "*" | "/" | "%" | "<" | ">" | "<=" | ">=" => numeric::arithmetic(op, a, b)?,
        "eq" => yes(equal(a, b)),
        "error" => with(|s| s.error),
        "obj" | "Map.new" | "Set.new" => obj(),
        _ => return library_call(op, a, b, c),
    })
}

fn library_call(op: &str, a: V, b: V, c: V) -> io::Result<V> {
    let t = || text(a);
    let u = || text(b);
    let yes = |x: bool| x as V;
    Ok(match op {
        _ if op.starts_with("std.simd.")
            || op.starts_with("lane.")
            || matches!(
                op,
                "swizzle"
                    | "bitmask"
                    | "to_array"
                    | "std.bytes.load_u64_le"
                    | "std.bytes.load_u32_le"
                    | "std.bytes.load_u16_le"
            ) =>
        {
            lanes::apply(op, a, b, c)?
        }
        "cap" => access(a, |o| match o {
            Obj::B(v) => v.capacity(),
            Obj::L(v) => v.capacity(),
            Obj::S(s) => s.capacity(),
            _ => 0,
        }) as V,
        "copy_within" => {
            let span = access(c, |o| if let Obj::L(v) = o { v.clone() } else { vec![] });
            let (src, n) = (span[0] as usize, span[1] as usize);
            let size = len(a) as usize;
            if src > size || b as usize > size || n > size - src || n > size - b as usize {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            access(a, |o| match o {
                Obj::B(v) => v.copy_within(src..src + n, b as usize),
                Obj::L(v) => v.copy_within(src..src + n, b as usize),
                _ => (),
            });
            a
        }
        "pop" => access(a, |o| match o {
            Obj::L(v) => v.pop().unwrap_or(NONE),
            Obj::B(v) => v.pop().map(V::from).unwrap_or(NONE),
            _ => NONE,
        }),
        #[cfg(unix)]
        _ if op.starts_with("http.") => http::invoke(op, a, b)?,
        #[cfg(unix)]
        "tls.TrustStore.from_pem" => http::trust_store(a)?,
        "tls.TrustStore.system" => 1,
        "tls.TrustStore.new" => 0,
        "std.enc.hex_digit_lower" => *b"0123456789abcdef"
            .get(a as usize)
            .ok_or(io::ErrorKind::InvalidInput)? as V,
        "std.sys.Time.now" => set(
            obj(),
            "ns",
            int(std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos() as i128),
        ),
        #[cfg(unix)]
        _ if op.starts_with("tls.") => codec::tls(op, a)?,
        #[cfg(unix)]
        "std.time.parse_rfc3339"
        | "std.time.format_rfc3339"
        | "std.enc.base64_decode"
        | "std.url.encode_component"
        | "std.url.decode_segment" => codec::convert(op, a, b, c)?,
        "std.num.parse_u64_radix" => {
            let radix = bits(b);
            if !(2..=36).contains(&radix) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            u64::from_str_radix(&t(), radix as u32)
                .map(|v| int(v as i128))
                .unwrap_or_else(|_| malformed())
        }
        "append_copy" => {
            let items = access(b, |o| o.clone());
            access(a, |out| match (out, items) {
                (Obj::B(dst), Obj::B(src)) => dst.extend(src),
                (Obj::L(dst), Obj::L(src)) => dst.extend(src),
                (Obj::L(dst), Obj::B(src)) => dst.extend(src.into_iter().map(V::from)),
                (Obj::B(dst), Obj::L(src)) => dst.extend(src.into_iter().map(|n| n as u8)),
                _ => (),
            });
            a
        }
        "layer_enter" => with(|s| {
            let base = s.bindings.len();
            s.bindings.push(s.layers.clone());
            base as V
        }),
        "layer_leave" => {
            with(|s| s.restore_bindings(a as usize));
            0
        }
        "capture_routes" => {
            // A provider forwarding a call must see the dependencies that
            // were active when it was introduced, including across fork.
            let prefix = format!("{}@", t());
            with(|s| {
                let routes = s
                    .layers
                    .range("route.".to_string()..)
                    .take_while(|(k, _)| k.starts_with("route."))
                    .map(|(k, v)| (format!("{prefix}{k}"), *v))
                    .collect::<Vec<_>>();
                s.layers.retain(|k, _| !k.starts_with(&prefix));
                s.layers.extend(routes);
            });
            0
        }
        "route_get" => {
            let key = t();
            let outer = if b == NONE {
                None
            } else {
                Some(format!("{}@{key}", u()))
            };
            with(|s| {
                outer
                    .as_ref()
                    .and_then(|k| s.layers.get(k))
                    .or_else(|| s.layers.get(&key))
                    .copied()
                    .unwrap_or(0)
            })
        }
        "route_set" => {
            let key = t();
            with(|s| s.layers.insert(key, b).unwrap_or(0))
        }
        "env_id" => with(|s| s.layers.get("@environment").copied().unwrap_or(0)),
        "bind_env" => with(|s| s.layers.insert("@environment".into(), a).unwrap_or(0)),
        "layer_set" => {
            let key = t();
            with(|s| s.layers.insert(key, b));
            0
        }
        "layer_get" => {
            let key = t();
            with(|s| s.layers.get(&key).copied()).ok_or(io::ErrorKind::NotFound)?
        }
        "upper" => string(t().to_ascii_uppercase()),
        "is_infinite" | "std.f64.is_infinite" => yes(number(a).is_infinite()),
        "is_nan" | "std.f64.is_nan" => yes(number(a).is_nan()),
        "trailing_zeros" => (bits(a).trailing_zeros() as V).min(b),
        "leading_zeros" => (bits(a).leading_zeros() as V).saturating_sub(64 - b),
        "count_ones" => bits(a).count_ones() as V,
        "push_u64_le" => {
            let value = bits(b).to_le_bytes();
            access(a, |o| {
                if let Obj::B(v) = o {
                    v.extend(value)
                }
            });
            a
        }
        "std.sys.Fs.temp_seed" => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos();
            use std::sync::atomic::{AtomicU64, Ordering};
            static STAMP: AtomicU64 = AtomicU64::new(0);
            let mut last = STAMP.load(Ordering::Relaxed);
            let stamp = loop {
                let next = (now as u64).max(last.saturating_add(1));
                match STAMP.compare_exchange_weak(last, next, Ordering::Relaxed, Ordering::Relaxed)
                {
                    Ok(_) => break next,
                    Err(actual) => last = actual,
                }
            };
            list(vec![std::process::id() as V, int(stamp as i128)])
        }
        "std.os.temp_name" => {
            let stamp = access(c, |o| if let Obj::L(v) = o { v.clone() } else { vec![] });
            string(format!(
                "{}/.{}.{}-{}",
                t(),
                u(),
                bits(stamp[0]),
                bits(stamp[1])
            ))
        }
        "std.hot.box_new_shared" => with(|s| {
            s.next_box += 1;
            s.boxes.insert(s.next_box, a);
            s.next_box
        }),
        "std.hot.try_box_take" => with(|s| {
            s.boxes
                .get_mut(&a)
                .map(|v| std::mem::replace(v, NONE))
                .unwrap_or(NONE)
        }),
        "std.hot.try_box_put" => with(|s| match s.boxes.get_mut(&a) {
            Some(slot) if *slot == NONE => {
                *slot = b;
                NONE
            }
            _ => b,
        }),
        "std.hot.try_box_into_inner" | "std.hot.box_drop" => {
            with(|s| s.boxes.remove(&a).unwrap_or(NONE))
        }
        "std.text.join" => {
            let items = access(a, |o| if let Obj::L(v) = o { v.clone() } else { vec![] });
            string(items.into_iter().map(text).collect::<Vec<_>>().join(&u()))
        }

        "variant_field" => {
            let value = get(a, &b.to_string());
            if value == NONE && b == 0 && a >= H && a != NONE {
                access(a, |o| {
                    if let Obj::M(m) = o {
                        if m.len() == 2 && m.contains_key("@tag") {
                            m.iter()
                                .find(|(k, _)| *k != "@tag")
                                .map_or(NONE, |(_, v)| *v)
                        } else {
                            NONE
                        }
                    } else {
                        NONE
                    }
                })
            } else {
                value
            }
        }
        "variant_is" => {
            let tag = if a == NONE || a < H || matches_type_string(a) {
                a
            } else {
                get(a, "@tag")
            };
            yes(text(tag).rsplit('.').next() == Some(&u()))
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
            access(a, |o| match o {
                Obj::B(buf) => buf.extend(val.as_bytes()),
                Obj::S(s) => s.push_str(&val),
                _ => (),
            });
            0
        }
        "std.f64.from_bits" => new(Obj::F(f64::from_bits(bits(a)))),
        "format_float" => {
            let val = serde_json::to_vec(&number(b))?;
            let n = val.len() as V;
            access(a, |o| *o = Obj::B(val));
            n
        }
        "to_i64" => int(integer(a).map_or_else(|| number(a) as i64, |x| x as i64) as i128),
        "to_i32" => int(integer(a).map_or_else(|| number(a) as i32, |x| x as i32) as i128),
        "to_u16" => integer(a).map_or_else(|| number(a) as u16, |x| x as u16) as V,
        "unwrap" if a == NONE => raise(set(obj(), "message", string("empty option"))),
        "some" => match option_depth(a) {
            Some(n) => new(Obj::NestedNone(
                n.checked_add(1).ok_or(io::ErrorKind::InvalidData)?,
            )),
            None => a,
        },
        "unwrap" | "option_inner" => match option_depth(a) {
            Some(0 | 1) => NONE,
            Some(n) => new(Obj::NestedNone(n - 1)),
            None => a,
        },
        "cli.parse_as" => cli::parse(b, c)?,
        #[cfg(unix)]
        op if op.starts_with("zip.") => zip::invoke(op, a, b, c),
        "xml.Scanner.with_options" | "xml.decode" | "xml.next" | "xml.push" | "xml.finish" => {
            xml::invoke(op, a, b)
        }
        "std.json.skip_ws" => access(a, |o| {
            let mut i = b as usize;
            while match o {
                Obj::L(v) => v.get(i).copied(),
                Obj::S(s) => s.as_bytes().get(i).copied().map(V::from),
                Obj::B(v) => v.get(i).copied().map(V::from),
                _ => None,
            }
            .is_some_and(|x| matches!(x, 9 | 10 | 13 | 32))
            {
                i += 1;
            }
            i as V
        }),
        "std.json.get_str" => {
            fn parse(src: &[u8], start: usize) -> Option<(String, usize)> {
                let input = src.get(start..)?;
                if input.first() != Some(&b'"') {
                    return None;
                }
                let mut parser = serde_json::Deserializer::from_slice(input).into_iter::<String>();
                let value = parser.next()?.ok()?;
                Some((value, start + parser.byte_offset()))
            }
            let result = access(a, |o| match o {
                Obj::S(s) => parse(s.as_bytes(), b as usize),
                Obj::B(v) => parse(v, b as usize),
                Obj::L(v) => parse(&v.iter().map(|n| *n as u8).collect::<Vec<_>>(), b as usize),
                _ => None,
            });
            let pair = obj();
            let (value, end) = result.map_or_else(
                || (malformed_at(b as usize), b),
                |(v, e)| (string(v), e as V),
            );
            set(pair, "value", value);
            set(pair, "end", end)
        }
        "std.text.push_hex_u64" => {
            let hex = format!("{:0width$x}", bits(b), width = c.min(16) as usize);
            push(a, string(hex));
            0
        }
        "std.json.skip_value" => {
            let src = t();
            let input = src.get(b as usize..).ok_or(io::ErrorKind::InvalidInput)?;
            let mut parser =
                serde_json::Deserializer::from_str(input).into_iter::<serde_json::Value>();
            match parser.next() {
                Some(Ok(_)) => b + parser.byte_offset() as V,
                _ => raise(set(obj(), "at", b)),
            }
        }
        "std.num.parse_u64" => t()
            .parse::<u64>()
            .map(|n| int(n as i128))
            .unwrap_or_else(|_| malformed()),
        "std.text.parse_u64" => t().parse::<u64>().map(|n| int(n as i128)).unwrap_or(NONE),
        "drop_front" => {
            if b > len(a) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            access(a, |o| match o {
                Obj::L(v) => {
                    v.drain(..b as usize);
                    Ok(())
                }
                Obj::B(v) => {
                    v.drain(..b as usize);
                    Ok(())
                }
                _ => Err(io::ErrorKind::InvalidInput),
            })?;
            0
        }
        "truncate" => {
            access(a, |o| match o {
                Obj::S(s) => s.truncate(b as usize),
                Obj::L(l) => l.truncate(b as usize),
                Obj::B(v) => v.truncate(b as usize),
                _ => panic!("truncate"),
            });
            0
        }
        "ceil" => new(Obj::F(number(a).ceil())),
        "asin" => new(Obj::F(number(a).asin())),
        "acos" => new(Obj::F(number(a).acos())),
        "round" | "std.f64.round" => new(Obj::F(number(a).round())),
        "fract" => new(Obj::F(number(a).fract())),
        "std.f64.atan" | "atan" => new(Obj::F(number(a).atan())),
        "std.f64.to_bits" | "to_bits64" => int(number(a).to_bits() as i128),
        "std.u64.saturating_sub" => int(bits(a).saturating_sub(bits(b)) as i128),
        "std.u64.wrapping_add" => int(bits(a).wrapping_add(bits(b)) as i128),
        "wrapping_add" | "wrapping_mul" | "wrapping_sub" => {
            let value = match op {
                "wrapping_add" => bits(a).wrapping_add(bits(b)),
                "wrapping_sub" => bits(a).wrapping_sub(bits(b)),
                _ => bits(a).wrapping_mul(bits(b)),
            };
            int((value & (u64::MAX >> (64 - c))) as i128)
        }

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
        "json_lookup" => {
            let key = u();
            if a == NONE || a < H {
                return Ok(malformed());
            }
            access(a, |o| match o {
                Obj::M(m) => m.get(&key).copied(),
                Obj::L(v) => v.get(b as usize).copied(),
                _ => None,
            })
            .unwrap_or_else(malformed)
        }
        "lookup_required" => {
            let item = call("lookup", a, b, c)?;
            if item == NONE {
                raise(set(obj(), "@tag", string("std.NotFound")))
            } else {
                item
            }
        }
        "lookup" => {
            if a == NONE || a < H {
                NONE
            } else if access(a, |o| matches!(o, Obj::B(_))) {
                access(a, |o| {
                    if let Obj::B(v) = o {
                        v.get(b as usize).copied().map(V::from).unwrap_or(NONE)
                    } else {
                        NONE
                    }
                })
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
        "is_number" => yes(a >= H && a != NONE && access(a, |o| matches!(o, Obj::F(_)))),
        "json_number" => set(obj(), "text", string(t())),
        "char_count" => t().chars().count() as V,
        "is_bool" => yes(a == 0 || a == 1),
        "is_object" => yes(a >= H && a != NONE && access(a, |o| matches!(o, Obj::M(_)))),
        "integer_keys" | "object_keys" | "object_values" => {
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
                if op == "integer_keys" {
                    list(
                        pairs
                            .into_keys()
                            .map(|k| {
                                k.parse::<u64>()
                                    .map(|n| int(n as i128))
                                    .map_err(|_| io::ErrorKind::InvalidData)
                            })
                            .collect::<Result<_, _>>()?,
                    )
                } else if op == "object_keys" {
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
        "std.json.find_escape" => access(a, |o| match o {
            Obj::S(s) => Ok(find_escape(s.as_bytes(), b)),
            Obj::B(v) => Ok(find_escape(v, b)),
            Obj::L(v) => Ok(find_escape(v, b)),
            _ => Err(io::Error::from(io::ErrorKind::InvalidInput)),
        })?,
        "std.num.parse_f64_bytes" => match std::str::from_utf8(&bytes(a))
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
        {
            Some(f) => new(Obj::F(f)),
            None => malformed(),
        },
        "std.num.parse_f64" => t()
            .parse::<f64>()
            .map(|v| new(Obj::F(v)))
            .unwrap_or_else(|_| malformed()),
        "is_str" => yes(a >= H && a != NONE && matches_type_string(a)),
        "std.json.object" => obj(),
        "finish" if a >= H && a != NONE => {
            let hash = access(a, |o| {
                if let Obj::Sha256(h) = o {
                    Some(h.finalize_reset().to_vec())
                } else if let Obj::Sha512(h) = o {
                    Some(h.finalize_reset().to_vec())
                } else {
                    None
                }
            });
            hash.map_or(a, |v| new(Obj::B(v)))
        }
        "finish" => a,
        "std.text.push_u64" | "std.text.push_f64_shortest" => {
            let digits = if op == "std.text.push_u64" {
                bits(b).to_string()
            } else {
                let value = number(b);
                if value.is_finite() {
                    serde_json::to_string(&value)?
                } else {
                    value.to_string()
                }
            };
            access(a, |o| match o {
                Obj::S(s) => {
                    s.push_str(&digits);
                    Ok::<_, io::Error>(())
                }
                _ => Err(io::ErrorKind::InvalidInput.into()),
            })?;
            0
        }
        "std.text.lower" | "lower" => string(t().to_lowercase()),
        "std.text.repeat" => string(t().repeat(b as usize)),
        #[cfg(unix)]
        "std.sys.Stdio.is_tty" => yes(unsafe { libc::isatty(a as i32) == 1 }),
        "splitn" => list(t().splitn(c as usize, &u()).map(string).collect()),

        #[cfg(unix)]
        "new_mutex" => shared::create(a),
        #[cfg(unix)]
        "mutex_enter" => shared::acquire(a)?,
        #[cfg(unix)]
        "mutex_leave" => shared::release(a, b)?,
        "repeat" => list(vec![a; b as usize]),
        "to_bits" => (number(a) as f32).to_bits() as V,
        "std.f32.from_bits" => new(Obj::F(f32::from_bits(a as u32) as f64)),
        "std.f32.floor" => new(Obj::F(number(a).floor())),

        "float" => new(Obj::F(f64::from_bits(a))),
        "to_f64" => new(Obj::F(number(a))),
        "to_f32" => new(Obj::F(number(a) as f32 as f64)),
        "neg" => integer(a).map_or_else(|| new(Obj::F(-number(a))), |i| int(-i)),
        "log2" => new(Obj::F(number(a).log2())),
        "abs" => integer(a).map_or_else(|| new(Obj::F(number(a).abs())), |x| int(x.abs())),
        "std.f64.hypot" => new(Obj::F(number(a).hypot(number(b)))),
        "atan2" | "std.f64.atan2" => new(Obj::F(number(a).atan2(number(b)))),
        "pow" | "std.f64.pow" => new(Obj::F(number(a).powf(number(b)))),
        "std.f64.exp2" => new(Obj::F(number(a).exp2())),
        "std.f64.trunc" => new(Obj::F(number(a).trunc())),
        "max" | "min" if integer(a).is_some() && integer(b).is_some() => {
            if (integer(a) > integer(b)) == (op == "max") {
                a
            } else {
                b
            }
        }
        "max" | "std.f64.max" | "std.f32.max" => new(Obj::F(number(a).max(number(b)))),
        "min" | "std.f64.min" | "std.f32.min" => new(Obj::F(number(a).min(number(b)))),
        "trunc" => new(Obj::F(number(a).trunc())),
        "std.bytes.store_u32_le_slice"
        | "std.bytes.store_u16_le_slice"
        | "std.bytes.store_u64_le_slice"
        | "std.bytes.store_u64_le"
        | "std.bytes.store_u32_le"
        | "std.bytes.store_u16_le" => {
            let value = bits(c).to_le_bytes();
            let start = usize::try_from(b).map_err(|_| io::ErrorKind::InvalidInput)?;
            let n = if op.contains("u32") {
                4
            } else if op.contains("u16") {
                2
            } else {
                8
            };
            access(a, |o| match o {
                Obj::B(v) => v
                    .get_mut(start..)?
                    .get_mut(..n)
                    .map(|p| p.copy_from_slice(&value[..n])),
                Obj::L(v) => v
                    .get_mut(start..)?
                    .get_mut(..n)
                    .map(|p| p.copy_from_slice(&value.map(V::from)[..n])),
                _ => None,
            })
            .ok_or(io::ErrorKind::InvalidInput)?;
            0
        }
        "clear_lowest" => int((bits(a) & bits(a).wrapping_sub(1)) as i128),
        "swap_bytes" => int((bits(a).swap_bytes() >> (64 - b)) as i128),
        "std.text.Char" => a,
        "std.text.lower_char" | "std.text.upper_char" | "std.text.from_scalar" => {
            let ch = char::from_u32(a as u32).unwrap_or(char::REPLACEMENT_CHARACTER);
            match op {
                "std.text.lower_char" => ch.to_lowercase().next().unwrap_or(ch) as V,
                "std.text.upper_char" => ch.to_uppercase().next().unwrap_or(ch) as V,
                _ => string(ch.to_string()),
            }
        }
        "std.text.scalar_len" => match a {
            0..=127 => 1,
            194..=223 => 2,
            224..=239 => 3,
            240..=244 => 4,
            _ => 1,
        },
        "scalar_at" => t()
            .get(b as usize..)
            .and_then(|s| s.chars().next())
            .ok_or(io::ErrorKind::InvalidInput)? as V,
        "std.text.is_ascii_alpha" => yes((a as u8).is_ascii_alphabetic()),

        "std.num.digit_value" => (a as u8 as char).to_digit(36).unwrap_or(255) as V,
        "std.text.i64_len" => t().len() as V,
        "push_u64_pad_start" => {
            let (width, pad) = access(c, |o| {
                if let Obj::L(v) = o {
                    Some((v[0], v[1]))
                } else {
                    None
                }
            })
            .ok_or(io::ErrorKind::InvalidInput)?;
            let mut s = bits(b).to_string();
            let pad = char::from_u32(pad as u32).ok_or(io::ErrorKind::InvalidInput)?;
            if width > s.len() as V {
                s = pad.to_string().repeat(width as usize - s.len()) + &s;
            }
            push(a, string(s));
            0
        }
        "push_u16_le" => {
            for byte in (bits(b) as u16).to_le_bytes() {
                push(a, byte as V);
            }
            0
        }
        "tan" => new(Obj::F(number(a).tan())),
        "ln" => new(Obj::F(number(a).ln())),
        "log10" => new(Obj::F(number(a).log10())),
        "cbrt" => new(Obj::F(number(a).cbrt())),
        "std.text.upper" => string(t().to_uppercase()),
        "std.text.trim" => string(t().trim()),
        "std.f64.fract" => new(Obj::F(number(a).fract())),
        "is_valid_utf8" | "std.bytes.is_valid_utf8" => yes(std::str::from_utf8(&bytes(a)).is_ok()),
        "std.crypto.sha384" => new(Obj::B(sha2::Sha384::digest(bytes(a)).to_vec())),
        "std.crypto.sha512" => new(Obj::B(sha2::Sha512::digest(bytes(a)).to_vec())),
        #[cfg(unix)]
        "std.hash.crc32" => crc32fast::hash(&bytes(a)) as V,
        "reverse" => {
            access(a, |o| match o {
                Obj::L(v) => v.reverse(),
                Obj::B(v) => v.reverse(),
                _ => (),
            });
            0
        }
        "swap" => {
            if b >= len(a) || c >= len(a) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            access(a, |o| match o {
                Obj::L(v) => v.swap(b as usize, c as usize),
                Obj::B(v) => v.swap(b as usize, c as usize),
                _ => (),
            });
            0
        }
        "push_scalar" => {
            let ch = char::from_u32(b as u32).unwrap_or(char::REPLACEMENT_CHARACTER);
            for &byte in ch.encode_utf8(&mut [0; 4]).as_bytes() {
                push(a, byte as V);
            }
            ch.len_utf8() as V
        }
        "push_u32_le" => {
            for byte in (bits(b) as u32).to_le_bytes() {
                push(a, byte as V);
            }
            0
        }
        "is_ok" | "is_err" => yes(text(get(a, "@tag")) == if op == "is_ok" { "Ok" } else { "Err" }),
        "std.text.with_capacity" => string(String::with_capacity(a as usize)),
        "std.text.decode_char" => {
            let s = t();
            let ch = s
                .get(b as usize..)
                .and_then(|v| v.chars().next())
                .ok_or(io::ErrorKind::InvalidInput)?;
            set(set(obj(), "c", ch as V), "len", ch.len_utf8() as V)
        }
        "std.text.show" => string(t()),
        "floor" | "std.f64.floor" => new(Obj::F(number(a).floor())),
        "std.f64.ceil" => new(Obj::F(number(a).ceil())),
        "std.f32.sqrt" | "std.f64.sqrt" => new(Obj::F(number(a).sqrt())),
        "std.f32.cos" | "std.f64.cos" => new(Obj::F(number(a).cos())),
        "is_finite" | "std.f64.is_finite" => yes(number(a).is_finite()),
        "std.f32.sin" | "std.f64.sin" => new(Obj::F(number(a).sin())),
        "std.f64.exp" => new(Obj::F(number(a).exp())),
        "bounds" => list(vec![a, b]),
        "std.text.find_byte_in"
        | "std.bytes.find"
        | "std.bytes.find_byte2"
        | "std.bytes.find_byte3" => {
            let (lo, hi) = access(b, |o| {
                if let Obj::L(v) = o {
                    (v[0] as usize, v[1] as usize)
                } else {
                    panic!()
                }
            });
            let data = bytes(a);
            let haystack = data.get(lo..hi).ok_or(io::ErrorKind::InvalidInput)?;
            let pos = if op == "std.bytes.find" {
                let needle = bytes(c);
                if needle.is_empty() {
                    Some(0)
                } else {
                    haystack.windows(needle.len()).position(|v| v == needle)
                }
            } else {
                if op.starts_with("std.bytes.find_byte") {
                    let options = bytes(c);
                    haystack.iter().position(|x| options.contains(x))
                } else {
                    haystack.iter().position(|x| *x == c as u8)
                }
            };
            pos.map(|i| i + lo).unwrap_or(hi) as V
        }

        "restore_error" => {
            if a != 0 {
                with(|s| s.error = a);
            }
            0
        }
        "catch" => with(|s| std::mem::take(&mut s.error)),
        "fail" => raise(a),
        "as_ptr" => a, // retain an arena handle, never expose a host pointer
        #[cfg(unix)]
        "std.os.EINVAL" => libc::EINVAL as V,
        #[cfg(unix)]
        "std.os.ENOTSUP" => libc::ENOTSUP as V,
        "list" => list(vec![]),
        "std.bytes.Bytes.with_capacity" => new(Obj::B(vec![])),
        "bytes" | "std.bytes.Bytes.zeroed" => new(Obj::B(vec![0; a as usize])),
        "Vec.filled" => new(Obj::B(vec![b as u8; a as usize])),
        "filled" => list(vec![b; a as usize]),
        "std.bytes.is_ascii" => yes(bytes(a).is_ascii()),
        "std.text.lines" => list(t().lines().map(string).collect()),
        "trim_end" => string(t().trim_end()),
        "is_empty" => yes(len(a) == 0),
        #[cfg(unix)]
        "into_vec" if access(a, |o| matches!(o, Obj::Mailbox(_))) => tasks::communicate(op, a, b)?,
        #[cfg(unix)]
        "std.sync.Channel.unbounded"
        | "std.sync.WaitFlag.new"
        | "close"
        | "notify_all"
        | "wait_timeout"
        | "sink"
        | "release"
        | "send"
        | "recv"
        | "try_recv" => tasks::communicate(op, a, b)?,
        "into_vec" => a,
        "to_vec" | "std.slice.to_vec" => new(access(a, |o| o.clone())),
        "std.text.from_utf8_slice" | "std.bytes.to_str_view" | "to_str" => {
            string(String::from_utf8(bytes(a)).map_err(|_| io::ErrorKind::InvalidData)?)
        }
        "find" | "find_from" => {
            let start = if op == "find" { 0 } else { c as usize };
            t().get(start..)
                .and_then(|s| s.find(&u()))
                .map(|i| (start + i) as V)
                .ok_or(io::ErrorKind::NotFound)?
        }
        "slice_mut" | "slice_u8_mut" if b == c && c <= len(a) => new(Obj::B(vec![])),
        "slice_u8_mut" if b == 0 && c == len(a) => a,
        "slice_u8_mut" => return Err(io::ErrorKind::Unsupported.into()),
        "reserve" => {
            access(a, |o| match o {
                Obj::B(v) => v.reserve(b as usize),
                Obj::L(v) => v.reserve(b as usize),
                Obj::S(v) => v.reserve(b as usize),
                _ => (),
            });
            a
        }
        "resize" => {
            access(a, |o| match o {
                Obj::B(v) => v.resize(b as usize, c as u8),
                Obj::L(v) => v.resize(b as usize, c),
                _ => (),
            });
            a
        }
        "remove" => {
            let key = u();
            access(a, |o| match o {
                Obj::L(v) if (b as usize) < v.len() => v.remove(b as usize),
                Obj::B(v) if (b as usize) < v.len() => v.remove(b as usize) as V,
                Obj::M(m) => m.remove(&key).unwrap_or(NONE),
                _ => NONE,
            })
        }
        #[cfg(unix)]
        "std.sys.Random.bytes" => {
            let mut buf = vec![0; bits(a) as usize];
            fs::File::open("/dev/urandom")?.read_exact(&mut buf)?;
            new(Obj::B(buf))
        }
        "get" => field(a, &u()),
        "set" if b < H => call("assign", a, b, c)?,
        "std.json.format_pretty" => string(serde_json::to_string_pretty(&serde_json::from_str::<
            serde_json::Value,
        >(&t())?)?),
        "add" | "set" => set(a, &u(), c),
        "range" => list((a..b).collect()),
        "assign" => {
            access(a, |o| match o {
                Obj::L(l) => l[b as usize] = c,
                Obj::B(v) => v[b as usize] = c as u8,
                _ => panic!(),
            });
            c
        }
        "slice" => {
            let from = usize::try_from(b).map_err(|_| io::ErrorKind::InvalidInput)?;
            let to = usize::try_from(c).map_err(|_| io::ErrorKind::InvalidInput)?;
            let range = from..to;
            let part = access(a, |o| match o {
                Obj::S(s) => s.get(range).map(|part| Obj::S(part.to_owned())),
                Obj::B(v) => v.get(range).map(|s| Obj::B(s.to_vec())),
                Obj::L(v) => v.get(range).map(|s| Obj::L(s.to_vec())),
                _ => None,
            })
            .ok_or(io::ErrorKind::InvalidInput)?;
            new(part)
        }
        "clone" => graph::duplicate(a),
        #[cfg(unix)]
        "join_ok" | "std.tasks.Task.join" => tasks::join(a, op == "join_ok")?,
        #[cfg(unix)]
        "scope_mark" => tasks::mark(),
        #[cfg(unix)]
        "scope_drain" => {
            tasks::drain(a);
            0
        }
        "std.sys.Stdio.read_in" => {
            let mut buf = [0; 8192];
            // Rust's stdin maps EBADF to EOF. The Blood reader must be
            // able to distinguish a failed read from a valid empty input.
            #[cfg(unix)]
            let n = loop {
                // SAFETY: buf is writable for exactly buf.len() bytes.
                let n =
                    unsafe { libc::read(libc::STDIN_FILENO, buf.as_mut_ptr().cast(), buf.len()) };
                if n >= 0 {
                    break n as usize;
                }
                let e = io::Error::last_os_error();
                if e.kind() != io::ErrorKind::Interrupted {
                    return Err(e);
                }
            };
            #[cfg(not(unix))]
            let n = io::stdin().read(&mut buf)?;
            access(a, |o| {
                if let Obj::B(v) = o {
                    v.extend(&buf[..n]);
                    Ok(())
                } else {
                    Err(io::ErrorKind::InvalidInput)
                }
            })?;
            n as V
        }
        #[cfg(unix)]
        "elapsed_ns" | "elapsed_ms" => {
            call("std.sys.Clock.now", NONE, NONE, NONE)?.saturating_sub(a)
                / if op == "elapsed_ms" { 1_000_000 } else { 1 }
        }
        #[cfg(unix)]
        "std.time.Timer.start" | "std.sys.Clock.now" => {
            let mut ts = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } != 0 {
                return Err(io::Error::last_os_error());
            }
            ts.tv_sec as V * 1_000_000_000 + ts.tv_nsec as V
        }
        "std.crypto.Wipe.wipe_in_place" | "std.mem.volatile_zero" | "zeroize" => {
            access(a, |o| match o {
                Obj::B(buf) => buf
                    .iter_mut()
                    .for_each(|v| unsafe { std::ptr::write_volatile(v, 0) }),
                Obj::L(buf) => buf
                    .iter_mut()
                    .for_each(|v| unsafe { std::ptr::write_volatile(v, 0) }),
                _ => panic!("expected a byte vector"),
            });
            0
        }
        "std.time.wall_ns" => std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos() as V,
        "std.sys.Env.arg" => env::args().nth(a as usize + 1).map(string).unwrap_or(NONE),
        "push_str" | "push_bytes" => {
            let v = bytes(b);
            access(a, |o| {
                if let Obj::B(x) = o {
                    x.extend(v)
                }
            });
            a
        }
        "sort" | "sort_u64" => {
            let mut l = access(a, |o| {
                if let Obj::L(x) = o {
                    std::mem::take(x)
                } else {
                    panic!()
                }
            });
            if op == "sort_u64" {
                l.sort_by_key(|v| bits(*v));
            } else {
                l.sort_by_key(|v| text(*v));
            }
            access(a, |o| *o = Obj::L(l));
            a
        }
        "clear" => {
            access(a, |o| match o {
                Obj::L(v) => v.clear(),
                Obj::B(v) => v.clear(),
                Obj::S(v) => v.clear(),
                Obj::M(v) => v.clear(),
                _ => (),
            });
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
        "index_of_str_opt" | "put" => {
            let key = u();
            if op == "put" {
                set(a, &key, c);
            }
            access(a, |o| {
                if let Obj::M(m) = o {
                    m.keys().position(|k| k == &key).map_or(NONE, |i| i as V)
                } else {
                    NONE
                }
            })
        }
        "get_view" | "get_cloned" => get(a, &u()),
        "singleton" => list(vec![a]),
        "slice_mut" if b == 0 && c == len(a) => a,
        "slice_mut" => return Err(io::ErrorKind::Unsupported.into()),
        "std.text.contains" | "contains" => {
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
        "std.text.split_whitespace" | "split_whitespace" => {
            list(t().split_whitespace().map(string).collect())
        }
        "trim" => string(t().trim()),
        "split_once" => t()
            .split_once(&u())
            .map(|(x, y)| set(set(obj(), "before", string(x)), "after", string(y)))
            .unwrap_or(NONE),
        "concat" => string(t() + &u()),
        "std.bytes.eq" => yes(bytes(a) == bytes(b)),
        "std.text.strip_prefix" => t().strip_prefix(&u()).map(string).unwrap_or(NONE),
        "std.text.strip_suffix" => t().strip_suffix(&u()).map(string).unwrap_or(NONE),
        "std.utf16.utf16_to_utf8_lossy" => string(access(a, |o| {
            if let Obj::L(v) = o {
                String::from_utf16_lossy(&v.iter().map(|x| *x as u16).collect::<Vec<_>>())
            } else {
                String::new()
            }
        })),
        "std.utf16.utf8_to_utf16" => list(t().encode_utf16().map(V::from).collect()),
        "std.text.to_bytes" => new(Obj::B(bytes(a))),
        "std.text.decimal_len" => t().len() as V,
        "std.text.ascii_lower_str" => string(t().to_ascii_lowercase()),
        "std.text.is_ascii_lower" => yes((a as u8).is_ascii_lowercase()),
        "std.text.is_ascii_digit" => yes((a as u8).is_ascii_digit()),
        "std.text.is_ascii_alnum" => yes((a as u8).is_ascii_alphanumeric()),
        "std.crypto.sha256" => new(Obj::B(Sha256::digest(bytes(a)).to_vec())),
        "std.crypto.Sha256.new" => new(Obj::Sha256(Box::default())),
        "std.crypto.Sha512.new" => new(Obj::Sha512(Box::default())),
        "update" => {
            let value = bytes(b);
            access(a, |o| {
                if let Obj::Sha256(h) = o {
                    h.update(&value);
                    Ok(())
                } else if let Obj::Sha512(h) = o {
                    h.update(&value);
                    Ok(())
                } else {
                    Err(io::ErrorKind::InvalidInput)
                }
            })?;
            0
        }
        "std.text.from_hex" | "std.enc.hex_decode" => {
            let raw = bytes(a);
            let mut out = Vec::new();
            if !raw.len().is_multiple_of(2) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            for p in raw.as_chunks::<2>().0 {
                let digit = |x: u8| (x as char).to_digit(16).ok_or(io::ErrorKind::InvalidInput);
                out.push((digit(p[0])? * 16 + digit(p[1])?) as u8);
            }
            if op == "std.text.from_hex" {
                new(Obj::B(out))
            } else {
                if out.len() as V > len(b) {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                for (i, v) in out.iter().enumerate() {
                    call("assign", b, i as V, *v as V)?;
                }
                out.len() as V
            }
        }
        #[cfg(unix)]
        "std.crypto.ed25519_verify_bytes" => {
            use ring::signature::{UnparsedPublicKey, ED25519};
            let valid = UnparsedPublicKey::new(&ED25519, bytes(a))
                .verify(&bytes(b), &bytes(c))
                .is_ok();
            string(if valid { "Valid" } else { "Invalid" })
        }
        "std.enc.hex_str" | "std.enc.hex_32" => string(
            bytes(a)
                .iter()
                .map(|v| format!("{v:02x}"))
                .collect::<String>(),
        ),
        "std.json.encode" if a < H => string(a.to_string()),
        "std.json.encode" if a == NONE => string("null"),
        "std.json.encode" if access(a, |o| matches!(o, Obj::F(_))) => string(t()),
        "std.json.encode" if access(a, |o| matches!(o, Obj::M(_))) => {
            string(wire::to_json(a, 0)?.to_string())
        }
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
        "std.os.target_os" => yes(cfg!(target_os = "macos")),
        "std.sys.Process.self_path" => string(env::current_exe()?.to_string_lossy()),
        "std.os.macos" => yes(cfg!(target_os = "macos")),
        "std.ffi.CNfds.from_u64" => a,
        "message" => match t().as_str() {
            "NotFound" => string("No such file or directory"),
            "Denied" => string("Permission denied"),
            "Exists" => string("File exists"),
            "NotDir" => string("Not a directory"),
            "IsDir" => string("Is a directory"),
            "NotEmpty" => string("Directory not empty"),
            "Invalid" => string("Invalid argument"),
            "BrokenPipe" => string("Broken pipe"),
            "TimedOut" => string("Connection timed out"),
            "UnexpectedEof" => string("unexpected end of file"),
            _ => string(io::Error::from_raw_os_error(get(a, "code") as i32).to_string()),
        },
        "std.os.linux" => yes(cfg!(target_os = "linux")),
        "std.Vec.new" | "Vec.new" => list(vec![]),
        "Vec.with_capacity" => list(Vec::with_capacity(a.min(16384) as usize)),
        "std.bytes.of_str" => new(Obj::B(bytes(a))),
        "std.bytes.Bytes.new" => new(Obj::B(vec![])),
        "std.text.from_utf8_lossy" => string(String::from_utf8_lossy(&bytes(a))),
        "push_byte" => {
            if matches_type_string(a) {
                if b > 127 {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                access(a, |o| {
                    if let Obj::S(s) = o {
                        s.push(b as u8 as char)
                    }
                });
            } else {
                push(a, b);
            }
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
        "std.path.OsPath.from_str" => a,
        "std.os.current_pid" => std::process::id() as V,
        "std.os.host_arch" => match std::env::consts::ARCH {
            "aarch64" => string("Aarch64"),
            "x86_64" => string("X86_64"),
            _ => NONE,
        },
        "std.path.trim_slashes" => t().trim_end_matches('/').len() as V,
        "std.path.host_flavor" => 0,
        "std.path.is_sep_in" => (b == 47) as V,
        "std.path.parent_in" | "std.path.file_name_in" => {
            let res = call(op.trim_end_matches("_in"), b, NONE, NONE)?;
            if res == NONE || text(res).is_empty() {
                return Err(io::ErrorKind::NotFound.into());
            }
            res
        }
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
        #[cfg(unix)]
        "std.sys.Fs.stat" | "std.os.lstat" => {
            let s = fs::symlink_metadata(t())?;
            let id = obj();
            set(
                id,
                "modified",
                set(
                    obj(),
                    "ns",
                    int(s.mtime() as i128 * 1_000_000_000 + s.mtime_nsec() as i128),
                ),
            );
            for (k, v) in [
                ("dev", s.dev()),
                ("inode", s.ino()),
                ("mode", s.mode() as V),
                ("uid", s.uid() as V),
                ("gid", s.gid() as V),
                (
                    "ctime",
                    set(
                        set(obj(), "sec", int(s.ctime() as i128)),
                        "nsec",
                        int(s.ctime_nsec() as i128),
                    ),
                ),
                ("len", s.len()),
            ] {
                set(id, k, if k == "ctime" { v } else { int(v as i128) });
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
        "std.sys.stat_ino" => get(a, "inode"),
        "std.sys.stat_size" => get(a, "len"),
        _ if op.starts_with("std.sys.stat_") => get(a, op.trim_start_matches("std.sys.stat_")),
        #[cfg(unix)]
        "tar.Options.raw" => string("raw"),
        #[cfg(unix)]
        "tar.Reader.with_options" if t() == "raw" => archive::reader(),
        #[cfg(unix)]
        op if op.starts_with("tar.") => archive::block(op, a, b, c).unwrap_or_else(malformed),
        "ok" => {
            if text(get(a, "@tag")) == "Ok" {
                get(a, "0")
            } else {
                NONE
            }
        }
        #[cfg(unix)]
        "tar_next" | "tar_push" | "tar_skip_data" | "tar_offset" => {
            archive::invoke(op.strip_prefix("tar_").unwrap(), a, b).unwrap_or(NONE)
        }
        #[cfg(unix)]
        "std.compress.gzip.decompress" => archive::decompress(&bytes(a), bits(b))
            .map(|v| new(Obj::B(v)))
            .unwrap_or(NONE),
        #[cfg(unix)]
        _ if op.starts_with("std.compress.gzip.") => {
            archive::gzip(&op["std.compress.gzip.".len()..], a, b, c)?
        }
        #[cfg(unix)]
        "std.hash.crc32_from" => {
            let mut h = crc32fast::Hasher::new_with_initial(a as u32);
            h.update(&bytes(b));
            h.finalize() as V
        }
        "borrow" => a,
        #[cfg(unix)]
        "raw_fd" => {
            use std::os::fd::AsRawFd;
            with(|s| s.files.get(&a).map(|f| f.as_raw_fd() as V)).ok_or(io::ErrorKind::NotFound)?
        }
        #[cfg(unix)]
        "std.os.fchmod" => {
            use std::os::{fd::AsRawFd, unix::fs::PermissionsExt};
            with(|s| {
                s.files
                    .values()
                    .find(|f| f.as_raw_fd() == a as i32)
                    .ok_or(io::ErrorKind::NotFound)?
                    .set_permissions(fs::Permissions::from_mode(b as u32))
            })?;
            0
        }
        #[cfg(unix)]
        op if op.starts_with("std.sys.Net.") || op == "std.sys.Dns.resolve" => {
            net::invoke(op, a, b, c)?
        }
        "std.sys.Process.pid" => std::process::id() as V,
        "std.time.millis" => int(bits(a) as i128 * 1_000_000),
        "std.sys.Sleep.sleep" | "std.time.sleep" => {
            std::thread::sleep(std::time::Duration::from_nanos(bits(a)));
            0
        }
        #[cfg(unix)]
        "std.os.EAGAIN" => libc::EAGAIN as V,
        #[cfg(unix)]
        #[cfg(unix)]
        "std.os.ECHILD" => libc::ECHILD as V,
        #[cfg(unix)]
        "std.os.EIO" => libc::EIO as V,
        #[cfg(unix)]
        "std.os.rmdir" => {
            fs::remove_dir(t())?;
            0
        }
        #[cfg(unix)]
        "std.os.into_raw" => {
            use std::os::fd::IntoRawFd;
            with(|s| s.files.remove(&a))
                .ok_or_else(|| io::Error::from_raw_os_error(libc::EBADF))?
                .into_raw_fd() as V
        }
        "std.sys.Fs.sync" => {
            with(|s| s.files.get(&a).ok_or(io::ErrorKind::NotFound)?.sync_all())?;
            0
        }
        "std.sys.Fs.lock" if u() == "ExclusiveNonBlocking" => {
            with(|s| {
                s.files
                    .get(&a)
                    .ok_or(io::ErrorKind::NotFound)?
                    .try_lock()
                    .map_err(io::Error::from)
            })?;
            0
        }
        "std.sys.Fs.list" => {
            let mut v = vec![];
            for e in fs::read_dir(t())? {
                let e = e?;
                let ty = e.file_type()?;
                let kind = if ty.is_dir() {
                    "Dir"
                } else if ty.is_file() {
                    "File"
                } else if ty.is_symlink() {
                    "Symlink"
                } else {
                    "Other"
                };
                let entry = set(obj(), "name", string(e.file_name().to_string_lossy()));
                v.push(set(entry, "kind", string(kind)))
            }
            list(v)
        }
        "std.sys.Fs.read_link" => string(fs::read_link(t())?.to_string_lossy()),
        "std.sys.Fs.read" => new(Obj::B(fs::read(t())?)),
        "std.sys.Fs.read_text" => string(fs::read_to_string(t())?),
        "std.sys.Fs.exists" => yes(Path::new(&t()).try_exists()?),
        "std.sys.Fs.make_dir_all" => {
            fs::create_dir_all(t())?;
            0
        }
        #[cfg(unix)]
        "std.sys.SIG_SETMASK" => libc::SIG_SETMASK as V,
        #[cfg(unix)]
        "std.sys.SIG_BLOCK" => libc::SIG_BLOCK as V,
        #[cfg(unix)]
        "std.sys.BATCH_GUARD_BITS" => unix::guard_bits(),
        #[cfg(unix)]
        "std.sys.ProcSys.sigmask" | "std.sys.ProcSys.sigpending" => unix::signals(op, a, b, c)?,
        #[cfg(unix)]
        "std.os.AT_FDCWD" => libc::AT_FDCWD as u32 as V,
        #[cfg(unix)]
        "std.os.AT_SYMLINK_NOFOLLOW" => libc::AT_SYMLINK_NOFOLLOW as V,
        "std.ffi.CStr.from_str" => {
            CString::new(t()).map_err(|_| io::ErrorKind::InvalidInput)?;
            a
        }
        "std.sys.io" | "std.sys.io_of" => set(set(obj(), "kind", a), "path", b),
        "std.sys.Fs.create_dir" => {
            fs::create_dir(t())?;
            0
        }
        #[cfg(unix)]
        "std.sys.Fs.create_dir_mode" | "std.os.mkdir" => {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(b as u32).create(t())?;
            0
        }
        #[cfg(unix)]
        "std.sys.Fs.copy_file" | "std.sys.Fs.copy_file_with" => {
            use std::os::unix::fs::OpenOptionsExt;
            let mut src = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(t())?;
            unix::publish(&u(), false, |dst| io::copy(&mut src, dst))?
        }
        "std.sys.Fs.remove_tree" => {
            fs::remove_dir_all(t())?;
            0
        }
        "std.sys.write_text" => {
            fs::write(t(), u())?;
            0
        }
        "std.sys.Fs.remove" => {
            let path = t();
            if fs::symlink_metadata(&path)?.is_dir() {
                fs::remove_dir(path)?
            } else {
                fs::remove_file(path)?
            }
            0
        }
        "std.sys.Fs.rename" => {
            fs::rename(t(), u())?;
            0
        }
        "std.sys.Fs.write" => {
            #[cfg(unix)]
            unix::publish(&t(), true, |file| file.write_all(&bytes(b)))?;
            #[cfg(not(unix))]
            fs::write(t(), bytes(b))?;
            0
        }
        "std.os.temp_dir" => {
            let prefix = u();
            if !matches!(
                Path::new(&prefix).components().next(),
                Some(Component::Normal(_))
            ) || prefix.contains('/')
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let builder = fs::DirBuilder::new();
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = builder;
                builder.mode(0o700);
                builder
            };
            let mut attempt = 0;
            loop {
                let p = format!("{}/{}-{}-{attempt}", t(), prefix, std::process::id());
                match builder.create(&p) {
                    Ok(()) => break string(p),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists && attempt < 4096 => {
                        attempt += 1
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        #[cfg(unix)]
        "std.os.O_WRONLY" => libc::O_WRONLY as V,
        #[cfg(unix)]
        "std.os.O_CREAT" => libc::O_CREAT as V,
        #[cfg(unix)]
        "std.os.O_EXCL" => libc::O_EXCL as V,
        #[cfg(unix)]
        "std.os.open" => {
            use std::os::unix::fs::OpenOptionsExt;
            let file = if b == libc::O_RDONLY as V || b == (libc::O_RDONLY | libc::O_CLOEXEC) as V {
                fs::File::open(t())?
            } else if b == libc::O_WRONLY as V {
                fs::OpenOptions::new().write(true).open(t())?
            } else if b == (libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL) as V {
                fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(c as u32)
                    .open(t())?
            } else {
                return Err(io::Error::from_raw_os_error(libc::EINVAL));
            };
            let id = obj();
            with(|s| s.files.insert(id, file));
            id
        }
        #[cfg(unix)]
        "std.sys.Fs.read_at" => {
            use std::os::unix::fs::FileExt;
            let [start, count] = process::array(b)?
                .try_into()
                .map_err(|_| io::ErrorKind::InvalidInput)?;
            let mut data = [0; 65536];
            let mut total = 0;
            while total < count {
                let n = (count - total).min(data.len() as V) as usize;
                let offset = start
                    .checked_add(total)
                    .ok_or(io::ErrorKind::InvalidInput)?;
                let got = with(|s| {
                    s.files
                        .get(&a)
                        .ok_or(io::ErrorKind::NotFound)?
                        .read_at(&mut data[..n], offset)
                })?;
                if got == 0 {
                    break;
                }
                codec::append(c, &data[..got])?;
                total += got as V;
            }
            total
        }
        #[cfg(unix)]
        "std.sys.which"
        | "std.sys.Signal.number"
        | "std.sys.Signals.open"
        | "std.sys.Signals.close"
        | "std.sys.Signals.try_recv"
        | "std.sys.spawn_stdin"
        | "std.sys.PipeChild.pid"
        | "std.sys.PipeChild.close"
        | "std.sys.Process.kill" => process::supervise(op, a, b)?,
        "std.sys.Process.exit" => std::process::exit(a as u8 as i32),
        #[cfg(unix)]
        "std.sys.command" => process::command(a),
        #[cfg(unix)]
        "std.sys.arg" => {
            push(get(a, "args"), b);
            0
        }
        #[cfg(unix)]
        "std.sys.Process.run" | "std.sys.Process.run_status" => {
            process::run(a, op.ends_with(".run"))?
        }
        #[cfg(unix)]
        "std.sys.Fs.open_mode_os" if u() == "CreateNew" => {
            use std::os::unix::fs::OpenOptionsExt;
            let file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode((c & 0o7777) as u32)
                .open(t())?;
            let id = obj();
            with(|s| s.files.insert(id, file));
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
        "std.sys.Fs.close" | "std.os.close_quiet" | "std.sys.close_quiet" => {
            with(|s| s.files.remove(&a));
            0
        }
        "std.sys.Fs.write_all" | "std.os.write_all" => {
            let data = bytes(b);
            with(|s| {
                s.files
                    .get_mut(&a)
                    .ok_or(io::ErrorKind::NotFound)?
                    .write_all(&data)
            })?;
            0
        }
        "std.sys.Fs.read_some" => {
            let mut v = vec![0; 262144];
            let n = with(|s| {
                s.files
                    .get_mut(&a)
                    .ok_or(io::ErrorKind::NotFound)?
                    .read(&mut v)
            })?;
            v.truncate(n);
            access(b, |o| *o = Obj::B(v));
            n as V
        }
        #[cfg(unix)]
        _ if op.starts_with("std.sys.Poll.")
            || matches!(
                op,
                "std.os.Libc.read"
                    | "std.os.Libc.write"
                    | "std.os.fcntl_nonblocking"
                    | "std.os.O_CLOEXEC"
                    | "std.os.O_RDONLY"
                    | "std.os.EINTR"
                    | "std.os.ENOSYS"
                    | "std.sys.WNOHANG"
                    | "std.sys.READABLE"
                    | "std.sys.WRITABLE"
                    | "std.sys.close_on_exec"
                    | "std.sys.close_raw"
                    | "std.sys.inherited_env"
                    | "std.sys.wait_exit"
                    | "std.sys.interest"
            ) =>
        {
            posix::invoke(op, a, b, c)?
        }
        #[cfg(unix)]
        _ if op.starts_with("unix.") || op.starts_with("std.sys.ProcSys.") => {
            process::invoke(op, a)?
        }
        _ => panic!("unresolved runtime symbol {op}"),
    })
}

/// # Safety
/// p points to a NUL-terminated UTF-8 opcode or a colon followed by a valid
/// UTF-8 literal of exactly a bytes, as emitted by the compiler.
#[no_mangle]
pub unsafe extern "C" fn rt(p: *const i8, a: V, b: V, c: V) -> V {
    if *p == b':' as i8 {
        // Literal size comes from the compiler and can include embedded NULs.
        return string(
            std::str::from_utf8(std::slice::from_raw_parts(p.add(1).cast(), a as usize)).unwrap(),
        );
    }
    // SAFETY: the compiler encodes its &str opcodes byte-for-byte in an
    // immutable LLVM constant. No user-provided data is parsed as an opcode.
    let bytes = CStr::from_ptr(p.cast()).to_bytes();
    debug_assert!(std::str::from_utf8(bytes).is_ok());
    let op = std::str::from_utf8_unchecked(bytes);
    // Static field names live in the IR. Dynamic map keys still use get/set.
    if let Some(key) = op.strip_prefix("get.") {
        return field(a, key);
    }
    if let Some(field) = op.strip_prefix("absent.") {
        return scan::absent(a, field, b, c);
    }
    if let Some(key) = op.strip_prefix("set.") {
        return set(a, key, c);
    }
    call(op, a, b, c).unwrap_or_else(|e| {
        use io::ErrorKind::*;
        #[cfg(unix)]
        let code = e.raw_os_error().unwrap_or(if e.kind() == WouldBlock {
            libc::EAGAIN
        } else {
            0
        });
        #[cfg(not(unix))]
        let code = e.raw_os_error().unwrap_or_default();
        let kind = match e.kind() {
            NotFound => string("NotFound"),
            AlreadyExists => string("Exists"),
            PermissionDenied => string("Denied"),
            IsADirectory => string("IsDir"),
            NotADirectory => string("NotDir"),
            DirectoryNotEmpty => string("NotEmpty"),
            BrokenPipe => string("BrokenPipe"),
            InvalidInput => string("Invalid"),
            TimedOut => string("TimedOut"),
            _ => set(obj(), "code", code as V),
        };
        let err = set(set(obj(), "kind", kind), "path", a);
        set(err, "message", string(e.to_string()));
        if op.starts_with("std.os.")
            || op.starts_with("unix.")
            || op.starts_with("std.sys.ProcSys.")
            || op == "std.sys.close_on_exec"
        {
            set(err, "code", code as V);
        }
        raise(err)
    })
}

fn number(n: V) -> f64 {
    if n < H {
        n as f64
    } else {
        access(n, |o| match o {
            Obj::F(x) => *x,
            Obj::Int(i) => *i as f64,
            _ => panic!("expected number"),
        })
    }
}

#[no_mangle]
pub extern "C" fn blood_exit(code: V) -> i32 {
    let e = with(|s| s.error);
    if e == 0 {
        return code as i32;
    }
    for key in ["why", "message", "text", "kind"] {
        let v = get(e, key);
        if v != NONE {
            eprintln!("{}", text(v));
            break;
        }
    }
    1
}

mod bridge;

#[test]
#[cfg(unix)]
fn file_ownership_and_stale_handles() {
    let path = string("/dev/null");
    let handle = call("std.os.open", path, libc::O_RDONLY as V, 0).unwrap();
    let raw = call("std.os.into_raw", handle, 0, 0).unwrap();
    call("std.sys.close_raw", raw, 0, 0).unwrap();
    assert_eq!(
        call("std.os.into_raw", handle, 0, 0)
            .unwrap_err()
            .raw_os_error(),
        Some(libc::EBADF)
    );
    assert_eq!(
        call("std.os.open", path, u64::MAX, 0)
            .unwrap_err()
            .raw_os_error(),
        Some(libc::EINVAL)
    );
    let buf = new(Obj::B(vec![42]));
    for op in [
        "std.sys.Fs.read_some",
        "std.sys.Fs.write_all",
        "std.os.write_all",
    ] {
        assert_eq!(
            call(op, handle, buf, 0).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
    assert_eq!(bytes(buf), [42]);
}

#[test]
#[cfg(unix)]
fn rmdir_keeps_nonempty_directory() {
    let base = string(env::temp_dir().to_string_lossy());
    let dir = call("std.os.temp_dir", base, string("bloodc-rmdir"), 0).unwrap();
    let path = Path::new(&text(dir)).join("file");
    fs::write(&path, "value").unwrap();
    assert_eq!(
        call("std.os.rmdir", dir, 0, 0).unwrap_err().kind(),
        io::ErrorKind::DirectoryNotEmpty
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "value");
    fs::remove_file(path).unwrap();
    call("std.os.rmdir", dir, 0, 0).unwrap();
}

#[test]
fn slice_respects_utf8_boundaries_and_retains_its_own_bytes() {
    let source = string("aβc");
    let part = call("slice", source, 1, 3).unwrap();
    assert_eq!(text(part), "β");
    assert_eq!(text(call("slice", source, 4, 4).unwrap()), "");
    for (from, to) in [(1, 2), (2, 3), (3, 1), (0, 5), (0, V::MAX)] {
        assert_eq!(
            call("slice", source, from, to).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    access(source, |s| *s = Obj::S(String::new()));
    assert_eq!(text(part), "β");
    let buf = new(Obj::B(vec![1, 2, 3]));
    assert_eq!(bytes(call("slice", buf, 1, 3).unwrap()), [2, 3]);
    assert_eq!(
        bytes(call("slice", list(vec![1, 2, 3]), 1, 3).unwrap()),
        [2, 3]
    );
}

#[test]
fn static_fields_agree_with_dynamic_keys_without_allocating_temporary_objects() {
    fn invoke(op: &CStr, a: V, b: V, c: V) -> V {
        assert!(op.to_str().is_ok() && !op.to_bytes().starts_with(b":"));
        // SAFETY: op is a terminated UTF-8 opcode and the test uses live values.
        unsafe { rt(op.as_ptr(), a, b, c) }
    }
    let record = obj();
    let key = string("value");
    let payload = string("content");
    let count = with(|s| s.objs.len() - s.roots.free.len());
    assert_eq!(invoke(c"get.value", record, NONE, NONE), NONE);
    assert_eq!(invoke(c"set.value", record, NONE, payload), record);
    assert_eq!(call("get", record, key, NONE).unwrap(), payload);
    call("set", record, key, 0).unwrap();
    assert_eq!(invoke(c"get.value", record, NONE, NONE), 0);
    assert_eq!(with(|s| s.objs.len() - s.roots.free.len()), count);
    for seq in [list(vec![1]), new(Obj::B(vec![2]))] {
        assert_eq!(invoke(c"get.items", seq, NONE, NONE), seq);
    }
    assert_eq!(invoke(c"get.items", record, NONE, NONE), NONE);
}
