// Classic single-disk ZIP, stored or raw DEFLATE. Never extract paths to disk.
// Blood supplies the already-compressed payload, its CRC and its Unix mode.
use super::*;
use std::collections::BTreeSet;
type Result<T> = std::result::Result<T, &'static str>;

fn entries(items: V) -> Vec<V> {
    access(
        items,
        |o| if let Obj::L(v) = o { v.clone() } else { vec![] },
    )
}

fn encode(items: V) -> Result<Vec<u8>> {
    let entries = entries(items);
    let count = u16::try_from(entries.len()).map_err(|_| "TooManyEntries")?;
    let mut out = Vec::new();
    let mut directory = Vec::new();
    let size = |n: usize| u32::try_from(n).map_err(|_| "ArchiveTooLarge");
    for entry in entries {
        let path = text(get(entry, "path"));
        let n = u16::try_from(path.len()).map_err(|_| "InvalidName")?;
        let data = bytes(get(entry, "raw_compressed"));
        let method = match text(get(entry, "method")).as_str() {
            "Stored" => 0u16,
            "Deflated" => 8,
            _ => return Err("Unsupported"),
        };
        let offset = size(out.len())?;
        out.extend(b"PK\x03\x04");
        directory.extend(b"PK\x01\x02\x14\x03");
        for buf in [&mut out, &mut directory] {
            for word in [20, 0x800, method, 0, 33] {
                buf.extend(word.to_le_bytes());
            }
            buf.extend((get(entry, "crc32") as u32).to_le_bytes());
            buf.extend(size(data.len())?.to_le_bytes());
            buf.extend(size(get(entry, "uncompressed_size") as usize)?.to_le_bytes());
            buf.extend(n.to_le_bytes());
            buf.extend([0; 2]);
        }
        directory.extend([0; 6]);
        directory.extend(((get(entry, "unix_mode") as u32) << 16).to_le_bytes());
        directory.extend(offset.to_le_bytes());
        directory.extend(path.as_bytes());
        out.extend(path.as_bytes());
        out.extend(data);
    }
    let offset = size(out.len())?;
    let length = size(directory.len())?;
    out.extend(directory);
    out.extend(b"PK\x05\x06");
    out.extend([0; 4]);
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend(length.to_le_bytes());
    out.extend(offset.to_le_bytes());
    out.extend([0; 2]);
    size(out.len())?;
    Ok(out)
}

fn decode(data: &[u8], limits: V) -> Result<V> {
    let slice = |i: usize, n: usize| {
        data.get(i..i.checked_add(n).ok_or("Truncated")?)
            .ok_or("Truncated")
    };
    let word = |i| slice(i, 2).map(|p| u16::from_le_bytes([p[0], p[1]]) as usize);
    let long = |i| slice(i, 4).map(|p| u32::from_le_bytes([p[0], p[1], p[2], p[3]]) as usize);
    if data.len() as V > get(limits, "max_archive_bytes") {
        return Err("ArchiveTooLarge");
    }
    let end = data.len().checked_sub(22).ok_or("Truncated")?;
    let end = (end.saturating_sub(65535)..=end)
        .rev()
        .find(|&i| data[i..].starts_with(b"PK\x05\x06") && word(i + 20) == Ok(end - i))
        .ok_or("Malformed")?;
    let count = word(end + 10)?;
    if count as V > get(limits, "max_entries") {
        return Err("TooManyEntries");
    }
    if long(end + 4)? != 0 || word(end + 8)? != count {
        return Err("Unsupported");
    }
    let mut pos = long(end + 16)?;
    if pos.checked_add(long(end + 12)?) != Some(end) {
        return Err("SizeMismatch");
    }
    let mut names = BTreeSet::new();
    let mut files = vec![];
    let mut total = 0u64;
    for _ in 0..count {
        if slice(pos, 4)? != b"PK\x01\x02" {
            return Err("Malformed");
        }
        let flags = word(pos + 8)?;
        let method = word(pos + 10)?;
        if flags & !0x80e != 0 || !matches!(method, 0 | 8) || word(pos + 34)? != 0 {
            return Err("Unsupported");
        }
        let packed = long(pos + 20)?;
        let size = long(pos + 24)?;
        total += size as u64;
        if size as V > get(limits, "max_entry_bytes") {
            return Err("EntryTooLarge");
        }
        if total > get(limits, "max_inflated_bytes") {
            return Err("AggregateTooLarge");
        }
        let n = word(pos + 28)?;
        let path = std::str::from_utf8(slice(pos + 46, n)?).map_err(|_| "InvalidName")?;
        if path.is_empty() || path.contains('\0') {
            return Err("InvalidName");
        }
        if !names.insert(path) {
            return Err("DuplicateEntry");
        }
        let local = long(pos + 42)?;
        if slice(local, 4)? != b"PK\x03\x04"
            || word(local + 6)? != flags
            || word(local + 8)? != method
            || word(local + 26)? != n
            || slice(local + 30, n)? != path.as_bytes()
        {
            return Err("Malformed");
        }
        if flags & 8 == 0 && slice(local + 14, 12)? != slice(pos + 16, 12)? {
            return Err("SizeMismatch");
        }
        let start = local + 30 + n + word(local + 28)?;
        if start.checked_add(packed).ok_or("Truncated")? > long(end + 16)? {
            return Err("Truncated");
        }
        let entry = set(obj(), "path", string(path));
        set(entry, "unix_mode", word(pos + 40)? as V);
        set(entry, "crc32", long(pos + 16)? as V);
        set(entry, "uncompressed_size", size as V);
        set(
            entry,
            "method",
            string(if method == 8 { "Deflated" } else { "Stored" }),
        );
        set(
            entry,
            "raw_compressed",
            new(Obj::B(slice(start, packed)?.to_vec())),
        );
        files.push(entry);
        pos += 46 + n + word(pos + 30)? + word(pos + 32)?;
    }
    if pos != end {
        return Err("SizeMismatch");
    }
    Ok(list(files))
}

