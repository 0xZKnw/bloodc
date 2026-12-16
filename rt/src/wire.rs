use super::*;
use serde_json::Value;
fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}
fn decode(x: &Value, ty: &Value) -> io::Result<V> {
    if let Some(t) = ty.as_str() {
        return match t {
            "str" => x.as_str().map(string),
            "bool" => x.as_bool().map(|b| b as V),
            "u8" | "u32" | "u64" => x.as_u64().filter(|v| {
                *v <= match t {
                    "u8" => 255,
                    "u32" => u32::MAX as V,
                    _ => H - 1,
                }
            }),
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
    if x == NONE {
        return Err(invalid("missing value"));
    }
    if let Some(t) = ty.as_str() {
        return Ok(match t {
            "str" => Value::String(text(x)),
            "bool" => Value::Bool(x != 0),
            _ => Value::from(x),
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
        map.insert(k.clone(), encode(get(x, k), &f["type"])?);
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
