// Link selected external service declarations to the Unix adapter. This
// resolves the quoted foreign symbol; the service and method names are local.
use super::*;
impl P {
    pub fn service(&mut self, tokens: &[(String, usize)]) {
        let Some((service, _)) = tokens.first() else {
            return;
        };
        let mut i = 2;
        while i + 3 < tokens.len() && tokens[i].0 == "fn" {
            let key = format!("{service}.{}", tokens[i + 1].0);
            let Some(end) = tokens[i..].iter().position(|t| t.0 == ";").map(|n| n + i) else {
                return;
            };
            if end >= i + 4 && tokens[end - 2].0 == "=" {
                let foreign = tokens[end - 1].0.trim_matches('"');
                let arity = match foreign {
                    "chmod" | "symlink" => 2,
                    "utimensat" => 4,
                    _ => 0,
                };
                if arity != 0 && tokens[i..end].iter().filter(|t| t.0 == ":").count() == arity {
                    self.prefixes.insert(service.clone());
                    self.services
                        .insert(key, (format!("unix.{foreign}"), arity));
                }
            }
            i = end + 1;
        }
    }
    pub fn service_call(&mut self, key: &str) -> R<String> {
        let (op, n) = self.services[key].clone();
        self.need("(")?;
        let args = self.args()?;
        if args.len() != n {
            return Err(format!("{key}: expected {n} arguments"));
        }
        let packed = self.rt("list", &[]);
        for v in args {
            self.rt("push", &[&packed, &v]);
        }
        Ok(self.rt(&op, &[&packed]))
    }
    pub fn json_pattern(&mut self, value: &str) -> R<String> {
        self.need(".")?;
        let kind = self.take()?;
        self.need("{")?;
        let mut ok = self.rt(
            match kind.as_str() {
                "Object" => "is_object",
                "List" => "is_list",
                "Bool" => "is_bool",
                _ => return Err("JSON pattern".into()),
            },
            &[value],
        );
        while !self.eat("}") {
            let field = self.take()?;
            match (kind.as_str(), field.as_str()) {
                (_, "..") => (),
                ("Bool", "value") if self.eat(":") => {
                    let expected = if self.eat("true") {
                        "1"
                    } else {
                        self.need("false")?;
                        "0"
                    };
                    let eq = self.cmp("eq", value, expected);
                    ok = self.val(&format!("and i64 {eq}, {ok}"));
                }
                ("List", "items") | ("Bool", "value") => self.save(&field, value),
                ("Object", "keys" | "values") => {
                    let vec = self.rt(
                        if field == "keys" {
                            "object_keys"
                        } else {
                            "object_values"
                        },
                        &[value],
                    );
                    self.save(&field, &vec)
                }
                _ => return Err(format!("unknown pattern field {field}")),
            }
            self.eat(",");
        }
        Ok(ok)
    }
}
