// Portable byte-lane semantics. The vector widths here are byte counts.
use super::*;

fn invalid() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

pub fn apply(op: &str, a: V, b: V, c: V) -> io::Result<V> {
    let out = match op {
        "std.simd.u16x16.splat" => return Ok(list(vec![a & 65535; 16])),
        "std.simd.u16x16.to_array" => return Ok(graph::duplicate(a)),
        "std.simd.u16x16.load" => {
            let input = bytes(a);
            let block = input
                .get(b as usize..)
                .and_then(|v| v.get(..32))
                .ok_or_else(invalid)?;
            return Ok(list(
                block
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| u16::from_le_bytes(*p) as V)
                    .collect(),
            ));
        }
        _ if op.starts_with("lane.") && access(a, |o| matches!(o, Obj::L(_))) => {
            let words = |v: V| {
                access(v, |o| {
                    if let Obj::L(items) = o {
                        Some(items.clone())
                    } else {
                        None
                    }
                })
                .ok_or_else(invalid)
            };
            let x = words(a)?;
            let y = if b < H { vec![b; x.len()] } else { words(b)? };
            if x.len() != 16 || y.len() != 16 {
                return Err(invalid());
            }
            return Ok(list(
                x.into_iter()
                    .zip(y)
                    .map(|(x, y)| {
                        Ok(match op {
                            "lane.+" => (x + y) & 65535,
                            "lane.&" => x & y,
                            "lane.lshr" => x.checked_shr(y as u32).unwrap_or_default(),
                            _ => return Err(invalid()),
                        })
                    })
                    .collect::<io::Result<_>>()?,
            ));
        }
        "std.simd.u8x16.splat" => vec![a as u8; 16],
        "std.simd.u8x32.splat" => vec![a as u8; 32],
        "std.simd.u32x4.splat" => (a as u32).to_le_bytes().repeat(4),
        "std.simd.u8x16.from_array" | "std.simd.u8x32.from_array" | "to_array" => bytes(a),
        "std.simd.u8x16.load"
        | "std.simd.u8x32.load"
        | "std.bytes.load_u64_le"
        | "std.bytes.load_u32_le"
        | "std.bytes.load_u16_le" => {
            let n = match op {
                "std.simd.u8x32.load" => 32,
                "std.bytes.load_u64_le" => 8,
                "std.bytes.load_u32_le" => 4,
                "std.bytes.load_u16_le" => 2,
                _ => 16,
            };
            let start = b as usize;
            let block = bytes(a);
            let block = block
                .get(start..)
                .and_then(|v| v.get(..n))
                .ok_or_else(invalid)?;
            if n < 16 {
                let mut raw = [0; 8];
                raw[..n].copy_from_slice(block);
                return Ok(int(u64::from_le_bytes(raw) as i128));
            }
            block.to_vec()
        }
        "std.simd.u8x16.store" | "std.simd.u8x32.store" | "std.simd.u32x4.store" => {
            let value = bytes(a);
            let start = c as usize;
            let end = start.checked_add(value.len()).ok_or_else(invalid)?;
            access(b, |o| {
                if let Obj::B(v) = o {
                    v.get_mut(start..end).map(|d| d.copy_from_slice(&value))
                } else {
                    None
                }
            })
            .ok_or_else(invalid)?;
            return Ok(0);
        }
        "std.simd.u8x16.select" => {
            let (mask, x, y) = (bytes(a), bytes(b), bytes(c));
            if mask.len() != 16 || x.len() != 16 || y.len() != 16 {
                return Err(invalid());
            }
            (0..16)
                .map(|i| if mask[i] != 0 { x[i] } else { y[i] })
                .collect()
        }
        "bitmask" => {
            let lanes = bytes(a);
            if lanes.len() > 32 {
                return Err(invalid());
            }
            return Ok(lanes
                .iter()
                .enumerate()
                .fold(0, |mask, (i, b)| mask | (((b >> 7) as V) << i)));
        }
        "std.simd.u8x32.swizzle" | "swizzle" => {
            let table = bytes(a);
            bytes(b)
                .iter()
                .map(|&i| table.get(i as usize).copied().unwrap_or(0))
                .collect()
        }
        _ => {
            let x = bytes(a);
            let y = if b < H {
                vec![b as u8; x.len()]
            } else {
                bytes(b)
            };
            if x.len() != y.len() {
                return Err(invalid());
            }
            x.into_iter()
                .zip(y)
                .map(|(x, y)| {
                    Ok(match op {
                        "lane.lshr" => x.checked_shr(y as u32).unwrap_or(0),
                        "lane.shl" => x.checked_shl(y as u32).unwrap_or(0),
                        "lane.&" => x & y,
                        "lane.|" => x | y,
                        "lane.^" => x ^ y,
                        "lane.+" => x.wrapping_add(y),
                        "lane.-" => x.wrapping_sub(y),
                        "lane.<" => {
                            if x < y {
                                255
                            } else {
                                0
                            }
                        }
                        "lane.==" => {
                            if x == y {
                                255
                            } else {
                                0
                            }
                        }
                        "lane.>=" => {
                            if x >= y {
                                255
                            } else {
                                0
                            }
                        }
                        _ => return Err(invalid()),
                    })
                })
                .collect::<io::Result<_>>()?
        }
    };
    Ok(new(Obj::B(out)))
}

#[test]
fn store_checks_entire_range_before_writing() {
    let dst = new(Obj::B(vec![9; 17]));
    let v = apply("std.simd.u32x4.splat", 0x04030201, 0, 0).unwrap();
    assert!(apply("std.simd.u32x4.store", v, dst, 2).is_err());
    assert_eq!(bytes(dst), [9; 17]);
    apply("std.simd.u32x4.store", v, dst, 1).unwrap();
    assert_eq!(&bytes(dst)[1..], &[1, 2, 3, 4].repeat(4));
}
