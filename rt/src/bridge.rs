use super::*;
#[no_mangle]
pub extern "C" fn bc_reset() {
    with(|s| {
        // A C host may dispatch to another export while the outer Blood
        // frame still owns all its arguments, even for an invalid handle.
        if s.boxes.is_empty() && !s.roots.active() {
            let next_box = s.next_box;
            *s = State {
                next_box,
                ..State::default()
            };
        } else {
            s.error = 0;
        }
    });
}
#[no_mangle]
pub extern "C" fn bc_error() -> V {
    with(|s| s.error)
}
#[no_mangle]
pub extern "C" fn bc_box(x: f64) -> V {
    new(Obj::F(x))
}
#[no_mangle]
pub extern "C" fn bc_number(x: V) -> f64 {
    number(x)
}

#[no_mangle]
pub extern "C" fn bc_u64(x: u64) -> V {
    int(x as i128)
}
#[no_mangle]
pub extern "C" fn bc_i64(x: i64) -> V {
    int(x as i128)
}
#[no_mangle]
pub extern "C" fn bc_signed(x: i32) -> V {
    int(x as i128)
}
#[no_mangle]
pub extern "C" fn bc_integer(x: V) -> u64 {
    bits(x)
}

fn valid(buf: *const u8, n: u64, kind: u32) -> bool {
    #[cfg(target_arch = "wasm32")]
    let fits = wasm::fits(buf, n, kind);
    #[cfg(not(target_arch = "wasm32"))]
    let fits = n <= if kind == 3 { 16 * 1024 * 1024 } else { 8192 };
    !buf.is_null()
        && fits
        && match kind {
            1 => buf.cast::<f32>().is_aligned(),
            2 => buf.cast::<f64>().is_aligned(),
            3 => true,
            6 => buf.cast::<u16>().is_aligned(),
            4 | 5 => buf.cast::<u32>().is_aligned(),
            _ => false,
        }
}
// Safety: the C caller owns an initialized slice of the declared type.
// The tag and mutability flag are constants supplied by the generated bridge.
#[no_mangle]
pub unsafe extern "C" fn bc_import(buf: *const u8, n: u64, kind: u32, mutable: u32) -> V {
    if !valid(buf, n, kind) {
        return NONE;
    }
    let n = n as usize;
    let id = match kind {
        1 => list(
            std::slice::from_raw_parts(buf.cast::<f32>(), n)
                .iter()
                .map(|v| bc_box(*v as f64))
                .collect(),
        ),
        2 => list(
            std::slice::from_raw_parts(buf.cast::<f64>(), n)
                .iter()
                .map(|v| bc_box(*v))
                .collect(),
        ),
        3 => new(Obj::B(std::slice::from_raw_parts(buf, n).to_vec())),
        4 => list(
            std::slice::from_raw_parts(buf.cast::<u32>(), n)
                .iter()
                .map(|v| *v as V)
                .collect(),
        ),
        5 => list(
            std::slice::from_raw_parts(buf.cast::<i32>(), n)
                .iter()
                .copied()
                .map(|x| int(x as i128))
                .collect(),
        ),
        6 => list(
            std::slice::from_raw_parts(buf.cast::<u16>(), n)
                .iter()
                .copied()
                .map(V::from)
                .collect(),
        ),
        _ => return NONE,
    };
    if mutable == 0 {
        id
    } else {
        new(Obj::Cell(id))
    }
}
// Safety: the original mutable buffer must remain writable for the entire call.
#[no_mangle]
pub unsafe extern "C" fn bc_export(buf: *mut u8, n: u64, kind: u32, cell: V) -> u32 {
    if !valid(buf, n, kind) {
        return 1;
    }
    let n = n as usize;
    with(|state| {
        let get = |x: V| state.objs.get(x.wrapping_sub(H) as usize);
        let Some(Obj::Cell(id)) = get(cell) else {
            return 1;
        };
        match get(*id) {
            Some(Obj::B(v)) if kind == 3 && v.len() == n => {
                std::slice::from_raw_parts_mut(buf, n).copy_from_slice(v)
            }
            Some(Obj::L(v)) if v.len() == n => {
                for (i, x) in v.iter().enumerate() {
                    let val = if *x < H {
                        *x as f64
                    } else if let Some(Obj::Int(i)) = get(*x) {
                        *i as f64
                    } else if let Some(Obj::F(a)) = get(*x) {
                        *a
                    } else {
                        return 1;
                    };
                    match kind {
                        1 => buf.cast::<f32>().add(i).write(val as f32),
                        2 => buf.cast::<f64>().add(i).write(val),
                        4 => buf.cast::<u32>().add(i).write(val as u32),
                        5 => buf.cast::<i32>().add(i).write(val as i32),
                        6 => buf.cast::<u16>().add(i).write(val as u16),
                        _ => return 1,
                    }
                }
            }
            _ => return 1,
        }
        0
    })
}

