use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use chacha20::cipher::{KeyIvInit, StreamCipher, StreamCipherSeek};
use chacha20poly1305::{
    aead::{Aead, Payload},
    ChaCha20Poly1305, KeyInit,
};
use hmac::Mac;
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

pub(super) fn append(id: V, data: &[u8]) -> io::Result<()> {
    access(id, |o| match o {
        Obj::B(v) => {
            v.extend(data);
            Ok(())
        }
        Obj::S(s) => {
            s.push_str(std::str::from_utf8(data).map_err(|_| invalid())?);
            Ok(())
        }
        _ => Err(invalid()),
    })
}

pub fn tls(op: &str, packed: V) -> io::Result<V> {
    let args = access(
        packed,
        |o| if let Obj::L(v) = o { v.clone() } else { vec![] },
    );
    let (dst, data) = match args.as_slice() {
        [key, nonce, aad, input, dst]
            if matches!(
                op,
                "tls.chacha20_poly1305_seal" | "tls.chacha20_poly1305_open"
            ) =>
        {
            let cipher = ChaCha20Poly1305::new_from_slice(&bytes(*key)).map_err(|_| invalid())?;
            let nonce: [u8; 12] = bytes(*nonce).try_into().map_err(|_| invalid())?;
            let input = bytes(*input);
            let aad = bytes(*aad);
            let msg = Payload {
                msg: &input,
                aad: &aad,
            };
            let result = if op.ends_with("_seal") {
                cipher.encrypt(&nonce.into(), msg)
            } else {
                cipher.decrypt(&nonce.into(), msg)
            };
            match result {
                Ok(data) => append(*dst, &data)?,
                Err(_) => return Ok(raise(set(obj(), "@tag", string("tls.BadTag")))),
            }
            return Ok(0);
        }
        [key, counter, nonce, dst] if op == "tls.chacha20_block" => {
            let mut cipher = chacha20::ChaCha20::new_from_slices(&bytes(*key), &bytes(*nonce))
                .map_err(|_| invalid())?;
            cipher
                .try_seek(bits(*counter).checked_mul(64).ok_or_else(invalid)?)
                .map_err(|_| invalid())?;
            let mut block = vec![0; 64];
            cipher
                .try_apply_keystream(&mut block)
                .map_err(|_| invalid())?;
            (*dst, block)
        }
        [key, msg, dst] if op == "tls.poly1305_mac" => {
            let mac = poly1305::Poly1305::new_from_slice(&bytes(*key)).map_err(|_| invalid())?;
            (*dst, mac.compute_unpadded(&bytes(*msg)).to_vec())
        }
        [alg, key, msg, dst] if op == "tls.hmac_into" && text(*alg) == "Sha256" => {
            let mut mac =
                <hmac::Hmac<Sha256> as Mac>::new_from_slice(&bytes(*key)).map_err(|_| invalid())?;
            mac.update(&bytes(*msg));
            (*dst, mac.finalize().into_bytes().to_vec())
        }
        _ => return Err(invalid()),
    };
    if len(dst) != data.len() as V {
        return Err(invalid());
    }
    access(dst, |o| *o = Obj::B(data));
    Ok(0)
}

pub fn convert(op: &str, a: V, b: V, c: V) -> io::Result<V> {
    match op {
        "std.enc.base64_decode" if text(b) == "Standard" => {
            let data = STANDARD.decode(bytes(a)).map_err(|_| invalid())?;
            append(c, &data)?;
            return Ok(data.len() as V);
        }
        "std.time.parse_rfc3339" => {
            let value = OffsetDateTime::parse(&text(a), &Rfc3339).map_err(|_| invalid())?;
            let ns = i64::try_from(value.unix_timestamp_nanos()).map_err(|_| invalid())?;
            return Ok(set(obj(), "ns", int(ns as i128)));
        }
        "std.time.format_rfc3339" => {
            let value = OffsetDateTime::from_unix_timestamp_nanos(
                integer(get(a, "ns")).ok_or_else(invalid)?,
            )
            .map_err(|_| invalid())?;
            return Ok(string(value.format(&Rfc3339).map_err(|_| invalid())?));
        }
        "std.url.encode_component" => {
            let mut out = String::new();
            for byte in bytes(b) {
                if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
                    out.push(byte as char);
                } else {
                    out += &format!("%{byte:02X}");
                }
            }
            append(a, out.as_bytes())?;
        }
        "std.url.decode_segment" => {
            let data = bytes(a);
            let mut out = Vec::new();
            let mut iter = data.iter().copied();
            while let Some(byte) = iter.next() {
                if byte == b'%' {
                    let at = data.len() - iter.len() - 1;
                    let mut hex = || iter.next().and_then(|b| (b as char).to_digit(16));
                    let Some((hi, lo)) = hex().zip(hex()) else {
                        return Ok(malformed_at(at));
                    };
                    out.push((16 * hi + lo) as u8);
                } else {
                    out.push(byte);
                }
            }
            if let Err(err) = std::str::from_utf8(&out) {
                let mut raw = 0;
                for _ in 0..err.valid_up_to() {
                    raw += if data[raw] == b'%' { 3 } else { 1 };
                }
                return Ok(malformed_at(raw));
            }
            append(b, &out)?;
        }
        _ => return Err(invalid()),
    }
    Ok(0)
}

#[test]
fn strict_decoding_is_atomic() {
    let out = string("");
    convert("std.url.decode_segment", string("a+%2F%C3%A9"), out, 0).unwrap();
    assert_eq!(text(out), "a+/é");
    for bad in ["%", "%2", "%xy", "%FF"] {
        assert_eq!(
            convert(
                "std.url.decode_segment",
                string(format!("a%20{bad}")),
                out,
                0
            )
            .unwrap(),
            NONE
        );
        let err = call("catch", 0, 0, 0).unwrap();
        assert_eq!(get(err, "at"), 4);
        assert_eq!(text(get(err, "@tag")), "std.Malformed");
        assert_eq!(text(out), "a+/é");
    }
}