fn unpack(entry: V, limits: V) -> Result<V> {
    let size = get(entry, "uncompressed_size");
    if size > get(limits, "max_inflate_bytes") {
        return Err("InflatedTooLarge");
    }
    let mut data = bytes(get(entry, "raw_compressed"));
    if text(get(entry, "method")) == "Deflated" {
        let mut out = vec![];
        flate2::read::DeflateDecoder::new(&data[..])
            .take(size.saturating_add(1))
            .read_to_end(&mut out)
            .map_err(|_| "Malformed")?;
        data = out;
    }
    if data.len() as V != size {
        return Err("SizeMismatch");
    }
    if crc32fast::hash(&data) as V != get(entry, "crc32") {
        return Err("CrcMismatch");
    }
    Ok(new(Obj::B(data)))
}
pub fn invoke(op: &str, a: V, b: V, c: V) -> V {
    let find = |path: V| {
        let key = text(path);
        entries(a)
            .into_iter()
            .find(|&e| text(get(e, "path")) == key)
    };
    let result = match op {
        "zip.Archive.new" => Ok(list(vec![])),
        "zip.Archive.from_bytes_with" => decode(&bytes(a), b),
        "zip.entries" => Ok(a),
        "zip.find" => Ok(find(b).unwrap_or(NONE)),
        "zip.put_entry" => {
            if find(get(b, "path")).is_some() {
                Err("DuplicateEntry")
            } else {
                push(a, b);
                Ok(0)
            }
        }
        "zip.to_bytes" => encode(a).map(|v| new(Obj::B(v))),
        "zip.bytes_at" => entries(a)
            .get(b as usize)
            .ok_or("NotFound")
            .and_then(|&e| unpack(e, c)),
        _ => unreachable!(),
    };
    result.unwrap_or_else(|kind| raise(string(format!("zip.Error.{kind}"))))
}

#[test]
fn stored_entry_limits_and_corruption() {
    let limits = obj();
    for field in [
        "max_entries",
        "max_archive_bytes",
        "max_entry_bytes",
        "max_inflated_bytes",
        "max_inflate_bytes",
    ] {
        set(limits, field, 1024);
    }
    let entry = obj();
    set(entry, "path", string("bin/run"));
    set(entry, "method", string("Stored"));
    set(entry, "unix_mode", 0o100755);
    set(entry, "uncompressed_size", 3);
    set(entry, "crc32", crc32fast::hash(b"abc") as V);
    set(entry, "raw_compressed", new(Obj::B(b"abc".to_vec())));
    let archive = encode(list(vec![entry])).unwrap();
    let read = |data: &[u8]| decode(data, limits).map(|id| entries(id)[0]);
    let e = read(&archive).unwrap();
    assert_eq!(get(e, "unix_mode"), 0o100755);
    assert_eq!(bytes(unpack(e, limits).unwrap()), b"abc");
    for i in 0..archive.len() {
        assert!(decode(&archive[..i], limits).is_err());
    }
    assert_eq!(
        decode(&encode(list(vec![entry, entry])).unwrap(), limits),
        Err("DuplicateEntry")
    );
    let mut broken = archive.clone();
    broken[37] ^= 1;
    assert_eq!(unpack(read(&broken).unwrap(), limits), Err("CrcMismatch"));
    broken[30] ^= 1;
    assert_eq!(read(&broken), Err("Malformed"));
    set(limits, "max_entry_bytes", 2);
    assert_eq!(read(&archive), Err("EntryTooLarge"));
    set(limits, "max_inflate_bytes", 2);
    assert_eq!(unpack(e, limits), Err("InflatedTooLarge"));
}
