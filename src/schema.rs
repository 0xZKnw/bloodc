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
        if let Some(variants) = self
            .variants
            .get(key)
            .filter(|_| !self.records.contains_key(key))
        {
            if variants
                .iter()
                .any(|v| self.payloads.contains(&format!("{key}.{v}")))
            {
                return Err(format!("unsupported JSON enum {key} with payload"));
            }
            return Ok(json!({"@enum":variants}));
        }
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
                    if field["type"].get("@enum").is_some() {
                        literal = json!(q.take()?).to_string();
                    } else {
                        q.need("None")?;
                        literal = "null".into();
                    }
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

impl P {
    pub fn cli_schema(&self, ty: &str) -> R<Value> {
        let local = format!("{}.{ty}", self.scope);
        let key = self
            .aliases
            .get(&local)
            .or_else(|| self.aliases.get(ty))
            .map_or(ty, String::as_str);
        let mut q = P {
            t: self
                .records
                .get(key)
                .ok_or_else(|| format!("no CLI record {ty}"))?
                .clone(),
            i: 2,
            ..Default::default()
        };
        let mut fields = serde_json::Map::new();
        let mut flags = BTreeSet::new();
        q.need("{")?;
        while !q.eat("}") {
            let mut field = json!({});
            if q.eat("@") {
                for token in ["cli", ".", "Command", "("] {
                    q.need(token)?;
                }
                while !q.eat(")") {
                    let attr = q.take()?;
                    q.need(":")?;
                    let val = q.take()?;
                    match attr.as_str() {
                        "positional" | "last_wins" if matches!(val.as_str(), "true" | "false") => {
                            field[&attr] = json!(val == "true")
                        }
                        "short"
                            if val.starts_with('"')
                                && val.ends_with('"')
                                && val.len() == 3
                                && val.as_bytes()[1].is_ascii_alphabetic() =>
                        {
                            field["short"] = json!(format!("-{}", &val[1..2]))
                        }
                        _ => return Err(format!("invalid cli.Command attribute {attr}")),
                    }
                    q.eat(",");
                }
            }
            let name = q.take()?;
            q.need(":")?;
            let start = q.i;
            q.ty()?;
            let kind: String = q.t[start..q.i].iter().map(|t| t.0.as_str()).collect();
            if !matches!(kind.as_str(), "bool" | "Option<str>" | "Vec<str>")
                || field["positional"] == true && kind != "Vec<str>"
            {
                return Err(format!("unsupported CLI field {name}: {kind}"));
            }
            let flag = if field["positional"] == true {
                String::new()
            } else {
                format!("--{}", name.replace('_', "-"))
            };
            if !flags.insert(flag.clone())
                || field["short"]
                    .as_str()
                    .is_some_and(|s| !flags.insert(s.to_owned()))
            {
                return Err(format!("duplicate CLI flag for {name}"));
            }
            field["flag"] = json!(flag);
            field["type"] = json!(kind);
            fields.insert(name, field);
            q.eat(",");
        }
        Ok(Value::Object(fields))
    }
}
