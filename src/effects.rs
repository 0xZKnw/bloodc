// Index contracts before lowering, including forward and recursive calls.
// A locally provided layer is visible only until its provide block exits.
use super::*;
use project::Tok;

#[derive(Clone, Default)]
pub struct Contract {
    pub needs: BTreeSet<String>,
    pub fails: BTreeSet<String>,
}

impl Contract {
    pub fn parse(ts: &[Tok]) -> Self {
        let mut out = Self::default();
        let mut i = if ts.first().is_some_and(|t| t.0 == "fn") {
            ts.iter().position(|t| t.0 == ")").unwrap_or(ts.len())
        } else {
            0
        };
        // An effect suffix on a returned callback belongs to the callback.
        if ts.get(i + 1).is_some_and(|t| t.0 == "->")
            && ts
                .get(i + 2)
                .is_some_and(|t| matches!(t.0.as_str(), "|" | "||"))
        {
            return out;
        }
        while i + 1 < ts.len() {
            let set = match ts[i].0.as_str() {
                "needs" => &mut out.needs,
                "fails" => &mut out.fails,
                "from" => break,
                "{" | ";" | "requires" => break,
                _ => {
                    i += 1;
                    continue;
                }
            };
            if ts[i + 1].0 != "{" {
                break;
            }
            i += 2;
            while i < ts.len() && ts[i].0 != "}" {
                let start = i;
                while i < ts.len() && !matches!(ts[i].0.as_str(), "," | "}") {
                    i += 1;
                }
                if start < i {
                    set.insert(ts[start..i].iter().map(|t| t.0.as_str()).collect());
                }
                if i < ts.len() && ts[i].0 == "," {
                    i += 1;
                }
            }
            i += 1;
        }
        out
    }
}

impl P {
    pub fn expand_services(&self, initial: &BTreeSet<String>) -> BTreeSet<String> {
        let mut have = BTreeSet::new();
        let mut pending: Vec<_> = initial.iter().cloned().collect();
        while let Some(name) = pending.pop() {
            if !have.insert(name.clone()) {
                continue;
            }
            let key = self.aliases.get(&name).unwrap_or(&name);
            if let Some(layer) = self.layers.get(key) {
                pending.extend(layer.group.iter().chain(&layer.services).cloned());
            }
        }
        have
    }
    fn available(&self, name: &str) -> bool {
        let have = &self.frame.contract.needs;
        have.contains(name)
            || have.contains(&format!("{}.{name}", self.scope))
            || name
                .strip_prefix(&format!("{}.", self.scope))
                .is_some_and(|s| have.contains(s))
            || (name.starts_with("std.sys.") && have.contains("std.sys.Host"))
    }
    pub fn provide_service(&mut self, service: &str) {
        let key = if let Some(name) = service.strip_prefix("std.sys.System") {
            format!("std.sys.{name}")
        } else {
            match service {
                "tls.NativeAes" => "tls.Aes".into(),
                "http.DnsLookup" => "http.HostLookup".into(),
                _ => service.into(),
            }
        };
        self.frame.contract.needs.insert(key);
    }
    pub fn require_service(&self, service: &str) -> R<()> {
        let expanded = self.expand_services(&[service.to_owned()].into());
        if self.available(service)
            || expanded.len() > 1
                && expanded
                    .iter()
                    .filter(|s| !self.layers.contains_key(self.aliases.get(*s).unwrap_or(*s)))
                    .all(|s| self.available(s))
        {
            Ok(())
        } else {
            Err(format!(
                "missing service {service}, declare it in needs or provide a layer"
            ))
        }
    }
    pub fn same_error(&self, left: &str, right: &str) -> bool {
        let canonical = |name: &str| {
            let qualified = format!("{}.{name}", self.scope);
            self.aliases
                .get(&qualified)
                .or_else(|| self.aliases.get(name))
                .cloned()
                .unwrap_or_else(|| {
                    if name.contains('.')
                        || self.records.contains_key(name)
                        || self.scope.is_empty()
                    {
                        name.to_owned()
                    } else {
                        qualified
                    }
                })
        };
        left == right || canonical(left) == canonical(right)
    }
    pub fn check_failure(&mut self, ty: &str) -> R<()> {
        if self.catch != self.frame.propagate {
            self.frame
                .pending_errors
                .entry(self.catch.clone())
                .or_default()
                .insert(ty.to_owned());
            return Ok(());
        }
        let declared = &self.frame.contract.fails;
        if !(self.test_filter.is_some() && declared.contains("TestFailure"))
            && !declared.iter().any(|other| self.same_error(ty, other))
        {
            return Err(format!("unhandled error {ty}, add it to fails or catch it"));
        }
        Ok(())
    }
    pub fn check_call(&mut self, name: &str) -> R<()> {
        if let Some((service, _)) = name.strip_prefix("route.").and_then(|s| s.rsplit_once('.')) {
            self.require_service(service)?;
        }
        let Some(contract) = self.contracts.get(name).cloned() else {
            return Ok(());
        };
        self.check_contract(name, &contract)
    }
    pub fn check_contract(&mut self, name: &str, contract: &Contract) -> R<()> {
        for need in &contract.needs {
            self.require_service(need)
                .map_err(|e| format!("{name}: {e}"))?;
        }
        if self.at(0) == "?" {
            for error in &contract.fails {
                self.check_failure(error)
                    .map_err(|e| format!("{name}: {e}"))?;
            }
        } else if !contract.fails.is_empty() && self.at(0) != "??" && self.frame.try_depth == 0 {
            return Err(format!("fallible call {name} requires ?, ?? or try"));
        }
        Ok(())
    }
}
