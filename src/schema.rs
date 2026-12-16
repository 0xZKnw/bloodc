// Derive a finite wire schema from Blood record field declarations.
use super::*;
use serde_json::{json, Value};
impl P {
    pub fn schema(&self, ty: &str, depth: usize) -> R<Value> {
        if depth > 32 {
            return Err("recursive JSON schema".into());
        }
        let name = ty.strip_prefix("std.").unwrap_or(ty);
        if matches!(name, "str" | "bool" | "u64" | "u32" | "u8") {
            return Ok(json!(name));
        }
        if let Some(inner) = name.strip_prefix("Vec<").and_then(|s| s.strip_suffix('>')) {
            return Ok(json!([self.schema(inner, depth + 1)?]));
        }
        let key = self.aliases.get(ty).map(String::as_str).unwrap_or(ty);
        let mut fields = serde_json::Map::new();
        let mut q = P {
            t: self
                .records
                .get(key)
                .ok_or_else(|| format!("no JSON record {key}"))?
                .clone(),
            i: 2,
            ..Default::default()
        };
        q.need("{")?;
        while !q.eat("}") {
            let k = q.take()?;
            q.need(":")?;
            let start = q.i;
            q.ty()?;
            let typ = q.t[start..q.i]
                .iter()
                .map(|x| x.0.as_str())
                .collect::<String>();
            let mut field = json!({"type":self.schema(&typ,depth+1)?});
            if q.eat("=") {
                let literal = q.take()?;
                field["default"] = serde_json::from_str(&literal)
                    .map_err(|_| format!("unsupported default {literal}"))?
            }
            fields.insert(k, field);
            q.eat(",");
        }
        Ok(Value::Object(fields))
    }
}