#[test]
fn bridge_preserves_signed_values_and_rejects_invalid_slices() {
    assert_eq!(bc_integer(bc_u64(u64::MAX)), u64::MAX);
    assert_eq!(bc_integer(bc_i64(i64::MIN)) as i64, i64::MIN);
    assert!(!valid(std::ptr::null(), 1, 3));
    let signed = [i32::MIN, -1, 0, i32::MAX];
    let ptr = signed.as_ptr().cast();
    assert!(!valid(ptr, 8193, 5));
    assert!(!valid(ptr.wrapping_add(1), 1, 5));
    let unsigned = [0u16, u16::MAX];
    let mut a = [0i32; 4];
    let mut b = [0u16; 2];
    // SAFETY: All lengths fit the corresponding typed, initialized arrays.
    unsafe {
        let x = bc_import(ptr, 4, 5, 1);
        assert_eq!(bc_export(a.as_mut_ptr().cast(), 3, 5, x), 1);
        assert_eq!(bc_export(a.as_mut_ptr().cast(), 4, 5, x), 0);
        let y = bc_import(unsigned.as_ptr().cast(), 2, 6, 1);
        assert_eq!(bc_export(b.as_mut_ptr().cast(), 2, 6, y), 0);
    }
    assert_eq!(a, signed);
    assert_eq!(b, unsigned);
}

// A separate allocation keeps the borrowed native slice stable during calls
// back into the runtime. Only generated IR owns this pointer.
#[no_mangle]
pub extern "C" fn bc_buffer(id: V) -> *mut u8 {
    Box::into_raw(bytes(id).into_boxed_slice()).cast()
}
#[no_mangle]
pub extern "C" fn bc_host_result(raw: i64) -> V {
    int(raw as i128)
}

/// # Safety
/// Caller must pass a live bc_buffer allocation with its original length,
/// exactly once, after the host has stopped accessing it.
#[no_mangle]
pub unsafe extern "C" fn bc_release(data: *mut u8, n: usize, dst: V) {
    let buf = Box::from_raw(std::ptr::slice_from_raw_parts_mut(data, n));
    if dst != NONE {
        access(dst, |o| match o {
            Obj::L(v) => {
                for (x, y) in v.iter_mut().zip(buf.iter()) {
                    *x = V::from(*y)
                }
            }
            Obj::B(v) => v.copy_from_slice(&buf),
            _ => panic!("mutable byte slice expected"),
        })
    }
}

#[no_mangle]
pub extern "C" fn bc_host_env(key: V) -> V {
    env::var(text(key)).map(string).unwrap_or(NONE)
}

// The trusted C host borrows its strings until return. Convert the complete
// argument vector before giving up any Rust ownership.
#[cfg(unix)]
#[no_mangle]
pub extern "C" fn bc_strings(id: V, many: u32) -> *mut libc::c_void {
    if many == 0 {
        return CString::new(text(id))
            .expect("NUL in C string")
            .into_raw()
            .cast();
    }
    let strings = process::array(id)
        .expect("argument vector")
        .into_iter()
        .map(|v| CString::new(text(v)))
        .collect::<Result<Vec<_>, _>>()
        .expect("NUL in argument");
    let mut pointers: Vec<_> = strings.into_iter().map(CString::into_raw).collect();
    pointers.push(std::ptr::null_mut());
    Box::into_raw(pointers.into_boxed_slice()).cast()
}

/// # Safety
/// Caller must pass an unmodified live allocation from bc_strings with its
/// original mode exactly once, after all native uses have ended.
#[cfg(unix)]
#[no_mangle]
pub unsafe extern "C" fn bc_free_strings(data: *mut libc::c_void, many: u32) {
    if many == 0 {
        drop(CString::from_raw(data.cast()));
        return;
    }
    let p = data.cast::<*mut libc::c_char>();
    let mut n = 0;
    while !(*p.add(n)).is_null() {
        drop(CString::from_raw(*p.add(n)));
        n += 1
    }
    drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(p, n + 1)));
}

/// # Safety
/// The native host returns null or a readable NUL-terminated string, valid
/// until the next call. Copy it before releasing any argument buffers.
#[cfg(unix)]
#[no_mangle]
pub unsafe extern "C" fn bc_string_result(data: *const libc::c_char) -> V {
    if data.is_null() {
        NONE
    } else {
        string(CStr::from_ptr(data).to_string_lossy())
    }
}
