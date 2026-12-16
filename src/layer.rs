// Service declarations are interfaces. Record the methods of each concrete
// layer separately and resolve them when a reachable provide names the layer.
use super::project::Tok;
use super::*;

#[derive(Clone, Default)]
pub struct Layer {
    pub path: std::path::PathBuf,
    pub scope: String,
    pub needs: BTreeSet<String>,
    pub services: Vec<String>,
    pub methods: Vec<String>,
    pub initializers: Vec<(String, Vec<Tok>)>,
    pub group: Vec<String>,
}

impl P {
    pub fn path_name(&mut self) -> R<String> {
        let mut name = self.take()?;
        while self.eat(".") {
            name.push('.');
            name += &self.take()?;
        }
        Ok(name)
    }
    pub fn provide(&mut self) -> R<String> {
        self.frame.providers.push(self.frame.contract.needs.clone());
        let saved = self.rt("layer_enter", &[]);
        self.need("{")?;
        let mut pending = Vec::new();
        while !self.eat("}") {
            let mut layer = self.path_name()?;
            if self.eat("=") {
                self.provide_service(&layer);
                layer = self.path_name()?;
            }
            pending.push(layer);
            if self.at(0) == "(" {
                self.skip("(", ")")?;
            }
            self.eat(",");
        }
        let mut seen = BTreeSet::new();
        while let Some(name) = pending.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            self.provide_service(&name);
            let name = self.aliases.get(&name).cloned().unwrap_or(name);
            self.provide_service(&name);
            let Some(layer) = self.layers.get(&name).cloned() else {
                continue;
            };
            pending.extend(layer.group);
            if !layer.methods.is_empty() {
                let id = self.lit(&name);
                self.rt("capture_routes", &[&id]);
            }
            for m in &layer.methods {
                self.layer_methods.insert(format!("{name}.{m}"));
            }
            for service in &layer.services {
                self.provide_service(service);
                if service.starts_with("std.") {
                    if service == "std.sys.Env" && layer.methods.iter().any(|m| m == "var") {
                        let target = format!("{name}.var");
                        let index =
                            if let Some(i) = self.env_layers.iter().position(|f| f == &target) {
                                i
                            } else {
                                self.calls.push((target.clone(), 1));
                                self.env_layers.push(target);
                                self.env_layers.len() - 1
                            };
                        self.rt("bind_env", &[&(index + 1).to_string()]);
                    }
                    continue;
                }
                let mut prefix = service.as_str();
                loop {
                    self.prefixes.insert(prefix.to_owned());
                    if let Some((head, _)) = prefix.rsplit_once('.') {
                        prefix = head;
                    } else {
                        break;
                    }
                }
                for m in &layer.methods {
                    let symbol = format!("{service}.{m}");
                    let target = format!("{name}.{m}");
                    let route = format!("route.{symbol}");
                    self.aliases.insert(symbol, route.clone());
                    let targets = self.routes.entry(route.clone()).or_default();
                    let index = if let Some(i) = targets.iter().position(|f| f == &target) {
                        i
                    } else {
                        if let Some(&arity) = self.route_calls.get(&route) {
                            self.calls.push((target.clone(), arity));
                        }
                        targets.push(target);
                        targets.len() - 1
                    };
                    let key = self.lit(&route);
                    self.rt("route_set", &[&key, &index.to_string()]);
                }
            }
            for (variable, tokens) in layer.initializers {
                let old = std::mem::replace(&mut self.t, tokens);
                let i = std::mem::replace(&mut self.i, 0);
                let start = self.calls.len();
                let scope = std::mem::replace(&mut self.scope, layer.scope.clone());
                let value = self.expr(0)?;
                self.scope = scope;
                for i in start..self.calls.len() {
                    self.call_sources
                        .entry(i)
                        .or_insert_with(|| layer.path.clone());
                }
                self.t = old;
                self.i = i;
                let key = self.lit(&format!("{name}.{variable}"));
                self.rt("layer_set", &[&key, &value]);
            }
        }
        Ok(saved)
    }

    pub fn restore_env(&mut self, saved: String) {
        self.frame.contract.needs = self.frame.providers.pop().expect("balanced provide");
        self.rt("layer_leave", &[&saved]);
    }
    pub fn route_dispatch(&self) -> R<String> {
        let mut ir = String::new();
        for (route, targets) in &self.routes {
            let Some(&arity) = self.route_calls.get(route) else {
                continue;
            };
            let args = (0..arity)
                .map(|i| format!("i64 %a{i}"))
                .collect::<Vec<_>>()
                .join(",");
            let comma = if arity == 0 { "" } else { "," };
            ir+=&format!("define internal i64 @dispatch_{route}(i64 %id{comma}{args}){{\nswitch i64 %id,label %c0 [");
            let mut cases = String::new();
            for (i, symbol) in targets.iter().enumerate() {
                if self.functions.get(symbol) != Some(&arity) {
                    return Err(format!("invalid provider signature {symbol}"));
                }
                ir += &format!("i64 {i},label %c{i} ");
                cases += &format!("c{i}:\n%r{i}=call i64 @b_{symbol}({args})\nret i64 %r{i}\n");
            }
            ir += &format!("]\n{cases}}}\n");
        }
        Ok(ir)
    }

    pub fn env_dispatch(&self) -> String {
        let mut ir=String::from("declare i64 @bc_host_env(i64)\ndefine internal i64 @bc_lookup(i64 %id,i64 %key){\nswitch i64 %id,label %host [");
        let mut cases = String::new();
        for (i, symbol) in self.env_layers.iter().enumerate() {
            ir += &format!("i64 {}, label %c{i} ", i + 1);
            cases += &format!("c{i}:\n%v{i}=call i64 @b_{symbol}(i64 %key)\nret i64 %v{i}\n");
        }
        ir += &format!(
            "]\n{cases}host:\n%fallback=call i64 @bc_host_env(i64 %key)\nret i64 %fallback\n}}\n"
        );
        ir
    }

    // The local native backend executes the callback synchronously on the
    // owning thread. Inline it so assignments to captured locals are retained.
    pub fn with_mutex(&mut self) -> R<String> {
        self.skip("<", ">")?;
        self.need("(")?;
        let cell = self.expr(0)?;
        self.need(",")?;
        self.need("|")?;
        self.eat("mut");
        let key = self.take()?;
        self.need(":")?;
        self.ty()?;
        self.need("|")?;
        let value = self.eat("->");
        if value {
            self.ty()?;
        }
        let prev = if self.vars.contains(&key) {
            Some(self.load(&key))
        } else {
            None
        };
        let inner = self.rt(if self.wasm { "deref" } else { "mutex_enter" }, &[&cell]);
        if !self.wasm {
            self.check();
        }
        self.save(&key, &inner);
        let result = if value {
            self.value_block()?
        } else {
            self.block(false)?;
            "0".into()
        };
        let updated = self.load(&key);
        self.rt(
            if self.wasm { "update" } else { "mutex_leave" },
            &[&cell, &updated],
        );
        if let Some(old) = prev {
            self.save(&key, &old);
        }
        self.eat(",");
        self.need(")")?;
        Ok(result)
    }
}
