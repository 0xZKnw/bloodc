// Non-mutating comparator closures. A list holds a dispatch tag followed by
// captured values. Only compiler-generated targets can be called.
use super::*;
impl P {
    pub fn closure(&mut self) -> R<String> {
        self.eat("mut");
        let arg = self.take()?;
        self.need(":")?;
        self.ty()?;
        self.need("|")?;
        if self.eat("->") {
            self.ty()?;
        }
        self.captured_block(arg)
    }
    pub fn captured_block(&mut self, arg: String) -> R<String> {
        let start = self.i;
        self.skip("{", "}")?;
        let captures: Vec<_> = self
            .vars
            .iter()
            .filter(|v| {
                **v != arg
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
                std::mem::swap(&mut outer.callbacks, &mut self.callbacks);
            }};
        }
        swap_locals!();
        self.start();
        self.frame.contract = outer.frame.contract.clone();
        self.save(&arg, "%arg_input");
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
