// The Blood reader consumes one header at a time. Payloads are kept in the
// caller's verified byte buffer. No path is opened by this adapter.
use super::*;

pub fn decompress(data: &[u8], limit: u64) -> Option<Vec<u8>> {
    let mut output = Vec::new();
    flate2::read::MultiGzDecoder::new(data)
        .take(limit.saturating_add(1))
        .read_to_end(&mut output)
        .ok()?;
    ((output.len() as u64) <= limit).then_some(output)
}

fn padded(size: u64) -> Option<u64> {
    size.checked_add(511).map(|n| n & !511).filter(|n| *n < H)
}

fn checked_header(data: &[u8]) -> Option<&tar::Header> {
    if data.len() != 512 {
        return None;
    }
    let h = tar::Header::from_byte_slice(data);
    let sum: u32 = data
        .iter()
        .enumerate()
        .map(|(i, b)| {
            if (148..156).contains(&i) {
                32
            } else {
                *b as u32
            }
        })
        .sum();
    if h.cksum().ok()? != sum {
        return None;
    }
    Some(h)
}
fn header(data: &[u8]) -> Option<V> {
    let h = checked_header(data)?;
    let kind = match h.entry_type() {
        tar::EntryType::XHeader => "Pax",
        tar::EntryType::Regular => "Regular",
        tar::EntryType::Directory => "Directory",
        tar::EntryType::Symlink => "Symlink",
        tar::EntryType::Link => "Hardlink",
        _ => return None,
    };
    let path = String::from_utf8(h.path_bytes().into_owned()).ok()?;
    let link = String::from_utf8(h.link_name_bytes().unwrap_or_default().into_owned()).ok()?;
    let size = h.size().ok()?;
    padded(size)?;
    let entry = obj();
    set(entry, "path", string(path));
    set(entry, "link", string(link));
    set(entry, "kind", string(kind));
    set(entry, "size", size);
    set(entry, "mode", h.mode().ok()? as V);
    set(entry, "uid", int(h.uid().ok()? as i128));
    set(entry, "gid", int(h.gid().ok()? as i128));
    Some(entry)
}

pub fn reader() -> V {
    let id = obj();
    set(id, "offset", 0);
    set(id, "skip", 0);
    set(id, "remaining", 0);
    set(id, "zeros", 0);
    set(id, "block", new(Obj::B(Vec::new())))
}

pub fn invoke(op: &str, id: V, arg: V) -> Option<V> {
    let offset = get(id, "offset");
    if offset >= H {
        return None;
    }
    match op {
        "offset" => Some(offset),
        "push" => {
            let data = bytes(arg);
            let block = get(id, "block");
            access(block, |o| match o {
                Obj::B(v) if data.len() <= 512 - v.len() => {
                    v.extend(data);
                    Some(0)
                }
                _ => None,
            })
        }
        "skip_data" => {
            let n = get(id, "skip");
            set(id, "offset", offset.checked_add(n).filter(|v| *v < H)?);
            set(id, "skip", 0);
            Some(n)
        }
        "next" => {
            let block = get(id, "block");
            let data = bytes(block);
            if data.len() < 512 {
                return Some(string("NeedMore"));
            }
            access(block, |o| *o = Obj::B(vec![]));
            set(id, "offset", offset.checked_add(512).filter(|v| *v < H)?);
            let remaining = get(id, "remaining");
            if remaining > 0 {
                let take = remaining.min(512);
                access(get(id, "pax"), |o| {
                    if let Obj::B(v) = o {
                        v.extend_from_slice(&data[..take as usize]);
                    }
                });
                set(id, "remaining", remaining - take);
                return Some(string("NeedMore"));
            }
            if data.iter().all(|b| *b == 0) {
                if get(id, "pax") != NONE {
                    return None;
                }
                let zeros = get(id, "zeros") + 1;
                set(id, "zeros", zeros);
                return Some(string(if zeros == 2 { "End" } else { "NeedMore" }));
            }
            let h = header(&data)?;
            set(id, "zeros", 0);
            let pax = get(id, "pax");
            if text(get(h, "kind")) == "Pax" {
                if pax != NONE || get(h, "size") > 16 * 1024 * 1024 {
                    return None;
                }
                set(id, "remaining", get(h, "size"));
                set(id, "pax", new(Obj::B(Vec::new())));
                return Some(string("NeedMore"));
            }
            if pax != NONE {
                for item in tar::PaxExtensions::new(&bytes(pax)) {
                    let item = item.ok()?;
                    match item.key().ok()? {
                        "path" => {
                            set(h, "path", string(item.value().ok()?));
                        }
                        "linkpath" => {
                            set(h, "link", string(item.value().ok()?));
                        }
                        name @ ("uid" | "gid" | "size") => {
                            let value = item.value().ok()?.parse::<u64>().ok()?;
                            if value >= H {
                                return None;
                            }
                            set(h, name, value);
                        }
                        _ => {}
                    }
                }
                set(id, "pax", NONE);
            }
            set(id, "skip", padded(get(h, "size"))?);
            let step = set(obj(), "@tag", string("Entry"));
            Some(set(step, "0", h))
        }
        _ => None,
    }
}

