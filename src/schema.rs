// Derive a finite wire schema from Blood record field declarations.
use super::*;
use serde_json::{json, Value};
impl P {
    pub fn schema(&self, ty: &str, depth: usize) -> R<Value> {
        self.record_schema(ty, &self.scope, depth)
    }
    fn record_schema(&self, ty: &str, scope: &str, depth: usize) -> R<Value> {
        if depth > 32 {
            return Err("recursive JSON schema".into());
        }
        let name = ty.strip_prefix("std.").unwrap_or(ty);
        if name == "json.Value" {
            return Ok(json!("json"));
        }
        if let Some(inner) = name
            .strip_prefix("Option<")
            .and_then(|s| s.strip_suffix('>'))
        {
            return Ok(json!({"@option":self.record_schema(inner,scope,depth+1)?}));
        }
        if matches!(name, "str" | "bool" | "u64" | "u32" | "u8") {
            return Ok(json!(name));
        }
        if let Some(inner) = name.strip_prefix("Vec<").and_then(|s| s.strip_suffix('>')) {
            return Ok(json!([self.record_schema(inner, scope, depth + 1)?]));
        }
        let fq = format!("{scope}.{ty}");
        let key = self
            .aliases
            .get(&fq)
            .or_else(|| self.aliases.get(ty))
            .map(String::as_str)
            .unwrap_or(ty);
        let scope = ty.rsplit_once('.').map_or(scope, |(ns, _)| ns);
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
            let omit = if q.eat("@") {
                q.need("std")?;
                q.need(".")?;
                q.need("Json")?;
                q.need("(")?;
                q.need("omit_empty")?;
                q.need(":")?;
                let yes = q.eat("true");
                if !yes {
                    q.need("false")?;
                }
                q.need(")")?;
                yes
            } else {
                false
            };
            let k = q.take()?;
            q.need(":")?;
            let start = q.i;
            q.ty()?;
            let typ = q.t[start..q.i]
                .iter()
                .map(|x| x.0.as_str())
                .collect::<String>();
            let mut field = json!({"type":self.record_schema(&typ,scope,depth+1)?});
            if omit {
                field["omit_empty"] = json!(true);
            }
            if q.eat("=") {
                let mut literal = q.take()?;
                if literal == "." {
                    q.need("None")?;
                    literal = "null".into();
                }
                if literal == "[" {
                    q.need("]")?;
                    literal.push(']');
                }
                field["default"] = serde_json::from_str(&literal)
                    .map_err(|_| format!("unsupported default {literal}"))?
            }
            fields.insert(k, field);
            q.eat(",");
        }
        Ok(Value::Object(fields))
    }
}
