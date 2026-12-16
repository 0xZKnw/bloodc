use super::*;
#[no_mangle]
pub extern "C" fn bc_reset() {
    with(|s| *s = State::default());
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

fn valid(buf: *const u8, n: u64, kind: u32) -> bool {
    !buf.is_null()
        && n <= 8192
        && match kind {
            1 => buf.cast::<f32>().is_aligned(),
            2 => buf.cast::<f64>().is_aligned(),
            3 => true,
            4 => buf.cast::<u32>().is_aligned(),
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
                    } else if let Some(Obj::F(a)) = get(*x) {
                        *a
                    } else {
                        return 1;
                    };
                    match kind {
                        1 => buf.cast::<f32>().add(i).write(val as f32),
                        2 => buf.cast::<f64>().add(i).write(val),
                        4 => buf.cast::<u32>().add(i).write(*x as u32),
                        _ => return 1,
                    }
                }
            }
            _ => return 1,
        }
        0
    })
}