#[cfg(kani)]
#[kani::proof]
fn aligned_skip() {
    let n: u64 = kani::any();
    if let Some(k) = padded(n) {
        assert!(k >= n && k < H && k - n < 512 && k % 512 == 0);
    } else {
        assert!(n > H - 512);
    }
    kani::cover!(n == 513);
    kani::cover!(n == u64::MAX);
}

#[test]
fn gzip_limits_and_header_checksum() {
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    enc.write_all(b"abc").unwrap();
    let data = enc.finish().unwrap();
    assert_eq!(decompress(&data, 3).unwrap(), b"abc");
    assert!(decompress(&data, 2).is_none());
    assert!(decompress(&data[..data.len() - 1], 10).is_none());
    let mut h = tar::Header::new_ustar();
    h.set_path("file").unwrap();
    h.set_size(513);
    h.set_mode(0o600);
    h.set_uid(0);
    h.set_gid(0);
    h.set_cksum();
    assert_eq!(get(header(h.as_bytes()).unwrap(), "size"), 513);
    h.as_mut_bytes()[0] ^= 1;
    assert!(header(h.as_bytes()).is_none());
    assert!(header(&[0; 511]).is_none());
}

// Decoder checkpoints are plain Blood records. Replace the input on each
// push so clones can inspect different candidate trailers independently.
pub fn gzip(op: &str, a: V, b: V, c: V) -> io::Result<V> {
    match op {
        "compress" => {
            let mut writer =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            writer.write_all(&bytes(a))?;
            Ok(new(Obj::B(writer.finish()?)))
        }
        "GzipDecoder.with_options" => {
            let d = obj();
            set(d, "limit", get(a, "max_out"));
            set(d, "data", new(Obj::B(vec![])));
            set(d, "members", 0);
            Ok(set(d, "bytes_out", 0))
        }
        "GzipDecoder.members" => Ok(get(a, "members")),
        "GzipDecoder.bytes_out" => Ok(get(a, "bytes_out")),
        "GzipDecoder.finish" | "GzipDecoder.push_bounded" => {
            let finish = op.ends_with("finish");
            let mut data = bytes(get(a, "data"));
            if !finish {
                data.extend(bytes(b));
            }
            let max = bits(get(a, "limit"));
            let mut decoded = Vec::new();
            let read = flate2::bufread::GzDecoder::new(&data[..])
                .take(max.saturating_add(1))
                .read_to_end(&mut decoded);
            if decoded.len() as u64 > max {
                return Ok(raise(string("OutputTooLarge")));
            }
            let old = get(a, "bytes_out") as usize;
            if old > decoded.len() {
                return Ok(raise(string("Corrupt")));
            }
            let count = decoded.len();
            codec::append(if finish { b } else { c }, &decoded[old..])?;
            set(a, "data", new(Obj::B(data)));
            set(a, "bytes_out", count as V);
            match read {
                Ok(_) => {
                    set(a, "members", 1);
                    Ok((count - old) as V)
                }
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof && !finish => {
                    Ok((count - old) as V)
                }
                Err(e) => Ok(raise(string(if e.kind() == io::ErrorKind::UnexpectedEof {
                    "Truncated"
                } else if e.to_string().contains("checksum") {
                    "ChecksumMismatch"
                } else {
                    "Corrupt"
                }))),
            }
        }
        _ => Err(io::ErrorKind::InvalidInput.into()),
    }
}

