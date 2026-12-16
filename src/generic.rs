// Specialize reachable function and record templates. Each concrete signature
// goes through the same lowering and type checks as a non-generic declaration.
use super::*;
use project::Tok;

struct Template {
    params: Vec<String>,
    body: Vec<Tok>,
    formals: Vec<String>,
}
#[derive(Default)]
pub struct Generics {
    templates: HashMap<String, Template>,
    cache: HashMap<(String, Vec<String>), String>,
    pub instances: HashMap<String, (String, Vec<Tok>)>,
}
fn text(ts: &[Tok]) -> String {
    ts.iter().map(|t| t.0.as_str()).collect()
}

fn type_args(ts: &[Tok]) -> R<(Vec<String>, usize)> {
    let mut args = vec![];
    let mut depth = 0;
    let mut start = 1;
    for (i, (s, _)) in ts.iter().enumerate().skip(1) {
        match s.as_str() {
            ">" | "," if depth == 0 => {
                if start == i {
                    return Err("missing generic argument".into());
                }
                args.push(text(&ts[start..i]));
                if s == ">" {
                    return Ok((args, i + 1));
                }
                start = i + 1;
            }
            "<" => depth += 1,
            ">" => depth -= 1,
            "|" | "||" => {
                // A bar immediately before an arrow closes the parameter list.
                depth += s.len();
                if ts.get(i + 1).is_some_and(|t| t.0 == "->") {
                    depth = depth.checked_sub(2).ok_or("invalid callback type")?;
                }
                if depth > 32 {
                    return Err("generic nesting limit".into());
                }
            }
            "->" if matches!(ts[i - 1].0.as_str(), "|" | "||") => (),
            "." | "," => (),
            _ if s.is_empty()
                || !s
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'.') =>
            {
                return Err(format!("invalid type argument {s}"))
            }
            _ => (),
        }
    }
    Err("unterminated type arguments".into())
}
impl Generics {
    pub fn register(&mut self, ts: &[Tok]) -> R<()> {
        let name = &ts[1].0;
        let (params, len) = type_args(&ts[2..])?;
        let mut seen = BTreeSet::new();
        for param in &params {
            if !param.starts_with(|c: char| c.is_ascii_alphabetic())
                || param.contains(['.', '<'])
                || !seen.insert(param)
            {
                return Err(format!("invalid or duplicate type parameter {param}"));
            }
        }
        let mut body = ts[..2].to_vec();
        body.extend_from_slice(&ts[2 + len..]);
        let mut formals = vec![];
        if ts[0].0 == "fn" {
            let mut parser = P {
                t: body.clone(),
                i: 2,
                ..P::default()
            };
            parser.need("(")?;
            while !parser.eat(")") {
                parser.eat("mut");
                parser.eat("move");
                parser.take()?;
                parser.need(":")?;
                let start = parser.i;
                parser.parsed_type()?;
                formals.push(text(&parser.t[start..parser.i]));
                parser.eat(",");
            }
        }
        self.templates.insert(
            name.clone(),
            Template {
                params,
                body,
                formals,
            },
        );
        Ok(())
    }
}
impl Generics {
    fn infer(
        &self,
        formal: &str,
        actual: &str,
        vars: &[String],
        bound: &mut HashMap<String, String>,
    ) -> R<()> {
        if vars.iter().any(|t| t == formal) {
            if let Some(other) = bound.insert(formal.to_owned(), actual.to_owned()) {
                if other != actual {
                    return Err(format!(
                        "conflicting types for {formal}: {other} and {actual}"
                    ));
                }
            }
        } else if formal.starts_with('|') && actual.starts_with('|') {
            let (params, ret) = scan(formal)?.callback_parts()?;
            let (args, out) = scan(actual)?.callback_parts()?;
            for (p, t) in params.iter().zip(&args) {
                self.infer(p, t, vars, bound)?;
            }
            self.infer(&ret, &out, vars, bound)?;
        } else if let Some((base, _)) = formal.split_once('<') {
            let outer = scan(formal)?.t;
            let (params, _) = type_args(
                &outer[outer
                    .iter()
                    .position(|t| t.0 == "<")
                    .ok_or("missing type parameter")?..],
            )?;
            let args = if let Some((_, args)) = self
                .cache
                .iter()
                .find_map(|(k, v)| (v == actual && k.0 == base).then_some(k))
            {
                args.clone()
            } else if actual.split_once('<').is_some_and(|(b, _)| b == base) {
                let inner = scan(actual)?.t;
                type_args(
                    &inner[inner
                        .iter()
                        .position(|t| t.0 == "<")
                        .ok_or("missing actual type")?..],
                )?
                .0
            } else {
                return Ok(());
            };
            for (p, t) in params.iter().zip(args) {
                self.infer(p, &t, vars, bound)?;
            }
        }
        Ok(())
    }
}
impl P {
    pub fn infer_instance(&mut self, name: String, actuals: &[Option<Value>]) -> R<String> {
        let Some(template) = self.generics.templates.get(&name) else {
            return Ok(name);
        };
        if template.formals.len() != actuals.len() {
            return Err(format!(
                "{name}: expected {} arguments",
                template.formals.len()
            ));
        }
        let mut bound = HashMap::new();
        for (formal, actual) in template.formals.iter().zip(actuals) {
            if let Some(value) = actual {
                if !matches!(value, Value::Integer(..) | Value::Typed(Scalar::Number)) {
                    self.generics
                        .infer(formal, &value.label(), &template.params, &mut bound)?;
                }
            }
        }
        let mut args = vec![];
        for param in &template.params {
            let mut inferred = bound.remove(param);
            if inferred.is_none()
                && template.formals.iter().zip(actuals).any(|(f, a)| {
                    f == param
                        && matches!(a, Some(Value::Integer(..) | Value::Typed(Scalar::Number)))
                })
            {
                inferred = Some("i64".into());
            }
            args.push(inferred.ok_or_else(|| format!("{name}: cannot infer {param}"))?);
        }
        self.specialize(&name, args, 0)
    }
    fn validate_argument(&self, arg: &str, depth: usize) -> R<()> {
        if depth > 32 {
            return Err("generic nesting limit".into());
        }
        if arg.starts_with('|') {
            let mut parser = scan(arg)?;
            let (inputs, output) = parser.callback_parts()?;
            if !parser.at(0).is_empty() {
                return Err("invalid callback type".into());
            }
            for ty in inputs.iter().chain([&output]) {
                self.validate_argument(ty, depth + 1)?;
            }
            return Ok(());
        }
        if let Some((base, _)) = arg.split_once('<') {
            let ts = scan(&arg[base.len()..])?.t;
            let (params, consumed) = type_args(&ts)?;
            if consumed + 1 != ts.len() || !matches!(base, "Vec" | "Option" | "Result") {
                return Err(format!("invalid type argument {arg}"));
            }
            let expected = if base == "Result" { 2 } else { 1 };
            if params.len() != expected {
                return Err(format!("{base}: expected {expected} type arguments"));
            }
            for ty in params {
                self.validate_argument(&ty, depth + 1)?;
            }
            return Ok(());
        }
        if Scalar::parse(arg).is_none()
            && !matches!(arg, "Ordering")
            && !self.records.contains_key(arg)
            && !self.enums.contains(arg)
            && !self.generics.instances.contains_key(arg)
            && !self.aliases.contains_key(arg)
            && !arg.starts_with("std.")
        {
            return Err(format!("unknown type argument {arg}"));
        }
        Ok(())
    }
    fn specialize(&mut self, name: &str, args: Vec<String>, depth: usize) -> R<String> {
        let key = (name.to_owned(), args);
        if let Some(symbol) = self.generics.cache.get(&key) {
            return Ok(symbol.clone());
        }
        let template = &self.generics.templates[name];
        if key.1.len() != template.params.len() {
            return Err(format!(
                "{name}: expected {} type arguments",
                template.params.len()
            ));
        }
        if depth > 32 || self.generics.cache.len() >= 1024 {
            return Err("generic specialization limit".into());
        }
        let symbol = format!("{name}.G{}", self.generics.cache.len());
        let mut binding = HashMap::new();
        for (param, arg) in template.params.iter().zip(&key.1) {
            if arg.len() > 4096 {
                return Err("generic type too large".into());
            }
            let mut tokens = scan(arg)?.t;
            tokens.pop();
            self.validate_argument(arg, 0)?;
            if self.generics.instances.contains_key(arg) {
                tokens = vec![(arg.clone(), 0)]
            }
            binding.insert(param, tokens);
        }
        let mut ts = template.body[..2].to_vec();
        ts[1].0 = symbol.clone();
        for (s, line) in &template.body[2..] {
            if let Some(replacement) = binding.get(s) {
                ts.extend(replacement.iter().map(|(s, _)| (s.clone(), *line)));
            } else {
                ts.push((s.clone(), *line))
            }
        }
        if let Some(indices) = self.view_params.get(name).cloned() {
            self.view_params.insert(symbol.clone(), indices);
        }
        self.generics.cache.insert(key, symbol.clone());
        // Delay the body of a function until it is reached, including recursive calls.
        let record = ts[0].0 == "struct";
        let end = if record {
            ts.len()
        } else {
            ts.iter().position(|t| t.0 == "{").unwrap_or(ts.len())
        };
        let tail = ts.split_off(end);
        ts = self.expand_generics(ts, depth + 1)?;
        ts.extend(tail);
        if record {
            self.records.insert(symbol.clone(), ts.clone());
        } else {
            if let Some(c) = self.contracts.get(name).cloned() {
                self.contracts.insert(symbol.clone(), c);
            }
            if let Some(i) = ts.windows(2).position(|w| w[0].0 == ")" && w[1].0 == "->") {
                let mut q = P {
                    t: ts.clone(),
                    i: i + 2,
                    ..Default::default()
                };
                self.returns.insert(symbol.clone(), q.parsed_type()?);
            }
        }
        self.generics
            .instances
            .insert(symbol.clone(), (name.into(), ts));
        Ok(symbol)
    }
    pub fn expand_generics(&mut self, ts: Vec<Tok>, depth: usize) -> R<Vec<Tok>> {
        if self.generics.templates.is_empty() {
            return Ok(ts);
        }
        let mut result = Vec::with_capacity(ts.len());
        let mut i = 0;
        while i < ts.len() {
            let mut j = i + 1;
            let mut name = ts[i].0.clone();
            while j + 1 < ts.len() && ts[j].0 == "." {
                name.push('.');
                name.push_str(&ts[j + 1].0);
                j += 2;
            }
            if ts.get(j).is_some_and(|t| t.0 == "<") {
                let key = self
                    .aliases
                    .get(&format!("{}.{name}", self.scope))
                    .or_else(|| self.aliases.get(&name))
                    .cloned()
                    .unwrap_or(name);
                if self.generics.templates.contains_key(&key) {
                    let (args, n) = type_args(&ts[j..])?;
                    let mut concrete = vec![];
                    for arg in args {
                        if arg.contains('<') {
                            let mut inner = scan(&arg)?.t;
                            inner.pop();
                            if depth >= 32 {
                                return Err("generic nesting limit".into());
                            }
                            concrete.push(text(&self.expand_generics(inner, depth + 1)?))
                        } else {
                            concrete.push(arg)
                        }
                    }
                    result.push((self.specialize(&key, concrete, depth)?, ts[i].1));
                    i = j + n;
                    continue;
                }
            }
            result.push(ts[i].clone());
            i += 1;
        }
        Ok(result)
    }
}
