// Closures capture a local environment by value. A list holds a dispatch tag followed by
// captured values. Only compiler-generated targets can be called.
use super::*;
impl P {
    // A callback can itself take or return callbacks. Read complete types
    // before consuming each delimiter, including adjacent opening bars.
    pub fn callback_parts(&mut self) -> R<(Vec<String>, String)> {
        let double = self.eat("||");
        if !double {
            self.need("|")?;
        }
        self.callback_body(double)
    }
    fn callback_body(&mut self, second_bar: bool) -> R<(Vec<String>, String)> {
        let mut args = vec![];
        // In ||->T the second bar closes the list. In ||T|->U|->V it
        // opens the first argument's type. A third bar may close that type.
        let empty = if second_bar {
            self.at(0) == "->"
        } else {
            self.at(1) == "->" && self.eat("|")
        };
        if !empty {
            args.push(if second_bar {
                let (params, ret) = self.callback_body(false)?;
                format!("|{}|->{ret}", params.join(","))
            } else {
                self.parsed_type()?
            });
            while self.eat(",") {
                args.push(self.parsed_type()?);
            }
            self.need("|")?;
        }
        self.need("->")?;
        Ok((args, self.parsed_type()?))
    }
    pub fn callback_type(&mut self) -> R<String> {
        let (args, output) = self.callback_parts()?;
        Ok(format!("|{}|->{output}", args.join(",")))
    }
    pub fn parsed_type(&mut self) -> R<String> {
        if matches!(self.at(0), "|" | "||") {
            return self.callback_type();
        }
        self.eat("view");
        let ty = self.type_name(0);
        self.ty()?;
        Ok(ty)
    }
    pub fn closure(&mut self, nullary: bool) -> R<String> {
        let mut params = vec![];
        let mut types = vec![];
        if !nullary {
            loop {
                self.eat("mut");
                let name = self.take()?;
                if params.contains(&name) {
                    return Err(format!("duplicate closure parameter {name}"));
                }
                params.push(name);
                self.need(":")?;
                types.push(self.parsed_type()?);
                if self.eat("|") {
                    break;
                }
                self.need(",")?;
            }
        }
        let output = if self.eat("->") {
            self.parsed_type()?
        } else {
            "_".into()
        };
        let signature = format!("|{}|->{output}", types.join(","));
        let env = self.captured_block(params, types, Some(output))?;
        self.types.insert(env.clone(), signature);
        Ok(env)
    }
    pub fn call_closure(&mut self, key: &str) -> R<String> {
        let (params, output) = scan(&self.types[key])?.callback_parts()?;
        let env = self.load(key);
        self.use_place(&env, false)?;
        let tag = self.rt("index", &[&env, "0"]);
        let mut args = vec![];
        while !self.eat(")") {
            let start = self.i;
            let v = self.expr(0)?;
            if let Some(t) = params.get(args.len()) {
                self.expect_type(start, &v, self.known_type(t).as_ref())?;
            }
            args.push(v);
            if !self.eat(",") {
                self.need(")")?;
                break;
            }
        }
        if params.len() != args.len() {
            return Err(format!(
                "closure {key}: expected {} arguments, received {}",
                params.len(),
                args.len()
            ));
        }
        let input = match args.as_slice() {
            [] => "0".into(),
            [a] => a.clone(),
            _ => {
                let list = self.rt("list", &[]);
                for a in args {
                    self.rt("push", &[&list, &a]);
                }
                list
            }
        };
        let result = self.val(&format!(
            "call i64 @apply(i64 {tag}, i64 {env}, i64 {input})"
        ));
        self.types.insert(result.clone(), output);
        Ok(result)
    }
    pub fn captured_block(
        &mut self,
        params: Vec<String>,
        types: Vec<String>,
        output: Option<String>,
    ) -> R<String> {
        let start = self.i;
        self.skip("{", "}")?;
        let captures: Vec<_> = self
            .vars
            .iter()
            .filter(|v| {
                !params.contains(v)
                    && self.t[start..self.i].iter().any(|(t, _)| {
                        t == *v
                            || t.starts_with('"')
                                && t.contains('$')
                                && t.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                                    .any(|word| word == *v)
                    })
            })
            .cloned()
            .collect();
        self.i = start;
        let name = format!(".closure.{}", self.id());
        let tag = self.closures.len();
        self.closures.push(name.clone());
        let env = self.rt("list", &[]);
        self.rt("push", &[&env, &tag.to_string()]);
        for key in &captures {
            let value = self.load(key);
            self.use_place(&value, false)?;
            self.rt("push", &[&env, &value]);
        }
        let mut outer = P::default();
        macro_rules! swap_locals {
            () => {{
                std::mem::swap(&mut outer.frame, &mut self.frame);
                std::mem::swap(&mut outer.types, &mut self.types);
                std::mem::swap(&mut outer.body, &mut self.body);
                std::mem::swap(&mut outer.roots, &mut self.roots);
                std::mem::swap(&mut outer.vars, &mut self.vars);
                std::mem::swap(&mut outer.store, &mut self.store);
                std::mem::swap(&mut outer.exit, &mut self.exit);
                std::mem::swap(&mut outer.deferred, &mut self.deferred);
                std::mem::swap(&mut outer.catch, &mut self.catch);
                std::mem::swap(&mut outer.loops, &mut self.loops);
                std::mem::swap(&mut outer.mutable_args, &mut self.mutable_args);
                std::mem::swap(&mut outer.u32s, &mut self.u32s);
                std::mem::swap(&mut outer.recur_args, &mut self.recur_args);
            }};
        }
        swap_locals!();
        self.start();
        self.frame.contract = outer.frame.contract.clone();
        // Fork hands its error to Task.join. Ordinary closures return directly.
        if let Some(ty) = output {
            self.frame.contract.fails.clear();
            self.frame.propagate = self.catch.clone();
            self.frame.infallible = Some(self.catch.clone());
            self.frame.result = self.known_type(&ty);
        }
        for (i, key) in params.iter().enumerate() {
            let input = if params.len() == 1 {
                "%arg_input".into()
            } else {
                self.rt("index", &["%arg_input", &i.to_string()])
            };
            self.save(key, &input);
            self.types.insert(key.clone(), types[i].clone());
            if types[i] == "u32" {
                self.u32s.insert(key.clone());
            }
        }
        for (idx, key) in captures.iter().enumerate() {
            let value = self.rt("index", &["%arg_env", &(idx + 1).to_string()]);
            self.save(key, &value);
            if let Some(ty) = outer.types.get(key) {
                self.types.insert(key.clone(), ty.clone());
            }
            if outer.u32s.contains(key) {
                self.u32s.insert(key.clone());
            }
        }
        self.frame.captures = captures;
        self.block(true)?;
        self.finish(&name, vec!["env".into(), "input".into()])?;
        swap_locals!();
        Ok(env)
    }
    pub fn dispatch(&self) -> String {
        let mut ir=String::from("define internal i64 @apply(i64 %id, i64 %env, i64 %input) {\nswitch i64 %id, label %bad [\n");
        for i in 0..self.closures.len() {
            ir += &format!("i64 {i}, label %case{i}\n");
        }
        ir += "]\nbad:\ncall void @llvm.trap()\nunreachable\n";
        for (i, k) in self.closures.iter().enumerate() {
            ir += &format!(
                "case{i}:\n%r{i} = call i64 @b_{k}(i64 %env, i64 %input)\nret i64 %r{i}\n"
            );
        }
        ir += "}\ndeclare void @llvm.trap()\n";
        ir
    }
}