fn pax(data: &[u8], start: usize) -> Option<V> {
    let tail = data.get(start..)?;
    let space = tail.iter().position(|&b| b == b' ')?;
    let size = std::str::from_utf8(&tail[..space])
        .ok()?
        .parse::<usize>()
        .ok()?;
    let record = tail.get(..size)?.strip_suffix(b"\n")?;
    let key = space + 1;
    let eq = key + record.get(key..)?.iter().position(|&b| b == b'=')?;
    if eq == key {
        return None;
    }
    let v = obj();
    for (name, offset) in [
        ("key_start", key),
        ("key_end", eq),
        ("val_start", eq + 1),
        ("val_end", size - 1),
        ("next", size),
    ] {
        set(v, name, (start + offset) as V);
    }
    Some(v)
}

fn write_header(args: V) -> Option<V> {
    let [h, layout, kind, out] = process::array(args).ok()?.try_into().ok()?;
    if text(layout) != "Ustar" {
        return None;
    }
    let mut header = tar::Header::new_ustar();
    let raw = header.as_ustar_mut()?;
    let path = text(get(h, "path"));
    let name = path.as_bytes();
    let name = if name.len() > raw.name.len() {
        let sep = name
            .iter()
            .enumerate()
            .rfind(|(i, b)| {
                **b == b'/' && *i <= raw.prefix.len() && name.len() - i - 1 <= raw.name.len()
            })?
            .0;
        raw.prefix[..sep].copy_from_slice(&name[..sep]);
        &name[sep + 1..]
    } else {
        name
    };
    raw.name[..name.len()].copy_from_slice(name);
    raw.typeflag = [kind as u8];
    header.set_mode(0o644);
    header.set_size(get(h, "size"));
    header.set_cksum();
    codec::append(out, header.as_bytes()).ok()?;
    Some(0)
}

pub fn block(op: &str, a: V, b: V, c: V) -> Option<V> {
    match op {
        "tar.Options.standard" => Some(string("standard")),
        "tar.Header.file" => Some(set(set(obj(), "path", a), "size", b)),
        "tar.write_header_into" => write_header(a),
        "tar.pad_size" => Some(bits(a).wrapping_neg() & 511),
        "tar.push_zero_bytes" => {
            let n = usize::try_from(bits(b)).ok()?;
            access(a, |out| {
                let Obj::B(v) = out else { return None };
                let len = v.len().checked_add(n)?;
                v.try_reserve(n).ok()?;
                v.resize(len, 0);
                Some(0)
            })
        }
        "tar.push_pax_record" => {
            let value = format!(" {}={}\n", text(b), text(c));
            let mut size = value.len() + 1;
            while size != value.len() + size.to_string().len() {
                size = value.len() + size.to_string().len();
            }
            codec::append(a, format!("{size}{value}").as_bytes()).ok()?;
            Some(0)
        }
        "tar.pax_record_at" => pax(&bytes(a), c as usize),
        "tar.is_zero_block" => {
            let data = bytes(a);
            Some((data.len() == 512 && data.iter().all(|&b| b == 0)) as V)
        }
        "tar.decode_raw_header" => {
            let data = bytes(a);
            let block = checked_header(&data)?;
            let h = set(obj(), "size", block.size().ok()?);
            if get(h, "size") >= H {
                return None;
            }
            set(h, "kind_flag", data[156] as V);
            Some(set(
                h,
                "layout",
                string(if block.as_ustar().is_some() {
                    "Ustar"
                } else {
                    "Other"
                }),
            ))
        }
        "tar.normalize_path" => {
            let path = text(a);
            if path.starts_with('/') || path.contains('\0') || path.split('/').any(|p| p == "..") {
                return None;
            }
            let clean = path
                .split('/')
                .filter(|p| !matches!(*p, "" | "."))
                .collect::<Vec<_>>()
                .join("/");
            (!clean.is_empty()).then(|| string(clean))
        }
        _ => None,
    }
}

#[test]
fn pax_offsets_and_rejected_lengths() {
    let record = pax(b"xx8 k=abc\n", 2).unwrap();
    assert_eq!(get(record, "key_start"), 4);
    assert_eq!(get(record, "val_end"), 9);
    assert_eq!(get(record, "next"), 10);
    for bad in [
        "0 k=abc\n",
        "9 k=abc\n",
        "8 k=abcX",
        "7 =abc\n",
        "8 k:abc\n",
    ] {
        assert!(pax(bad.as_bytes(), 0).is_none());
    }
    let data = new(Obj::B(vec![1]));
    assert_eq!(
        block("tar.push_zero_bytes", data, int(u64::MAX as i128), 0),
        None
    );
    assert_eq!(bytes(data), [1]);
}
