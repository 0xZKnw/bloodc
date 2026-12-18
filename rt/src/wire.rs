use super::*;
use serde_json::Value;
fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}
fn decode(x: &Value, ty: &Value) -> io::Result<V> {
    if let Some(tags) = ty.get("@enum").and_then(Value::as_array) {
        return x
            .as_str()
            .filter(|_| tags.contains(x))
            .map(string)
            .ok_or_else(|| invalid("invalid enum value"));
    }
    if let Some(inner) = ty.get("@option") {
        return if x.is_null() {
            Ok(NONE)
        } else {
            decode(x, inner)
        };
    }
    if ty == "json" {
        return Ok(dynamic(x));
    }
    if let Some(t) = ty.as_str() {
        return match t {
            "str" => x.as_str().map(string),
            "bool" => x.as_bool().map(|b| b as V),
            "u8" | "u32" | "u64" => x
                .as_u64()
                .filter(|v| {
                    *v <= match t {
                        "u8" => 255,
                        "u32" => u32::MAX as V,
                        _ => u64::MAX,
                    }
                })
                .map(|v| int(v as i128)),
            _ => None,
        }
        .ok_or_else(|| invalid(format!("expected {t}")));
    }
    if ty.is_array() {
        return Ok(list(
            x.as_array()
                .ok_or_else(|| invalid("expected array"))?
                .iter()
                .map(|item| decode(item, &ty[0]))
                .collect::<io::Result<_>>()?,
        ));
    }
    let fields = x.as_object().ok_or_else(|| invalid("expected object"))?;
    let out = obj();
    for (k, f) in ty.as_object().ok_or_else(|| invalid("schema"))? {
        let v = fields
            .get(k)
            .or_else(|| f.get("default"))
            .ok_or_else(|| invalid(format!("missing field {k}")))?;
        set(out, k, decode(v, &f["type"])?);
    }
    Ok(out)
}
fn encode(x: V, ty: &Value) -> io::Result<Value> {
    if let Some(tags) = ty.get("@enum").and_then(Value::as_array) {
        let value = Value::String(text(x).rsplit('.').next().unwrap_or_default().into());
        return if tags.contains(&value) {
            Ok(value)
        } else {
            Err(invalid("invalid enum value"))
        };
    }
    if let Some(inner) = ty.get("@option") {
        return if x == NONE {
            Ok(Value::Null)
        } else {
            encode(x, inner)
        };
    }
    if ty == "json" {
        return to_json(x, 0);
    }
    if x == NONE {
        return Err(invalid("missing value"));
    }
    if let Some(t) = ty.as_str() {
        return Ok(match t {
            "str" => Value::String(text(x)),
            "bool" => Value::Bool(x != 0),
            "u64" | "u32" | "u8" => Value::from(bits(x)),
            _ => return Err(invalid("unknown type")),
        });
    }
    if ty.is_array() {
        let items = access(x, |o| {
            if let Obj::L(v) = o {
                Some(v.clone())
            } else {
                None
            }
        })
        .ok_or_else(|| invalid("expected vector"))?;
        return Ok(Value::Array(
            items
                .into_iter()
                .map(|v| encode(v, &ty[0]))
                .collect::<io::Result<_>>()?,
        ));
    }
    let mut map = serde_json::Map::new();
    for (k, f) in ty.as_object().ok_or_else(|| invalid("schema"))? {
        let item = get(x, k);
        let value = if item == NONE && f.get("default").is_some() {
            f["default"].clone()
        } else {
            encode(item, &f["type"])?
        };
        if f["omit_empty"] == true
            && (value == "" || value.as_array().is_some_and(|a| a.is_empty()))
        {
            continue;
        }
        map.insert(k.clone(), value);
    }
    Ok(Value::Object(map))
}
pub fn convert(x: V, schema: V, read: bool) -> io::Result<V> {
    let ty = serde_json::from_str(&text(schema))?;
    if read {
        decode(&serde_json::from_str(&text(x))?, &ty)
    } else {
        Ok(string(encode(x, &ty)?.to_string()))
    }
}
pub fn dynamic(x: &Value) -> V {
    match x {
        Value::Object(fields) => {
            let v = obj();
            for (k, x) in fields {
                set(v, k, dynamic(x));
            }
            v
        }
        Value::String(s) => string(s),
        Value::Array(items) => list(items.iter().map(dynamic).collect()),
        Value::Null => NONE,
        Value::Bool(b) => *b as V,
        Value::Number(n) => new(Obj::F(n.as_f64().unwrap_or_default())),
    }
}

#[test]
fn unsigned_json_limits() {
    for (name, max) in [("u8", 255), ("u32", u32::MAX as u64), ("u64", u64::MAX)] {
        let ty = Value::from(name);
        let value = Value::from(max);
        assert_eq!(encode(decode(&value, &ty).unwrap(), &ty).unwrap(), value);
        assert!(decode(&Value::from(-1), &ty).is_err());
        if let Some(next) = max.checked_add(1) {
            assert!(decode(&Value::from(next), &ty).is_err());
        }
    }
}

pub(super) fn to_json(id: V, depth: usize) -> io::Result<Value> {
    if depth > 128 {
        return Err(invalid("JSON nesting limit"));
    }
    if id == NONE {
        return Ok(Value::Null);
    }
    if id < 2 {
        return Ok(Value::Bool(id == 1));
    }
    if id < H {
        return Ok(Value::from(id));
    }
    Ok(match access(id, |o| o.clone()) {
        Obj::NestedNone(_) => Value::Null,
        Obj::F(n) => Value::from(n),
        Obj::Int(n) => serde_json::to_value(n)?,
        Obj::S(s) => Value::String(s),
        Obj::L(v) => Value::Array(
            v.into_iter()
                .map(|x| to_json(x, depth + 1))
                .collect::<io::Result<_>>()?,
        ),
        Obj::M(m) => Value::Object(
            m.into_iter()
                .map(|(k, v)| Ok((k, to_json(v, depth + 1)?)))
                .collect::<io::Result<_>>()?,
        ),
        _ => return Err(invalid("not JSON")),
    })
}
