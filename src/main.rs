use std::{fs, path::Path, process::Command};
type R<T> = Result<T, String>;
use std::collections::{BTreeSet, HashMap};
#[cfg(all(target_arch = "x86_64", target_os = "linux", not(feature = "clang")))]
mod llvm;
#[cfg(any(
    not(all(target_arch = "x86_64", target_os = "linux")),
    feature = "clang"
))]
mod llvm {
    pub fn verify(ir: &str) -> Result<(), String> {
        use std::io::Write;
        let mut child = std::process::Command::new("clang")
            .args([
                "-Wno-override-module",
                "-x",
                "ir",
                "-c",
                "-",
                "-o",
                "/dev/null",
            ])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(ir.as_bytes())
            .map_err(|e| e.to_string())?;
        if !child.wait().map_err(|e| e.to_string())?.success() {
            return Err("LLVM IR compilation failed".into());
        }
        Ok(())
    }
    pub fn object(_: &str) -> Result<(), String> {
        let status = std::process::Command::new("clang")
            .args([
                "-Wno-override-module",
                "-fPIC",
                "-x",
                "ir",
                "-c",
                "target/program.ll",
                "-o",
                "target/program.o",
            ])
            .status()
            .map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err("LLVM IR compilation failed".into())
        }
    }
}
#[derive(Default)]
struct P {
    t: Vec<(String, usize)>,
    i: usize,
    out: String,
    globals: String,
    body: String,
    n: usize,
    vars: BTreeSet<String>,
    roots: HashMap<String, usize>,
    store: HashMap<String, (String, String, String)>,
    catch: String,
    exit: String,
    deferred: Vec<(String, String, bool)>,
    loops: Vec<loops::Loop>,
    recur_args: HashMap<String, Vec<String>>,
    constants: BTreeSet<String>,
    constant_names: HashMap<String, String>,
    functions: HashMap<String, usize>,
    generics: generic::Generics,
    calls: Vec<(String, usize)>,
    call_sources: HashMap<usize, std::path::PathBuf>,
    prefixes: BTreeSet<String>,
    enums: BTreeSet<String>,
    variants: HashMap<String, BTreeSet<String>>,
    payloads: BTreeSet<String>,
    imports: BTreeSet<String>,
    service_owners: HashMap<String, String>,
    services: HashMap<String, (String, usize)>,
    exports: HashMap<String, String>,
    bridges: String,
    header: String,
    test_filter: Option<String>,
    matches: Vec<String>,
    contracts: HashMap<String, effects::Contract>,
    copy_types: BTreeSet<String>,
    records: HashMap<String, Vec<(String, usize)>>,
    layers: HashMap<String, layer::Layer>,
    env_layers: Vec<String>,
    routes: std::collections::BTreeMap<String, Vec<String>>,
    route_calls: HashMap<String, usize>,
    direct_env: bool,
    current_layer: Option<String>,
    layer_methods: BTreeSet<String>,
    layer_states: HashMap<String, Vec<(String, String)>>,
    closures: Vec<String>,
    wasm: bool,
    types: HashMap<String, String>,
    returns: HashMap<String, String>,
    view_params: HashMap<String, Vec<usize>>,
    methods: HashMap<String, bool>,
    mutable_args: Vec<String>,
    mut_signatures: HashMap<String, Vec<bool>>,
    mut_calls: Vec<(String, Vec<bool>, usize)>,
    frame: semantics::Frame,
    record_defs: HashMap<String, HashMap<String, Option<Value>>>,
    initializers: Vec<semantics::Initializer>,
    param_types: HashMap<String, Vec<Option<Value>>>,
    typed_calls: Vec<(String, Vec<Option<Value>>, usize)>,
    u32s: BTreeSet<String>,
    aliases: HashMap<String, String>,
    scope: String,
}
/// Tokenize keeping original line numbers for parse diagnostics.
fn scan(src: &str) -> R<P> {
    let mut t = vec![];
    let mut s = src;
    let mut l = 1;
    while !s.is_empty() {
        let b = s.as_bytes();
        let mut n = 1;
        if b[0].is_ascii_whitespace() {
            if b[0] == 10 {
                l += 1
            }
            s = &s[1..];
            continue;
        }
        if s.starts_with("//") {
            s = &s[s.find('\n').unwrap_or(s.len())..];
            continue;
        }
        if s.starts_with("c\"") {
            s = &s[1..];
            continue;
        }
        if s.starts_with("r#") && b.get(2).is_some_and(u8::is_ascii_alphabetic) {
            s = &s[2..];
            continue;
        }
        if s.starts_with("\"\"\"") {
            let end = 3 + s[3..]
                .find("\"\"\"")
                .ok_or_else(|| format!("unterminated multiline string at line {l}"))?;
            let body = &s[3..end];
            // Triple quotes allow literal quotes and newlines, but still process escapes.
            let lines = body.matches('\n').count();
            let body = body
                .strip_prefix("\r\n")
                .or_else(|| body.strip_prefix('\n'))
                .unwrap_or(body);
            let mut quoted = String::from('"');
            let mut escaped = false;
            for c in body.chars() {
                if c == '"' && !escaped {
                    quoted.push('\\');
                }
                quoted.push(c);
                escaped = c == '\\' && !escaped;
            }
            quoted.push('"');
            t.push((quoted, l));
            l += lines;
            s = &s[end + 3..];
            continue;
        }
        if matches!(b[0], 34 | 39) {
            n = quoted(b, 0, 0).ok_or_else(|| format!("quote line {l}"))?;
        } else if b[0].is_ascii_digit() {
            while n < b.len() && (b[n].is_ascii_digit() || b[n] == 95) {
                n += 1
            }
            if b.get(n) == Some(&46) && b.get(n + 1).is_some_and(u8::is_ascii_digit) {
                n += 1;
                while n < b.len() && (b[n].is_ascii_digit() || b[n] == 95) {
                    n += 1
                }
            }
            if matches!(b.get(n), Some(b'e' | b'E'))
                && b.get(n + 1)
                    .is_some_and(|d| d.is_ascii_digit() || matches!(d, b'+' | b'-'))
            {
                n += 1;
                if matches!(b.get(n), Some(b'+' | b'-')) {
                    n += 1;
                }
                while n < b.len() && b[n].is_ascii_digit() {
                    n += 1;
                }
            }
            while n < b.len() && (b[n].is_ascii_alphanumeric() || b[n] == b'_') {
                n += 1
            }
        } else if b[0].is_ascii_alphanumeric() || b[0] == 95 {
            while n < b.len() && (b[n].is_ascii_alphanumeric() || b[n] == 95) {
                n += 1
            }
        } else if [
            "=>", "->", "..", "??", "&&", "||", "^=", "|=", "&=", "*=", "-=", "==", "!=", "<=",
            ">=", "+=", "/=",
        ]
        .iter()
        .any(|x| s.starts_with(x))
        {
            n = 2
        } else if !b[0].is_ascii() {
            n = s.chars().next().unwrap().len_utf8();
        }
        t.push((s[..n].to_string(), l));
        s = &s[n..];
    }
    t.push(("".into(), l));
    Ok(P {
        t,
        i: 0,
        ..Default::default()
    })
}
impl P {
    fn at(&self, n: usize) -> &str {
        self.t.get(self.i + n).map(|v| v.0.as_str()).unwrap_or("")
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.at(0) == s {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn take(&mut self) -> R<String> {
        let a = self.at(0).to_string();
        if a.is_empty() {
            return Err("unexpected EOF".into());
        }
        self.i += 1;
        Ok(a)
    }
    fn need(&mut self, s: &str) -> R<()> {
        if self.eat(s) {
            Ok(())
        } else {
            Err(format!("expected {s}"))
        }
    }
    fn skip(&mut self, a: &str, b: &str) -> R<()> {
        self.need(a)?;
        let mut n = 1;
        while n > 0 {
            let t = self.take()?;
            if t == a {
                n += 1
            }
            if t == b {
                n -= 1
            }
        }
        Ok(())
    }
    fn type_name(&self, offset: usize) -> String {
        let mut name = self.at(offset).to_owned();
        let mut i = offset + 1;
        while self.at(i) == "." {
            name.push('.');
            name.push_str(self.at(i + 1));
            i += 2;
        }
        if name == "[" && matches!(self.at(i + 1), "]" | ";") {
            return format!("[{}]", self.at(i));
        }
        if name == "Vec" && self.at(i) == "<" {
            name = format!("Vec<{}>", self.type_name(i + 1));
        }
        name
    }
    fn ty(&mut self) -> R<()> {
        self.eat("view");
        if self.at(0) == "(" {
            return self.skip("(", ")");
        }
        if self.at(0) == "[" {
            return self.skip("[", "]");
        }
        self.take()?;
        while self.eat(".") {
            self.take()?;
        }
        if self.at(0) == "<" {
            self.skip("<", ">")?
        }
        Ok(())
    }
    fn args(&mut self) -> R<Vec<String>> {
        let mut a = vec![];
        while !self.eat(")") {
            a.push(self.expr(0)?);
            if !self.eat(",") {
                self.need(")")?;
                break;
            }
        }
        Ok(a)
    }
    fn id(&mut self) -> String {
        self.n += 1;
        format!("v{}", self.n)
    }
    fn emit(&mut self, s: &str) {
        self.body += s;
        self.body += "\n"
    }
    fn root(&mut self, name: &str, v: &str) {
        if self.wasm {
            return;
        }
        let n = self.roots.len();
        let i = *self.roots.entry(name.to_owned()).or_insert(n);
        self.emit(&format!("call void @bc_root(i32 {i}, i64 {v})"));
    }
    fn unrooted(&mut self, s: &str) -> String {
        let v = format!("%{}", self.id());
        self.emit(&format!("{v} = {s}"));
        v
    }
    fn val(&mut self, s: &str) -> String {
        let v = self.unrooted(s);
        if s.starts_with("call i64 ") || s.starts_with("load i64 ") {
            self.root(&v, &v);
        }
        v
    }
    fn label(&mut self, l: &str) {
        self.emit(&format!("{l}:"))
    }
    fn jump(&mut self, l: &str) {
        self.emit(&format!("br label %{}", self.target(l)))
    }
    fn branch(&mut self, c: &str, y: &str, n: &str) {
        let b = self.val(&format!("icmp ne i64 {c}, 0"));
        self.emit(&format!(
            "br i1 {b}, label %{}, label %{}",
            self.target(y),
            self.target(n)
        ))
    }
    // Allocate before splitting control flow so all paths (including paths
    // that skip creation of the closure) see the same representation.
    fn save_binding(&mut self, k: &str, v: &str) {
        if self.frame.shared_names.contains(k) {
            let cell = self.rt("ref", &[v]);
            self.install_cell(k, &cell);
            if let Some(ty) = self.types.get(v).cloned() {
                self.types.insert(k.into(), ty);
            }
        } else {
            self.save(k, v)
        }
    }
    fn install_cell(&mut self, k: &str, cell: &str) {
        let slot = self.frame.names.get(k).cloned().unwrap_or_else(|| k.into());
        self.frame.cells.remove(&slot);
        self.save(k, cell);
        self.frame.cells.insert(slot);
    }
    fn save(&mut self, k: &str, v: &str) {
        if let Some(ty) = self.types.get(v).cloned() {
            self.types.insert(k.into(), ty);
        }
        self.vars.insert(k.into());
        let slot = self.frame.names.get(k).cloned().unwrap_or_else(|| k.into());
        let k = slot.as_str();
        if self.frame.cells.contains(k) {
            let cell = self.val(&format!("load i64, ptr %slot_{k}"));
            self.rt("update", &[&cell, v]);
            return;
        }
        self.frame.slots.insert(slot.clone());
        self.root(k, v);
        self.emit(&format!("store i64 {v}, ptr %slot_{k}"))
    }
    fn branch_result(&mut self, slot: &str, fact: Option<Value>) -> String {
        let v = self.load(slot);
        if let Some(t) = fact {
            self.types.insert(v.clone(), t.label());
            self.frame.branches.insert(v.clone(), t);
        }
        v
    }
    fn load(&mut self, k: &str) -> String {
        let slot = self.frame.names.get(k).map_or(k, String::as_str);
        let shared = self.frame.cells.contains(slot);
        let v = self.val(&format!("load i64, ptr %slot_{slot}"));
        let v = if shared { self.rt("deref", &[&v]) } else { v };
        if let Some(ty) = self.types.get(k).cloned() {
            self.types.insert(v.clone(), ty);
        }
        self.store
            .insert(v.clone(), ("var".into(), k.into(), String::new()));
        v
    }
    /// Emit a runtime call. Values use a tagged i64 ABI.
    fn rt(&mut self, op: &str, a: &[&str]) -> String {
        assert!(a.len() <= 3);
        let g = self.id();
        let b = op.as_bytes();
        self.globals += &format!(
            "@{g} = private unnamed_addr constant [{} x i8] c\"{}\\00\"\n",
            b.len() + 1,
            b.iter().map(|x| format!("\\{x:02X}")).collect::<String>()
        );
        let mut args = ["-1"; 3];
        args[..a.len()].copy_from_slice(a);
        let call = format!(
            "call i64 @rt(ptr @{g}, i64 {}, i64 {}, i64 {})",
            args[0], args[1], args[2]
        );
        // These opcodes return scalar bits, never a reference into the arena.
        // In particular, raw u64 bits can look like an unrelated object ID.
        let result = match op {
            "eq" | "<" | ">" | "<=" | ">=" | "is_some" | "is_none" | "raw" | "to_u8" | "to_u16"
            | "to_u32" | "len" => self.unrooted(&call),
            _ => self.val(&call),
        };
        if op == "clone" {
            if let Some(ty) = self.types.get(a[0]).cloned() {
                self.types.insert(result.clone(), ty);
            }
        }
        if op == "index" {
            if let Some(ty) = self
                .types
                .get(a[0])
                .and_then(|ty| {
                    ty.strip_prefix("Vec<")
                        .and_then(|s| s.strip_suffix('>'))
                        .or_else(|| ty.strip_prefix('[')?.strip_suffix(']'))
                })
                .map(str::to_owned)
            {
                let inferred = ty
                    .strip_prefix("Option<")
                    .and_then(|v| v.strip_suffix('>'))
                    .unwrap_or(&ty);
                self.types.insert(result.clone(), inferred.to_owned());
            }
        }
        if op.starts_with("std.simd.") && !op.ends_with("to_array")
            || op.starts_with("lane.")
            || op == "swizzle"
        {
            self.types.insert(result.clone(), "simd".into());
        }
        result
    }
    fn lit(&mut self, s: &str) -> String {
        self.rt(&format!(":{s}"), &[&s.len().to_string()])
    }
    fn field(&mut self, x: &str, k: &str) -> String {
        // Field names are compiler-generated identifiers, unlike arbitrary map keys.
        let v = self.rt(&format!("get.{k}"), &[x]);
        if let Some(fields) = self.types.get(x).and_then(|ty| {
            self.records
                .get(ty)
                .or_else(|| self.records.get(&format!("{}.{ty}", self.scope)))
        }) {
            if let Some(i) = fields.windows(2).position(|w| w[0].0 == k && w[1].0 == ":") {
                let mut end = i + 3;
                if fields.get(end).is_some_and(|t| t.0 == "<") {
                    let mut depth = 1;
                    end += 1;
                    while depth > 0 && end < fields.len() {
                        match fields[end].0.as_str() {
                            "<" => depth += 1,
                            ">" => depth -= 1,
                            _ => {}
                        }
                        end += 1;
                    }
                } else {
                    while fields.get(end).is_some_and(|t| t.0 == ".") {
                        end += 2;
                    }
                }
                if let Some(ty) = fields.get(i + 2..end) {
                    self.types
                        .insert(v.clone(), ty.iter().map(|t| t.0.as_str()).collect());
                }
            }
        }
        self.store
            .insert(v.clone(), (format!("set.{k}"), x.into(), "-1".into()));
        v
    }
    fn put(&mut self, x: &str, k: &str, v: &str) {
        self.rt(&format!("set.{k}"), &[x, "-1", v]);
    }
    fn cmp(&mut self, op: &str, a: &str, b: &str) -> String {
        let v = self.val(&format!("icmp {op} i64 {a}, {b}"));
        self.val(&format!("zext i1 {v} to i64"))
    }
    fn check(&mut self) {
        let err = self.rt("error", &[]);
        let ok = self.id();
        self.branch(&err, &self.catch.clone(), &ok);
        self.label(&ok)
    }
    fn fail_expr(&mut self) -> R<()> {
        if self.frame.infallible.as_ref() == Some(&self.catch) {
            return Err("unhandled fail requires a fails clause or a local try".into());
        }
        let mut ty = self.type_name(0);
        if let Some((base, _)) = ty.rsplit_once('.') {
            if self.enums.contains(base) {
                ty = base.to_owned();
            }
        }
        if self.records.contains_key(&ty) || self.enums.contains(&ty) {
            self.check_failure(&ty)?;
        }
        let start = self.i;
        let mut e = self.expr(0)?;
        if let Some(scalar) = self.scalar(start) {
            let inferred = match &scalar {
                Value::Integer(..) => self
                    .frame
                    .contract
                    .fails
                    .iter()
                    .find(|ty| {
                        Scalar::parse(ty).is_some_and(|t| t.check(Some(scalar.clone())).is_ok())
                    })
                    .cloned(),
                _ => None,
            };
            self.check_failure(&inferred.unwrap_or_else(|| scalar.label()))?;
        }
        if let Some(Value::Record(name)) = self.types.get(&e).and_then(|ty| self.known_type(ty)) {
            self.check_failure(&name)?;
            let tag = self.lit(&name);
            e = self.rt("clone", &[&e]);
            self.put(&e, "@tag", &tag);
        }
        self.abort(&e);
        Ok(())
    }
    fn abort(&mut self, e: &str) {
        self.rt("fail", &[e]);
        self.jump(&self.catch.clone());
        let dead = self.id();
        self.label(&dead)
    }
    fn quote(&mut self, t: &str) -> R<String> {
        let mut s = &t[1..t.len() - 1];
        let mut x = self.lit("");
        while let Some(i) = s.find('$') {
            let v = self.lit(&decode_segment(&s[..i])?);
            x = self.rt("concat", &[&x, &v]);
            s = &s[i + 1..];
            let v = if s.starts_with('$') {
                s = &s[1..];
                self.lit("$")
            } else if s.starts_with(|c: char| c.is_ascii_digit()) {
                self.lit("$")
            } else if s.starts_with('{') {
                let j = end_brace(s)?;
                let old = std::mem::replace(&mut self.t, scan(&s[1..j])?.t);
                let i = std::mem::replace(&mut self.i, 0);
                let v = self.expr(0)?;
                self.t = old;
                self.i = i;
                s = &s[j + 1..];
                v
            } else {
                let j = s
                    .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .unwrap_or(s.len());
                let k = &s[..j];
                s = &s[j..];
                if k.is_empty() {
                    self.lit("$")
                } else if self.vars.contains(k) || self.constants.contains(k) {
                    let v = self.var(k);
                    self.use_place(&v, false)?;
                    v
                } else {
                    return Err(format!("unknown interpolated variable {k}"));
                }
            };
            x = self.rt("concat", &[&x, &v]);
        }
        let v = self.lit(&decode_segment(s)?);
        Ok(self.rt("concat", &[&x, &v]))
    }
    fn var(&mut self, k: &str) -> String {
        if self.constants.contains(k) && !self.vars.contains(k) {
            let k = self.constant_names.get(k).map_or(k, String::as_str);
            self.calls.push((k.into(), 0));
            self.val(&format!("call i64 @b_{k}()"))
        } else {
            self.load(k)
        }
    }
    /// Precedence climbing with explicit control flow for lazy operators.
    fn value_block(&mut self) -> R<String> {
        self.frame.block_value = None;
        let v = self.scoped(Self::value_body)?;
        if self.frame.last_exit {
            self.frame.block_value = None;
        }
        Ok(v)
    }
    fn value_body(&mut self) -> R<String> {
        self.need("{")?;
        loop {
            if self.eat("}") {
                return Ok("0".into());
            }
            if self.at(0) == "if" {
                let mut j = 0;
                let mut level = 0;
                while !self.at(j).is_empty() {
                    match self.at(j) {
                        "{" => level += 1,
                        "}" => {
                            level -= 1;
                            if level == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1
                }
                if self.at(j + 1) != "else" {
                    self.stmt(false)?;
                    self.eat(";");
                    continue;
                }
            }
            if matches!(self.at(0), "return" | "fail" | "break" | "continue") {
                self.stmt(false)?;
                self.eat(";");
                self.need("}")?;
                return Ok("0".into());
            }
            let mut j = 1;
            loop {
                if self.at(j) == "." {
                    j += 2;
                } else if self.at(j) == "[" {
                    let mut depth = 1;
                    j += 1;
                    while depth > 0 && !self.at(j).is_empty() {
                        match self.at(j) {
                            "[" => depth += 1,
                            "]" => depth -= 1,
                            _ => {}
                        }
                        j += 1;
                    }
                } else {
                    break;
                }
            }
            if matches!(self.at(0), "let" | "for" | "while" | "defer" | "assert")
                || matches!(self.at(j), "=" | "+=" | "-=" | "*=" | "/=" | "&=" | "|=")
            {
                self.stmt(false)?;
                self.eat(";");
                continue;
            }
            let start = self.i;
            let v = self.expr(0)?;
            if (self.eat(";") || self.t[self.i].1 > self.t[self.i - 1].1) && self.at(0) != "}" {
                continue;
            }
            self.frame.block_value = self.fact(start, &v);
            let mut aliases = self.sources(&v);
            if self.t[start].0 == "move" {
                // A branch transfers the value. Only nested loans survive the move.
                if let Some(place) = self.place(&v) {
                    aliases.retain(|a| a.loan || a.source != place);
                }
                self.frame.temporary.insert(v.clone(), aliases);
            } else if !aliases.is_empty() {
                self.frame.temporary.insert(v.clone(), aliases);
            }
            self.need("}")?;
            return Ok(v);
        }
    }
    fn wrap_some(&mut self, inner: &str) -> String {
        let v = self.rt("some", &[inner]);
        if !self.is_copy(inner) {
            let origins = self.sources(inner);
            if !origins.is_empty() {
                self.frame.temporary.insert(v.clone(), origins);
            }
        }
        if let Some(ty) = self.types.get(inner).cloned() {
            self.types.insert(v.clone(), ty);
        }
        v
    }

    fn user_call(&mut self, z: String, mut receiver: Option<(String, bool)>) -> R<String> {
        let mut a = vec![];
        let mut resets = vec![];
        let mut modes = vec![];
        let mut actuals = vec![];
        let mut borrowed = Vec::new();
        let mut writes = vec![];
        let mut returned = vec![];
        let call_line = self.t[self.i - 1].1;
        while receiver.is_some() || !self.eat(")") {
            let implicit = receiver.is_some();
            let mut actual = None;
            let (v, mutable) = if let Some(pair) = receiver.take() {
                pair
            } else {
                let m = self.eat("mut");
                let start = self.i;
                let v = self.expr(0)?;
                actual = self.fact(start, &v);
                (v, m)
            };
            if self
                .view_params
                .get(&z)
                .is_some_and(|indices| indices.contains(&a.len()))
            {
                returned.extend(self.loan_sources(&v));
            }
            actuals.push(actual.clone());
            modes.push(mutable);
            let copied = matches!(
                actual,
                Some(Value::Typed(
                    Scalar::Bool | Scalar::Number | Scalar::Int(..) | Scalar::Float
                ))
            );
            if mutable || !(copied || self.is_copy(&v)) {
                self.borrow_arg(&v, mutable, &mut borrowed)?;
            }
            if mutable {
                writes.push(v.clone());
                let cell = self.rt("ref", &[&v]);
                if let Some(loc) = self.store.get(&v).cloned() {
                    resets.push((cell.clone(), loc));
                } else if !self.types.contains_key(&v) {
                    return Err("mutable location".into());
                }
                a.push(cell)
            } else {
                a.push(v)
            }
            if !implicit && !self.eat(",") {
                self.need(")")?;
                break;
            }
        }
        // Diagnose overlapping arguments before checking outstanding views.
        for value in writes {
            self.check_mutable(&value)?;
        }
        let z = self.infer_instance(z, &actuals)?;
        self.check_call(&z)?;
        let callee = if let Some(routes) = self.routes.get(&z) {
            for target in routes {
                if let Some(layer) = target
                    .rsplit_once('.')
                    .and_then(|(name, _)| self.layers.get(name))
                {
                    self.call_sources
                        .insert(self.calls.len(), layer.path.clone());
                }
                self.calls.push((target.clone(), a.len()));
                self.mut_calls
                    .push((target.clone(), modes.clone(), call_line));
            }
            self.route_calls.insert(z.clone(), a.len());
            let key = self.lit(&z);
            let context = self
                .current_layer
                .clone()
                .map(|name| self.lit(&name))
                .unwrap_or_else(|| "-1".into());
            let id = self.rt("route_get", &[&key, &context]);
            a.insert(0, id);
            format!("dispatch_{z}")
        } else {
            self.typed_calls.push((z.clone(), actuals, call_line));
            self.calls.push((z.clone(), a.len()));
            self.mut_calls.push((z.clone(), modes, call_line));
            format!("b_{z}")
        };
        let result = self.val(&format!(
            "call i64 @{callee}({})",
            a.iter()
                .map(|x| format!("i64 {x}"))
                .collect::<Vec<_>>()
                .join(",")
        ));
        if !returned.is_empty() {
            self.frame.temporary.insert(result.clone(), returned);
        }
        for (cell, (op, k, b)) in resets {
            let val = self.rt("deref", &[&cell]);
            if op == "var" {
                self.save(&k, &val)
            } else {
                self.rt(&op, &[&k, &b, &val]);
            }
        }
        if let Some(ty) = self.returns.get(&z) {
            let inferred = ty
                .strip_prefix("Option<")
                .and_then(|v| v.strip_suffix('>'))
                .unwrap_or(ty);
            self.types.insert(result.clone(), inferred.to_owned());
        }
        Ok(result)
    }
    fn expr(&mut self, min: u8) -> R<String> {
        self.expression(min, false)
    }
    fn expression(&mut self, min: u8, negated: bool) -> R<String> {
        let begin = self.i;
        let mut z = self.take()?;
        if z.as_bytes()[0].is_ascii_digit() {
            z = z.replace('_', "")
        }
        while !self.vars.contains(&z)
            && self.prefixes.contains(&z)
            && !(z == "http" && self.at(1) != "HostLookup")
            && self.eat(".")
        {
            z += ".";
            z += &self.take()?;
        }
        if !self.vars.contains(&z) {
            if let Some(key) = self.aliases.get(&z) {
                z = key.clone();
            }
            let local = format!("{}.{z}", self.scope);
            if self.at(0) == "." {
                if let Some(target) = self.aliases.get(&format!("{local}.{}", self.at(1))) {
                    z = target.clone();
                    self.i += 2;
                }
            }
            if let Some(c) = self.aliases.get(&local) {
                z = c.clone()
            } else if self.at(0) == "." {
                let mut full = z.clone();
                let mut off = 0;
                let mut found = None;
                while self.at(off) == "." {
                    full += ".";
                    full += self.at(off + 1);
                    off += 2;
                    if let Some(c) = self.aliases.get(&full) {
                        found = Some((c.clone(), off));
                    }
                }
                if let Some((k, n)) = found {
                    z = k;
                    self.i += n;
                }
            }
        }
        if z == "http" && self.at(0) == "." && matches!(self.at(1), "FetchError" | "FetchBody") {
            self.i += 1;
            z.push('.');
            z += &self.take()?;
        }
        if self.enums.contains(&z) && self.eat(".") {
            z.push('.');
            z += &self.take()?;
        }
        let mut x = match z.as_str() {
            _ if z
                .rsplit_once('.')
                .is_some_and(|(tag, _)| self.enums.contains(tag))
                && self.at(0) != "(" =>
            {
                if let Some((owner, variant)) = z.rsplit_once('.') {
                    self.check_variant(owner, variant)?;
                }
                let tag = self.lit(&z);
                if self.payloads.contains(&z) && self.eat("{") {
                    let o = self.rt("obj", &[]);
                    self.put(&o, "@tag", &tag);
                    while !self.eat("}") {
                        let k = self.take()?;
                        let v = if self.eat(":") {
                            self.expr(0)?
                        } else {
                            self.load(&k)
                        };
                        self.put(&o, &k, &v);
                        self.eat(",");
                    }
                    o
                } else {
                    tag
                }
            }
            "-" => {
                let a = self.expression(9, true)?;
                self.rt("neg", &[&a])
            }
            _ if z.as_bytes()[0].is_ascii_digit()
                && !z.starts_with("0x")
                && (z.contains(['.', 'e', 'E']) || z.ends_with("f32") || z.ends_with("f64")) =>
            {
                let d = z
                    .trim_end_matches("f64")
                    .trim_end_matches("f32")
                    .parse::<f64>()
                    .map_err(|_| "float")?;
                self.rt("float", &[&d.to_bits().to_string()])
            }

            "{" => {
                self.i -= 1;
                self.value_block()?
            }
            "loop" if self.at(0) == "(" => self.recur_loop(true)?,
            "loop" if self.at(0) == "{" => {
                let top = self.id();
                let end = self.id();
                self.jump(&top);
                self.label(&top);
                self.begin_iter(top, end.clone(), None, false);
                self.loop_body()?;
                let result = self.end_iter()?;
                if !self.vars.contains(&end) {
                    return Err("loop needs a result".into());
                }
                self.branch_result(&end, result)
            }
            "fork" if self.at(0) == "{" => {
                if self.wasm {
                    return Err("fork needs the native runtime".into());
                }
                let index = self.closures.len();
                let env = self.captured_block(vec![], vec![], None, false)?;
                let name = &self.closures[index];
                let value = self.val(&format!("call i64 @bc_spawn(ptr @b_{name}, i64 {env})"));
                self.check();
                value
            }
            "ref" if matches!(self.at(0), "|" | "||") => {
                let nullary = self.take()? == "||";
                self.closure(nullary, true)?
            }
            "|" | "||" => self.closure(z == "||", false)?,
            _ if self.types.get(&z).is_some_and(|ty| ty.starts_with('|')) && self.eat("(") => {
                self.call_closure(&z)?
            }
            _ if self.services.contains_key(&z) => self.service_call(&z)?,
            _ if z
                .rsplit_once('.')
                .is_some_and(|(tag, _)| self.enums.contains(tag))
                && !self.methods.contains_key(&z)
                && self.eat("(") =>
            {
                let args = self.args()?;
                let tag = self.lit(&z);
                let obj = self.rt("obj", &[]);
                self.put(&obj, "@tag", &tag);
                for (i, arg) in args.iter().enumerate() {
                    self.put(&obj, &i.to_string(), arg);
                }
                obj
            }
            "try" if self.at(0) == "{" => {
                let name = self.id();
                self.try_block(false, Some(name.clone()))?;
                self.load(&name)
            }
            "scope" if self.at(0) == "{" => {
                let mark = self.rt("scope_mark", &[]);
                let v = self.value_block()?;
                self.rt("scope_drain", &[&mark]);
                v
            }
            "provide" if self.at(0) == "{" => {
                let saved = self.provide()?;
                let result = self.value_block()?;
                self.restore_env(saved);
                result
            }
            "move" => {
                let v = self.expr(10)?;
                self.use_place(&v, true)?;
                v
            }
            "mut" => self.expr(10)?,
            "try" => {
                self.frame.try_depth += 1;
                let v = self.expr(10)?;
                self.frame.try_depth -= 1;
                let e = self.rt("catch", &[]);
                let cond = self.val(&format!("icmp eq i64 {e}, 0"));
                let value = self.val(&format!("select i1 {cond}, i64 {v}, i64 {e}"));
                let obj = self.rt("obj", &[]);
                let good = self.lit("Ok");
                let bad = self.lit("Err");
                let tag = self.val(&format!("select i1 {cond}, i64 {good}, i64 {bad}"));
                self.put(&obj, "@tag", &tag);
                self.put(&obj, "0", &value);
                obj
            }
            "~" => {
                let start = self.i;
                let v = self.expr(10)?;
                let ty = match self.scalar(start) {
                    Some(Value::Typed(ty)) => Some(ty),
                    _ => self.types.get(&v).and_then(|ty| Scalar::parse(ty)),
                };
                let (signed, width) = match ty {
                    Some(Scalar::Int(signed, width)) => (signed, width),
                    _ => (false, 64),
                };
                let result = self.rt(
                    "complement",
                    &[&v, &width.to_string(), if signed { "1" } else { "0" }],
                );
                self.types.insert(
                    result.clone(),
                    format!("{}{width}", if signed { "i" } else { "u" }),
                );
                result
            }
            "!" => {
                let start = self.i;
                let v = self.expr(10)?;
                self.expect_scalar(start, &v, Some(Scalar::Bool))?;
                let result = self.cmp("eq", &v, "0");
                self.types.insert(result.clone(), "bool".into());
                result
            }
            "false" => "0".into(),
            "true" => "1".into(),
            "(" if self.eat(")") => "0".into(),
            "(" => {
                let mut e = self.expr(0)?;
                if self.eat(",") {
                    let tuple = self.rt("list", &[]);
                    self.rt("push", &[&tuple, &e]);
                    while self.at(0) != ")" {
                        let item = self.expr(0)?;
                        self.rt("push", &[&tuple, &item]);
                        if !self.eat(",") {
                            break;
                        }
                    }
                    e = tuple;
                }
                self.need(")")?;
                e
            }
            "http" if self.at(1) == "method_name" => {
                self.i += 2;
                self.need("(")?;
                let arg = self.expr(0)?;
                self.need(")")?;
                self.rt("upper", &[&arg])
            }
            "http" if self.at(1) == "Method" => {
                self.need(".")?;
                self.need("Method")?;
                self.need(".")?;
                let method = self.take()?;
                self.lit(&method)
            }
            "http" if matches!(self.at(1), "FetchRequest" | "FetchReply") => {
                self.i += 2;
                self.need("{")?;
                let id = self.rt("obj", &[]);
                while !self.eat("}") {
                    let k = self.take()?;
                    let v = if self.eat(":") {
                        self.expr(0)?
                    } else {
                        self.var(&k)
                    };
                    self.put(&id, &k, &v);
                    self.eat(",");
                }
                id
            }
            "Option" | "." => {
                if z == "Option" {
                    self.need(".")?;
                }
                let k = self.take()?;
                match k.as_str() {
                    "None" => "-1".into(),
                    "Some" if self.eat("{") => {
                        self.need("value")?;
                        let v = if self.eat(":") {
                            self.expr(0)?
                        } else {
                            self.var("value")
                        };
                        self.eat(",");
                        self.need("}")?;
                        self.wrap_some(&v)
                    }
                    "Some" => {
                        let v = if self.eat("(") {
                            let inner = self.expr(0)?;
                            self.eat(",");
                            self.need(")")?;
                            inner
                        } else {
                            self.expr(10)?
                        };
                        self.wrap_some(&v)
                    }
                    _ if self.at(0) == "{"
                        && (matches!(self.at(2), ":" | ",")
                            || self.at(2) == "}" && self.vars.contains(self.at(1))) =>
                    {
                        self.i += 1;
                        let o = self.rt("obj", &[]);
                        let tag = self.lit(&k);
                        self.put(&o, "@tag", &tag);
                        while !self.eat("}") {
                            let key = self.take()?;
                            let v = if self.eat(":") {
                                self.expr(0)?
                            } else {
                                self.var(&key)
                            };
                            self.put(&o, &key, &v);
                            self.eat(",");
                        }
                        o
                    }
                    _ if self.eat("(") => {
                        let args = self.args()?;
                        let o = self.rt("obj", &[]);
                        let tag = self.lit(&k);
                        self.put(&o, "@tag", &tag);
                        for (i, v) in args.iter().enumerate() {
                            self.put(&o, &i.to_string(), v);
                        }
                        o
                    }
                    "Less" | "Greater" | "Equal" => self.lit(&format!("Ordering.{k}")),
                    _ => self.lit(&k),
                }
            }
            "[" if self.at(1) == ":" => {
                let obj = self.rt("obj", &[]);
                while !self.eat("]") {
                    let k = self.expr(0)?;
                    self.need(":")?;
                    let v = self.expr(0)?;
                    self.rt("set", &[&obj, &k, &v]);
                    if !self.eat(",") {
                        self.need("]")?;
                        break;
                    }
                }
                obj
            }
            "[" => {
                let element = self.frame.element.take();
                let a = self.rt("list", &[]);
                let mut position = 0;
                while !self.eat("]") {
                    let comp = comprehension(self.t[self.i..].iter().map(|t| t.0.as_str()));
                    if let Some(offset) = comp {
                        let start = self.i;
                        self.i += offset + 1;
                        let k = self.take()?;
                        self.need("in")?;
                        let it = self.expr(0)?;
                        self.need("]")?;
                        let end = self.i;
                        self.i = start;
                        self.scoped(|p| {
                            p.bind_local(&k);
                            p.iter(&k, &it);
                            let v = p.expr(0)?;
                            p.expect_type(start, &v, element.as_ref())?;
                            p.need("for")?;
                            p.rt("push", &[&a, &v]);
                            p.end_iter()?;
                            Ok(())
                        })?;
                        self.i = end;
                        break;
                    }
                    let start = self.i;
                    let v = self.expr(0)?;
                    self.expect_type(start, &v, element.as_ref())?;
                    if self.eat(";") {
                        let n = self.expr(0)?;
                        self.need("]")?;
                        if v != "0" {
                            return Ok(self.rt("repeat", &[&v, &n]));
                        }
                        return Ok(self.rt("bytes", &[&n]));
                    }
                    if self.t[start].0 != "move" {
                        self.track_member(&a, format!("[{position}]"), &v);
                    }
                    position += 1;
                    self.rt("push", &[&a, &v]);
                    if !self.eat(",") {
                        self.need("]")?;
                        break;
                    }
                }
                a
            }
            "if" => {
                let mark = self.mark();
                let c = self.condition()?;
                let before = self.frame.moved.clone();
                let prior_aliases = self.frame.origins.clone();
                let y = self.id();
                let n = self.id();
                let end = self.id();
                self.branch(&c, &y, &n);
                self.label(&y);
                let v = self.value_block()?;
                let yes = self.frame.block_value.take();
                let mut sources = self.sources(&v);
                self.save(&end, &v);
                self.jump(&end);
                self.label(&n);
                let then_moves = std::mem::replace(&mut self.frame.moved, before);
                let then_aliases = std::mem::replace(&mut self.frame.origins, prior_aliases);
                self.end_scope(mark);
                self.need("else")?;
                let (v, no) = if self.at(0) == "if" {
                    let start = self.i;
                    let v = self.expr(0)?;
                    let fact = self.fact(start, &v);
                    (v, fact)
                } else {
                    let v = self.value_block()?;
                    (v, self.frame.block_value.take())
                };
                let result = Value::join(yes, no)?;
                sources.extend(self.sources(&v));
                if !sources.is_empty() {
                    self.frame.origins.insert(end.clone(), sources);
                }
                self.save(&end, &v);
                self.jump(&end);
                self.join_moves(then_moves);
                borrow::merge(&mut self.frame.origins, then_aliases);
                self.label(&end);
                self.branch_result(&end, result)
            }
            "match" => {
                let v = self.expr(0)?;
                self.need("{")?;
                let end = self.id();
                let mut result = None;
                let before = self.frame.moved.clone();
                let mut merged = Vec::new();
                let mut sources = vec![];
                let prior_aliases = self.frame.origins.clone();
                let mut aliases = borrow::Origins::new();
                while !self.eat("}") {
                    let mark = self.mark();
                    let c = self.arm(&v)?;
                    self.need("=>")?;
                    let y = self.id();
                    let n = self.id();
                    self.branch(&c, &y, &n);
                    self.label(&y);
                    let e = if self.at(0) == "{" {
                        let e = self.value_block()?;
                        result = Value::join(result, self.frame.block_value.take())?;
                        e
                    } else if matches!(self.at(0), "break" | "continue" | "return" | "fail") {
                        self.scoped(|p| p.stmt(false))?;
                        "0".into()
                    } else {
                        let start = self.i;
                        let e = self.expr(0)?;
                        result = Value::join(result, self.fact(start, &e))?;
                        e
                    };
                    sources.extend(self.sources(&e));
                    self.save(&end, &e);
                    self.jump(&end);
                    self.label(&n);
                    self.end_scope(mark);
                    merged.append(&mut self.frame.moved);
                    self.frame.moved = before.clone();
                    borrow::merge(
                        &mut aliases,
                        std::mem::replace(&mut self.frame.origins, prior_aliases.clone()),
                    );
                    self.eat(",");
                }
                let message = self.lit(&format!(
                    "non-exhaustive match in {} at line {}",
                    self.scope,
                    self.t[self.i - 1].1
                ));
                self.rt("fatal", &[&message]);
                self.emit("unreachable");
                self.label(&end);
                self.frame.moved.clear();
                self.join_moves(merged);
                self.frame.origins = aliases;
                if !sources.is_empty() {
                    self.frame.origins.insert(end.clone(), sources);
                }
                self.branch_result(&end, result)
            }
            _ if z.starts_with('"') => self.quote(&z)?,
            _ if z.starts_with('\'') => {
                let inner = &z[1..z.len() - 1];
                let ch = if inner.len() == 1 {
                    inner.to_string()
                } else if inner == "\\'" {
                    "'".into()
                } else {
                    decode_segment(inner)?
                };
                if ch.len() != 1 {
                    return Err("expected byte literal".into());
                }
                ch.as_bytes()[0].to_string()
            }
            _ if z.as_bytes()[0].is_ascii_digit() => {
                let (n, kind) = semantics::integer(&z)?;
                if let Some(ty) = kind {
                    ty.check(Some(Value::literal(if negated {
                        -(n as i128)
                    } else {
                        n as i128
                    })))?;
                }
                if n > i64::MAX as u64 {
                    self.rt("uint", &[&n.to_string()])
                } else {
                    n.to_string()
                }
            }
            "c" if self.at(0).starts_with('"') => {
                let t = self.take()?;
                let s = self.quote(&t)?;
                self.rt("std.ffi.CStr.from_str", &[&s])
            }
            "b" if self.at(0).starts_with('"') => {
                let literal = self.take()?;
                let text = self.lit(&decode_segment(&literal[1..literal.len() - 1])?);
                self.rt("std.bytes.of_str", &[&text])
            }
            _ if matches!(
                z.as_str(),
                "std" | "Vec" | "Map" | "Set" | "tar" | "tls" | "http" | "xml" | "cli" | "zip"
            ) && (z != "cli" || (self.at(0) == "." && self.at(1) == "parse_as"))
                && !self.vars.contains(&z)
                && self.at(0) != "{" =>
            {
                let mut k = z;
                while self.eat(".") {
                    k += ".";
                    k += &self.take()?
                }

                if let Some((service, _)) = k.rsplit_once('.') {
                    if matches!(
                        service,
                        "std.sys.Fs"
                            | "std.sys.Env"
                            | "std.sys.Stdio"
                            | "std.sys.Poll"
                            | "std.sys.Random"
                            | "std.sys.Net"
                            | "std.sys.Clock"
                            | "std.sys.Time"
                            | "std.sys.Process"
                            | "std.sys.ProcSys"
                    ) {
                        self.require_service(service)?;
                    }
                }
                if k == "Vec.filled" && self.at(0) == "(" {
                    k = "filled".into();
                }
                if k == "std.sync.Channel.unbounded" {
                    self.skip("<", ">")?;
                }
                if k == "std.sync.Shared.with_mutex" {
                    return self.with_mutex();
                }
                if k == "std.sync.Shared.new_mutex" {
                    self.skip("<", ">")?;
                    k = if self.wasm { "ref" } else { "new_mutex" }.into();
                }
                if (k == "std.tasks.Task.join" || k.starts_with("std.hot.")) && self.at(0) == "<" {
                    self.skip("<", ">")?;
                }
                if k == "std.buf.new" && self.at(0) == "<" && self.at(1) == "u8" {
                    self.skip("<", ">")?;
                    k = "std.bytes.Bytes.new".into();
                }
                if k.starts_with("std.buf.") && self.at(0) == "<" {
                    let bytes = self.at(1) == "u8";
                    self.skip("<", ">")?;
                    k = match k.as_str() {
                        "std.buf.copy_within" => "copy_within",
                        "std.buf.reserve" => "reserve",
                        "std.buf.truncate" => "truncate",
                        "std.buf.new" => "Vec.new",
                        "std.buf.one" => "singleton",
                        "std.buf.filled" if bytes => "Vec.filled",
                        "std.buf.filled" => "filled",
                        _ => return Err(format!("unsupported buffer operation {k}")),
                    }
                    .into();
                }
                if k.starts_with("std.Vec.")
                    || k.starts_with("std.Map.")
                    || k.starts_with("std.Set.")
                {
                    k = k[4..].to_owned();
                }
                if matches!(
                    k.as_str(),
                    "Vec.with_capacity"
                        | "Vec.new"
                        | "Map.new"
                        | "Set.new"
                        | "Vec.filled"
                        | "std.slice.new"
                ) && self.at(0) == "<"
                {
                    if matches!(k.as_str(), "Vec.with_capacity" | "Vec.new") && self.at(1) == "u8" {
                        k = "std.bytes.Bytes.new".into();
                    }
                    if matches!(k.as_str(), "Vec.filled" | "std.slice.new") {
                        k = if self.at(1) == "u8" {
                            "Vec.filled"
                        } else {
                            "filled"
                        }
                        .into();
                    }
                    self.skip("<", ">")?;
                }
                let mut schema = None;
                if matches!(
                    k.as_str(),
                    "std.json.decode"
                        | "std.json.encode"
                        | "std.json.decode_bytes"
                        | "cli.parse_as"
                ) && self.at(0) == "<"
                {
                    let start = self.i + 1;
                    self.skip("<", ">")?;
                    let ty = self.t[start..self.i - 1]
                        .iter()
                        .map(|x| x.0.as_str())
                        .collect::<String>();
                    if k == "cli.parse_as" {
                        let data = self.cli_schema(&ty)?.to_string();
                        schema = Some(self.lit(&data));
                    } else if ty == "std.json.Value" && k == "std.json.decode" {
                        k = "parse_json".into()
                    } else if k == "std.json.decode_bytes" {
                        if ty != "std.json.Value" {
                            return Err("unsupported bytes schema".into());
                        }
                        k = "parse_bytes".into();
                    } else if ty != "Vec<str>" {
                        let data = self.schema(&ty, 0)?.to_string();
                        schema = Some(self.lit(&data));
                        k = if k.ends_with("decode") {
                            "read_record"
                        } else {
                            "write_record"
                        }
                        .into();
                    }
                }
                if matches!(
                    k.as_str(),
                    "zip.Entry"
                        | "zip.Options"
                        | "std.text.Pair"
                        | "std.sys.Command"
                        | "xml.Options"
                        | "std.os.Timespec"
                        | "std.sync.ChannelClosed"
                        | "std.sys.Stream.File"
                        | "std.sys.Token"
                        | "std.sys.PollEvent"
                        | "std.sys.PipePair"
                        | "std.sys.SpawnStatus"
                        | "std.compress.gzip.GzipOptions"
                        | "std.sys.SigSet"
                        | "std.sys.SpawnActions"
                        | "std.sys.SpawnAttrs"
                        | "std.sys.SpawnPid"
                        | "std.os.Errno"
                        | "std.sys.IoError"
                        | "std.sys.CopyOptions"
                        | "std.Malformed"
                ) && self.eat("{")
                {
                    let id = self.rt("obj", &[]);
                    while !self.eat("}") {
                        let name = self.take()?;
                        let value = if !self.eat(":") {
                            self.var(&name)
                        } else if name == "words"
                            && self.at(0) == "["
                            && self.at(1) == "0"
                            && self.at(2) == ";"
                        {
                            self.i += 3;
                            let n = self.expr(0)?;
                            self.need("]")?;
                            self.rt("repeat", &["0", &n])
                        } else {
                            self.expr(0)?
                        };
                        self.put(&id, &name, &value);
                        self.eat(",");
                    }
                    id
                } else if k == "std.Option.None" {
                    if self.at(0) == "{" && self.at(1) == "}" {
                        self.i += 2;
                    }
                    "-1".into()
                } else if k == "std.Option.Some" && self.eat("{") {
                    self.need("value")?;
                    self.need(":")?;
                    let v = self.expr(0)?;
                    self.need("}")?;
                    self.wrap_some(&v)
                } else if let Some(name) = k.strip_prefix("std.Ordering.") {
                    self.lit(&format!("Ordering.{name}"))
                } else if matches!(
                    k.as_str(),
                    "std.f64.NAN" | "std.f64.INFINITY" | "std.f64.NEG_INFINITY"
                ) {
                    let value = match k.as_str() {
                        "std.f64.NAN" => f64::NAN,
                        "std.f64.INFINITY" => f64::INFINITY,
                        _ => f64::NEG_INFINITY,
                    };
                    self.rt("float", &[&value.to_bits().to_string()])
                } else if k == "std.f64.NAN.to_bits" {
                    self.need("(")?;
                    self.need(")")?;
                    self.rt("uint", &[&f64::NAN.to_bits().to_string()])
                } else if k == "std.i64.MAX" {
                    i64::MAX.to_string()
                } else if k == "std.i64.MIN" {
                    let n = self.rt("uint", &["9223372036854775808"]);
                    self.rt("neg", &[&n])
                } else if k == "std.u64.MAX" {
                    self.rt("uint", &[&u64::MAX.to_string()])
                } else if k == "std.u32.MAX" {
                    u32::MAX.to_string()
                } else if k == "std.u32.MAX.to_u64" {
                    self.need("(")?;
                    self.need(")")?;
                    u32::MAX.to_string()
                } else if k == "std.i64.MAX.to_u64" {
                    self.need("(")?;
                    self.need(")")?;
                    i64::MAX.to_string()
                } else if k.starts_with("std.compress.gzip.GzipError.") {
                    self.lit(k.rsplit('.').next().unwrap())
                } else if k == "tar.BLOCK_SIZE" {
                    "512".into()
                } else if k == "std.enc.HEX_VALUES" {
                    self.rt("std.enc.HEX_VALUES", &[])
                } else if k == "zip.Error.CrcMismatch" {
                    self.lit("zip.Error.CrcMismatch")
                } else if k == "std.sys.COPY_CHUNK" {
                    "65536".into()
                } else if k == "std.os.ENOSYS.to_u32" {
                    self.need("(")?;
                    self.need(")")?;
                    self.rt("std.os.ENOSYS", &[])
                } else if matches!(
                    k.as_str(),
                    "std.sys.Signal.Int"
                        | "std.sys.Signal.Term"
                        | "std.sys.WhichMode.BinaryOnly"
                        | "std.sys.Stream.Capture"
                        | "std.sys.Exit.Unknown"
                ) {
                    self.lit(&k)
                } else if matches!(
                    k.as_str(),
                    "std.os.ENOTSUP"
                        | "std.os.EINVAL"
                        | "std.os.EAGAIN"
                        | "std.os.EIO"
                        | "std.os.ECHILD"
                        | "std.os.EINTR"
                        | "std.os.O_RDONLY"
                        | "std.os.O_CLOEXEC"
                        | "std.sys.WNOHANG"
                        | "std.sys.READABLE"
                        | "std.sys.WRITABLE"
                ) {
                    self.rt(&k, &[])
                } else if k == "std.json.Number" && self.eat("{") {
                    self.need("text")?;
                    self.need(":")?;
                    let v = self.expr(0)?;
                    self.eat(",");
                    self.need("}")?;
                    self.rt("parse_json", &[&v])
                } else if matches!(k.as_str(), "std.json.Value.Str" | "std.json.Value.Number")
                    && self.eat("{")
                {
                    self.need("value")?;
                    self.need(":")?;
                    let v = self.expr(0)?;
                    self.eat(",");
                    self.need("}")?;
                    v
                } else if k == "std.json.Value.Null" {
                    "-1".into()
                } else if k == "std.sys.IoKind.Other" && self.eat("{") {
                    self.need("code")?;
                    let v = if self.eat(":") {
                        self.expr(0)?
                    } else {
                        self.var("code")
                    };
                    self.need("}")?;
                    let obj = self.rt("obj", &[]);
                    self.put(&obj, "code", &v);
                    obj
                } else if k.starts_with("std.sys.OpenHow.")
                    || k.starts_with("std.sys.IoKind.")
                    || matches!(k.as_str(), "std.enc.Base64.Standard" | "tls.HashAlg.Sha256")
                {
                    self.lit(k.rsplit('.').next().unwrap())
                } else if matches!(
                    k.as_str(),
                    "std.os.O_WRONLY"
                        | "std.os.O_CREAT"
                        | "std.os.O_EXCL"
                        | "std.os.AT_SYMLINK_NOFOLLOW"
                        | "std.os.AT_FDCWD"
                        | "std.sys.BATCH_GUARD_BITS"
                        | "std.sys.SIG_BLOCK"
                        | "std.sys.SIG_SETMASK"
                ) {
                    self.rt(&k, &[])
                } else if let Some(kind) = k.strip_prefix("std.sys.FileKind.") {
                    self.lit(kind)
                } else if matches!(k.as_str(), "std.f64.PI" | "std.f64.TAU") {
                    let d = match k.as_str() {
                        "std.f64.PI" => std::f64::consts::PI,
                        _ => std::f64::consts::TAU,
                    };
                    self.rt("float", &[&d.to_bits().to_string()])
                } else {
                    self.need("(")?;
                    let mut a = self.args()?;
                    if k == "std.json.encode" && a.len() == 1 {
                        if let Some(ty) = self.types.get(&a[0]).cloned() {
                            let key = self
                                .aliases
                                .get(&format!("{}.{ty}", self.scope))
                                .or_else(|| self.aliases.get(&ty))
                                .unwrap_or(&ty);
                            if self.records.contains_key(key) {
                                let data = self.schema(&ty, 0)?.to_string();
                                schema = Some(self.lit(&data));
                                k = "write_record".into();
                            }
                        }
                    }
                    if matches!(
                        k.as_str(),
                        "std.hot.try_with_box" | "std.hot.try_with_box_mut"
                    ) && a.len() == 2
                    {
                        let value = self.rt("std.hot.try_box_take", &[&a[0]]);
                        let absent = self.cmp("eq", &value, "-1");
                        let invoke = self.id();
                        let end = self.id();
                        self.save(&end, "-1");
                        self.branch(&absent, &end, &invoke);
                        self.label(&invoke);
                        let tag = self.rt("index", &[&a[1], "0"]);
                        let env = &a[1];
                        let result = self.val(&format!(
                            "call i64 @apply(i64 {tag}, i64 {env}, i64 {value})"
                        ));
                        self.rt("std.hot.try_box_put", &[&a[0], &value]);
                        let wrapped = self.rt("some", &[&result]);
                        self.save(&end, &wrapped);
                        self.jump(&end);
                        self.label(&end);
                        self.load(&end)
                    } else if k.starts_with("tls.")
                        || k == "tar.write_header_into"
                        || k == "http.format_request_head"
                        || k == "std.sys.Poll.register"
                        || k.starts_with("std.sys.ProcSys.")
                            && !matches!(
                                k.as_str(),
                                "std.sys.ProcSys.sigmask" | "std.sys.ProcSys.sigpending"
                            )
                    {
                        if !known(&k) {
                            return Err(format!("unsupported primitive {k}"));
                        }
                        let pack = self.rt("list", &[]);
                        for arg in a {
                            self.rt("push", &[&pack, &arg]);
                        }
                        self.rt(&k, &[&pack])
                    } else {
                        if let Some(s) = schema {
                            a.push(s)
                        }
                        if k == "std.json.put_f64" && a.len() == 3 {
                            let n = self.rt("format_float", &[&a[0], &a[2]]);
                            let (_, var, _) = self.store.get(&a[1]).ok_or("float offset")?.clone();
                            self.save(&var, &n);
                            return Ok(n);
                        }
                        if k == "copy_within" && a.len() == 4 {
                            let range = self.rt("bounds", &[&a[2], &a[3]]);
                            a.truncate(2);
                            a.push(range);
                        }
                        if matches!(k.as_str(), "std.bytes.find_byte2" | "std.bytes.find_byte3")
                            && a.len() >= 5
                        {
                            let span = self.rt("bounds", &[&a[1], &a[2]]);
                            let options = self.rt("list", &[]);
                            for v in &a[3..] {
                                self.rt("push", &[&options, v]);
                            }
                            a.truncate(1);
                            a.push(span);
                            a.push(options);
                        }
                        if k == "Vec.with_capacity_u8" {
                            k = "std.bytes.Bytes.new".into();
                        }
                        if k == "std.bytes.find_byte" {
                            k = "std.text.find_byte_in".into();
                        }
                        if matches!(k.as_str(), "std.text.find_byte_in" | "std.bytes.find")
                            && a.len() == 4
                        {
                            let tail = a.pop().unwrap();
                            let end = a.pop().unwrap();
                            let start = a.pop().unwrap();
                            let range = self.rt("bounds", &[&start, &end]);
                            a.push(range);
                            a.push(tail);
                        }

                        if k == "std.compress.gzip.GzipDecoder.push_bounded"
                            && a.len() == 4
                            && a[2] == "0"
                        {
                            a.remove(2);
                        }
                        if k == "std.sys.Fs.read_at" && a.len() == 4 {
                            let range = self.rt("bounds", &[&a[1], &a[2]]);
                            a.splice(1..3, [range]);
                        }
                        if k == "std.os.temp_name" && a.len() == 4 {
                            let stamp = self.rt("bounds", &[&a[2], &a[3]]);
                            a.truncate(2);
                            a.push(stamp);
                        }
                        if a.len() > 3 || !known(&k) {
                            return Err(format!("unsupported primitive {k}/{}", a.len()));
                        }
                        let result = if k == "std.json.skip_value" && a.len() == 2 {
                            let end = self.rt(&k, &[&a[0], &a[1]]);
                            let (_, key, _) = self.store.get(&a[1]).ok_or("JSON offset")?.clone();
                            self.save(&key, &end);
                            end
                        } else if k == "std.json.get_str" && a.len() == 2 {
                            let (_, key, _) = self.store.get(&a[1]).ok_or("JSON offset")?.clone();
                            let pair = self.rt(&k, &[&a[0], &a[1]]);
                            let end = self.field(&pair, "end");
                            let result = self.field(&pair, "value");
                            self.save(&key, &end);
                            result
                        } else if k == "std.sys.Env.var" && !self.direct_env && a.len() == 1 {
                            let id = self.rt("env_id", &[]);
                            self.val(&format!("call i64 @bc_lookup(i64 {id},i64 {})", a[0]))
                        } else {
                            self.rt(&k, &a.iter().map(String::as_str).collect::<Vec<_>>())
                        };
                        if k.starts_with("zip.Archive.") {
                            self.types.insert(result.clone(), "zip.Archive".into());
                        }
                        if k == "xml.Scanner.with_options" {
                            self.types.insert(result.clone(), "xml.Scanner".into());
                        }
                        if k == "tar.Reader.with_options" {
                            self.types.insert(result.clone(), "tar.Reader".into());
                        }
                        result
                    }
                }
            }
            _ if (!self.vars.contains(&z) || self.t[self.i - 1].1 == self.t[self.i].1)
                && self.eat("(") =>
            {
                self.user_call(z, None)?
            }
            _ if z
                .rsplit('.')
                .next()
                .unwrap()
                .starts_with(|c: char| c.is_ascii_uppercase())
                && self.at(0) == "{"
                && !self.constants.contains(&z) =>
            {
                self.need("{")?;
                self.calls.push((z.clone(), 0));
                let mut id = self.val(&format!("call i64 @b_{z}()"));
                let mut assigned = Vec::new();
                self.types.insert(id.clone(), z.clone());
                while !self.eat("}") {
                    if self.eat("..") {
                        let base = self.expr(0)?;
                        id = self.rt("clone", &[&base]);
                        self.types.insert(id.clone(), z.clone());
                        self.eat(",");
                        self.need("}")?;
                        break;
                    }
                    let line = self.t[self.i].1;
                    let k = self.take()?;
                    if assigned.iter().any(|(key, _)| key == &k) {
                        return Err(format!("duplicate field {z}.{k}"));
                    }
                    let explicit = self.eat(":");
                    let start = if explicit { self.i } else { self.i - 1 };
                    let wide = explicit
                        && self.at(0) == "["
                        && self.at(1) == "0"
                        && self.at(2) == ";"
                        && self.records.get(&z).is_some_and(|fields| {
                            fields.windows(4).any(|w| {
                                w[0].0 == k && w[1].0 == ":" && w[2].0 == "[" && w[3].0 != "u8"
                            })
                        });
                    let v = if wide {
                        self.i += 3;
                        let n = self.expr(0)?;
                        self.need("]")?;
                        self.rt("repeat", &["0", &n])
                    } else if explicit {
                        self.expr(0)?
                    } else if self.vars.contains(&k) || self.constants.contains(&k) {
                        self.var(&k)
                    } else {
                        return Err(format!("unknown variable {k}"));
                    };
                    self.initializers.push(semantics::Initializer {
                        record: z.clone(),
                        field: k.clone(),
                        line,
                        actual: self.fact(start, &v),
                    });
                    if self.t[start].0 != "move" {
                        self.track_member(&id, k.clone(), &v);
                    }
                    assigned.push((k, v));
                    if !self.eat(",") && self.t[self.i].1 == self.t[self.i - 1].1 {
                        self.need("}")?;
                        break;
                    }
                }
                for (k, v) in assigned {
                    self.put(&id, &k, &v);
                }
                id
            }
            _ if self.vars.contains(&z) || self.constants.contains(&z) => self.var(&z),
            _ => return Err(format!("unknown variable {z}")),
        };
        loop {
            if self.t[begin].0 != "move" && !matches!(self.at(0), "." | "[") {
                self.use_place(&x, false)?;
            }
            if self.eat("?") {
                self.check();
                continue;
            }
            if self.at(0) == "[" && self.t[self.i].1 > self.t[self.i - 1].1 {
                break;
            }
            if self.eat("[") {
                let idx = if self.at(0) == ".." {
                    "0".to_string()
                } else {
                    self.expr(2)?
                };
                if self.eat("..") {
                    let n = self.expr(0)?;
                    x = self.rt("slice", &[&x, &idx, &n]);
                } else {
                    let v = self.rt("index", &[&x, &idx]);
                    self.store.insert(v.clone(), ("assign".into(), x, idx));
                    x = v
                }
                self.need("]")?;
                continue;
            }
            if self.at(0) == "."
                && self.t[self.i].1 > self.t[self.i - 1].1
                && self.at(1).starts_with(|c: char| c.is_ascii_uppercase())
            {
                break;
            }
            if self.eat(".") {
                if self.at(1) == "(" {
                    self.use_place(&x, false)?;
                }
                let mut m = self.take()?;
                if self.t[self.i - 1].1 == self.t[self.i].1 && self.eat("(") {
                    if m == "get" && self.eat(")") {
                        x = self.rt("unwrap", &[&x]);
                        continue;
                    }
                    if let Some(ty) = self.types.get(&x) {
                        if ty == "zip.Archive" {
                            m = format!("zip.{m}");
                        }
                        if ty == "xml.Scanner" {
                            m = format!("xml.{m}");
                        }
                        if ty == "tar.Reader" {
                            m = format!("tar_{m}");
                        }
                        let ty = self.aliases.get(ty).unwrap_or(ty);
                        let key = format!("{ty}.{m}");
                        if let Some(&mutable) = self.methods.get(&key) {
                            x = self.user_call(key, Some((x, mutable)))?;
                            continue;
                        }
                    }
                    if !known(&m)
                        && !matches!(
                            m.as_str(),
                            "get"
                                | "sort_by"
                                | "sort_by_key"
                                | "sort_unstable_by"
                                | "keys_view"
                                | "lookup_str"
                                | "view_of"
                                | "view_of_mut"
                                | "view_at"
                                | "view_range"
                                | "push_str_range"
                        )
                    {
                        let suffix = format!(".{m}");
                        let mut candidates = self
                            .methods
                            .iter()
                            .filter(|(k, _)| k.ends_with(&suffix) && k.contains('.'));
                        if let Some((key, &mutable)) = candidates.next() {
                            if candidates.next().is_none() {
                                x = self.user_call(key.clone(), Some((x, mutable)))?;
                                continue;
                            }
                        }
                    }
                    if matches!(m.as_str(), "sort_by" | "sort_unstable_by") && self.at(0) == "|" {
                        self.sort_by(&x, false)?;
                        continue;
                    }
                    if m == "push_str_range" {
                        let a = self.args()?;
                        if a.len() != 3 {
                            return Err("push_str_range".into());
                        }
                        let end = self.rt("+", &[&a[1], &a[2]]);
                        let part = self.rt("slice", &[&a[0], &a[1], &end]);
                        x = self.rt("push_bytes", &[&x, &part]);
                        continue;
                    }
                    if m == "sort_by_key" && self.at(0) == "|" {
                        self.sort_by(&x, true)?;
                        continue;
                    }
                    let view = m == "view_at";
                    if view {
                        m = "at".into();
                    }
                    if m == "to_bits" && self.types.get(&x).is_none_or(|ty| ty != "f32") {
                        m = "to_bits64".into();
                    }
                    match m.as_str() {
                        "slice_u8" => m = "slice".into(),
                        "get" if self.types.get(&x).is_some_and(|ty| ty == "std.json.Value") => {
                            m = "json_lookup".into()
                        }
                        "get" | "lookup_str" => m = "lookup".into(),
                        "push_f64_shortest" => m = "std.text.push_f64_shortest".into(),
                        "values_view" | "values" if self.at(0) == ")" => m = "object_values".into(),
                        "keys" | "keys_view" if self.at(0) == ")" => {
                            m = if self.types.get(&x).is_some_and(|ty| {
                                ty.starts_with("Map<u32,") || ty.starts_with("Map<u64,")
                            }) {
                                "integer_keys"
                            } else {
                                "object_keys"
                            }
                            .into()
                        }
                        "view_range" => m = "slice".into(),
                        _ => {}
                    }
                    let element = self.types.get(&x).and_then(|ty| self.element_type(ty));
                    let mut a = if m == "push" && element.is_some() {
                        let start = self.i;
                        let v = self.expr(0)?;
                        self.expect_type(start, &v, element.as_ref())?;
                        self.eat(",");
                        self.need(")")?;
                        vec![v]
                    } else {
                        self.args()?
                    };
                    if m == "lookup" && self.at(0) == "?" {
                        m = "lookup_required".into();
                    }
                    a.insert(0, x.clone());
                    if matches!(
                        m.as_str(),
                        "leading_zeros" | "trailing_zeros" | "count_ones" | "swap_bytes"
                    ) && a.len() == 1
                    {
                        let width = match self.types.get(&x).map(String::as_str) {
                            Some("u8") => "8",
                            Some("u16") => "16",
                            Some("u32") => "32",
                            _ => "64",
                        };
                        x = self.rt(&m, &[&x, width]);
                        continue;
                    }
                    if matches!(m.as_str(), "wrapping_add" | "wrapping_sub" | "wrapping_mul")
                        && a.len() == 2
                    {
                        let width = match self.types.get(&x).map(String::as_str) {
                            Some("u8") => "8",
                            Some("u16") => "16",
                            Some("u32") => "32",
                            _ => "64",
                        };
                        x = self.rt(&m, &[&x, &a[1], width]);
                        continue;
                    }
                    if m == "push_u64_pad_start" && a.len() == 4 {
                        let spec = self.rt("bounds", &[&a[2], &a[3]]);
                        a.truncate(2);
                        a.push(spec);
                    }
                    if m == "copy_within" && a.len() == 4 {
                        let span = self.rt("bounds", &[&a[2], &a[3]]);
                        x = self.rt("copy_within", &[&a[0], &a[1], &span]);
                        continue;
                    }
                    if !matches!(m.as_str(), "view_of" | "view_of_mut") {
                        if a.len() > 3 || !known(&m) {
                            return Err(format!("unsupported method {m}/{}", a.len()));
                        }
                        x = self.rt(&m, &a.iter().map(String::as_str).collect::<Vec<_>>());
                        if view {
                            self.frame.temporary.insert(x.clone(), self.sources(&a[0]));
                        }
                        if matches!(m.as_str(), "slice_mut" | "slice_u8_mut") {
                            self.frame.temporary.insert(x.clone(), self.sources(&a[0]));
                            self.types.insert(x.clone(), "[u8]".into());
                        }
                        if let Some(ty) = m.strip_prefix("to_") {
                            self.types.insert(x.clone(), ty.into());
                        }
                    }
                } else {
                    x = if let Ok(index) = m.parse::<usize>() {
                        let i = index.to_string();
                        let item = self.rt("index", &[&x, &i]);
                        self.store.insert(item.clone(), ("assign".into(), x, i));
                        item
                    } else if m == "len" {
                        let value = self.rt("length", &[&x]);

                        let field = self.lit("len");
                        self.store.insert(value.clone(), ("set".into(), x, field));
                        value
                    } else {
                        if let Some(Value::Record(name)) =
                            self.types.get(&x).and_then(|ty| self.known_type(ty))
                        {
                            if !self.records[&name]
                                .windows(2)
                                .any(|w| w[0].0 == m && w[1].0 == ":")
                            {
                                return Err(format!("{name}.{m}: unknown field"));
                            }
                        }
                        self.field(&x, &m)
                    }
                }
                continue;
            }
            if matches!(self.at(0), ">" | "<") && self.at(1) == self.at(0) && min <= 6 {
                let op = if self.at(0) == "<" {
                    "shl"
                } else if self
                    .types
                    .get(&x)
                    .is_some_and(|ty| matches!(ty.as_str(), "i64" | "i32" | "i16" | "i8"))
                {
                    "ashr"
                } else {
                    "lshr"
                };
                self.i += 2;
                let y = self.expr(7)?;
                if self.types.get(&x).is_some_and(|ty| ty == "simd") {
                    x = self.rt(&format!("lane.{op}"), &[&x, &y]);
                    continue;
                }
                let raw = self.rt("raw", &[&x]);
                let y = self.rt("raw", &[&y]);
                let shift = self.val(&format!("and i64 {y}, 63"));
                let result = self.val(&format!("{op} i64 {raw}, {shift}"));
                x = self.rt(if op == "ashr" { "signed" } else { "uint" }, &[&result]);
                continue;
            }
            // A leading minus on the next line can begin the tail expression.
            if self.at(0) == "-" && self.t[self.i].1 > self.t[self.i - 1].1 && self.at(1) == "(" {
                break;
            }
            let prec = match self.at(0) {
                ".." => 1,
                "??" => 2,
                "||" => 3,
                "&&" => 4,
                "==" | "!=" | "<" | ">" | "<=" | ">=" | "is" => 5,
                "&" | "^" | "|" => 6,
                "+" | "-" => 7,
                "*" | "/" | "%" => 8,
                _ => break,
            };
            if prec < min {
                break;
            }
            let left = self.fact(begin, &x);
            let op = self.take()?;
            if op == "is" && self.at(0) == "." && self.at(1) == "Null" {
                self.i += 2;
                let empty = self.cmp("eq", &x, "-1");
                let tag = self.lit("Null");
                let variant = self.rt("variant_is", &[&x, &tag]);
                x = self.val(&format!("or i64 {empty}, {variant}"));
                continue;
            }
            if op == "is"
                && self.at(0) == "."
                && matches!(self.at(1), "Err" | "Ok")
                && self.at(2) != "("
            {
                self.i += 1;
                let key = self.take()?;
                let tag = self.lit(&key);
                x = self.rt("variant_is", &[&x, &tag]);
                continue;
            }
            if op == "is" && self.at(0) == "." && self.at(2) == "|" && self.at(3) == "." {
                let mut matches = "0".to_owned();
                loop {
                    self.need(".")?;
                    let key = self.take()?;
                    let tag = self.lit(&key);
                    let yes = self.rt("variant_is", &[&x, &tag]);
                    matches = self.val(&format!("or i64 {matches}, {yes}"));
                    if !self.eat("|") {
                        break;
                    }
                }
                x = matches;
                continue;
            }
            if op == "is" {
                if let Some((tag, off)) = self.enum_prefix() {
                    if self
                        .payloads
                        .contains(&format!("{tag}.{}", self.at(off + 1)))
                    {
                        if self.at(off + 2) == "{" {
                            x = self.arm(&x)?;
                        } else {
                            let variant = self.at(off + 1).to_owned();
                            self.i += off + 2;
                            let actual = self.rt("variant", &[&x]);
                            let expected = self.lit(&format!("{tag}.{variant}"));
                            x = self.rt("eq", &[&actual, &expected]);
                        }
                        continue;
                    }
                }
            }
            if op == "is"
                && self.at(0) == "."
                && matches!(self.at(1), "List" | "Object" | "Bool" | "Number")
                && self.at(2) == "{"
            {
                x = self.json_pattern(&x)?;
                continue;
            }
            if op == "is"
                && self.at(0) == "."
                && self.at(1) == "Str"
                && matches!(self.at(2), "{" | "(")
            {
                let end = if self.at(2) == "(" { ")" } else { "}" };
                self.i += 3;
                let name = self.take()?;
                self.need(end)?;
                if name != ".." {
                    self.save(&name, &x);
                }
                x = self.rt("is_str", &[&x]);
                continue;
            }
            if op == "is"
                && self.at(0) == "."
                && self.at(1) != "Some"
                && (self.at(2) == "("
                    || self.at(2) == "{"
                        && (self.at(3) == ".."
                            || matches!(self.at(4), "," | ":")
                            || self.at(4) == "}" && matches!(self.at(5), "{" | "&&" | "||" | ")")))
            {
                x = self.single_arm(&x)?;
                continue;
            }
            if op == "is" && self.type_name(0) == "std.sys.IoKind.Other" {
                x = self.single_arm(&x)?;
                continue;
            }
            if op == "is" && self.at(0) == "std" && self.at(2) == "Option" {
                self.i += 3;
            }
            if op == "is" && self.at(0) == "Option" && self.at(1) == "." {
                self.i += 1;
            }
            if op == "is" && self.at(1) == "Some" {
                if self.at(2) != "("
                    && !(self.at(2) == "{"
                        && (self.at(3) == ".."
                            || matches!(self.at(4), ":" | ",")
                            || self.at(4) == "}" && matches!(self.at(5), "{" | "&&" | "||" | ")")))
                {
                    self.i += 2;
                    x = self.rt("is_some", &[&x]);
                    continue;
                }
                if self.at(2) == "{" {
                    x = self.single_arm(&x)?;
                    continue;
                }
                self.i += 2;
                self.need("(")?;
                if self.at(0) == "." {
                    let present = self.cmp("ne", &x, "-1");
                    let inner = self.rt("option_inner", &[&x]);
                    let nested = self.single_arm(&inner)?;
                    self.need(")")?;
                    x = self.val(&format!("and i64 {present}, {nested}"));
                    continue;
                }
                if self.at(1) == "." {
                    let val = self.expr(0)?;
                    self.need(")")?;
                    x = self.rt("eq", &[&x, &val]);
                    continue;
                }
                let k = self.take()?;
                self.need(")")?;
                x = self.some_pattern(&x, &k);
                continue;
            }
            if matches!(op.as_str(), "??" | "||" | "&&") {
                let end = self.id();
                let rhs = self.id();
                if op != "??" {
                    Scalar::Bool.check(left)?;
                }
                if op == "??" {
                    let inner = self.rt("option_inner", &[&x]);
                    self.save(&end, &inner);
                } else {
                    self.save(&end, &x);
                }
                if op == "??" {
                    let none = self.cmp("eq", &x, "-1");
                    let error = self.rt("error", &[]);
                    let missing = self.val(&format!("or i64 {none}, {error}"));
                    self.branch(&missing, &rhs, &end)
                } else if op == "||" {
                    self.branch(&x, &end, &rhs)
                } else {
                    self.branch(&x, &rhs, &end)
                }
                self.label(&rhs);
                if op == "??" {
                    self.rt("catch", &[]);
                }
                if self.at(0) == "{" {
                    let v = self.value_block()?;
                    self.save(&end, &v);
                } else if matches!(self.at(0), "break" | "continue" | "return" | "fail") {
                    self.stmt(false)?;
                } else {
                    let start = self.i;
                    let v = self.expr(prec + 1)?;
                    if op != "??" {
                        self.expect_scalar(start, &v, Some(Scalar::Bool))?;
                    }
                    self.save(&end, &v);
                }
                self.jump(&end);
                self.label(&end);
                x = self.load(&end);
                if op != "??" {
                    self.types.insert(x.clone(), "bool".into());
                }
                continue;
            }
            let start = self.i;
            let y = self.expr(prec + 1)?;
            if self.types.get(&x).is_some_and(|ty| ty == "simd") {
                x = self.rt(&format!("lane.{op}"), &[&x, &y]);
                continue;
            }
            let ty = semantics::binary(&op, left, self.fact(start, &y))?;
            x = match op.as_str() {
                "==" | "is" => self.rt("eq", &[&x, &y]),
                "!=" => {
                    let v = self.rt("eq", &[&x, &y]);
                    self.cmp("eq", &v, "0")
                }
                ".." => self.rt("range", &[&x, &y]),
                _ => self.rt(&op, &[&x, &y]),
            };
            if let Some(ty) = ty {
                self.types.insert(x.clone(), ty.label());
            }
        }
        Ok(x)
    }
    fn recur_loop(&mut self, requires_value: bool) -> R<String> {
        self.need("(")?;
        let mut keys = vec![];
        let mark = self.mark();
        while !self.eat(")") {
            let name = self.take()?;
            if keys.contains(&name) {
                return Err(format!("duplicate loop parameter {name}"));
            }
            let declared = if self.eat(":") {
                Some(self.parsed_type()?)
            } else {
                None
            };
            self.need("=")?;
            let start = self.i;
            let init = self.expr(0)?;
            let expected = declared.as_ref().and_then(|ty| self.known_type(ty));
            self.expect_type(start, &init, expected.as_ref())?;
            let ty = declared.or_else(|| self.fact(start, &init).map(|t| t.label()));
            self.declare(&name, ty);
            self.save_binding(&name, &init);
            keys.push(name);
            self.eat(",");
        }
        let top = self.id();
        let end = self.id();
        self.recur_args.insert(top.clone(), keys);
        self.jump(&top);
        self.label(&top);
        self.begin_iter(top.clone(), end.clone(), None, false);
        self.loop_body()?;
        let result = self.end_iter()?;
        self.recur_args.remove(&top);
        self.end_scope(mark);
        if self.vars.contains(&end) {
            Ok(self.branch_result(&end, result))
        } else if requires_value {
            Err("loop needs a result".into())
        } else {
            Ok("0".into())
        }
    }
    fn iter(&mut self, k: &str, it: &str) {
        let idx = self.id();
        let top = self.id();
        let body = self.id();
        let done = self.id();
        self.save(&idx, "0");
        let len = self.rt("len", &[it]);
        self.jump(&top);
        self.label(&top);
        let i = self.load(&idx);
        let c = self.cmp("ult", &i, &len);
        self.branch(&c, &body, &done);
        self.label(&body);
        let v = self.rt("index", &[it, &i]);
        self.save_binding(k, &v);
        let next = self.val(&format!("add i64 {i}, 1"));
        self.save(&idx, &next);
        self.begin_iter(top, done, Some(k), true);
    }
    fn run_deferred(&mut self, start: usize) {
        for (flag, body, on_error) in self.deferred.split_off(start).into_iter().rev() {
            let mut active = self.load(&flag);
            self.save(&flag, "0");
            if on_error {
                let err = self.rt("error", &[]);
                let failed = self.cmp("ne", &err, "0");
                active = self.val(&format!("and i64 {active}, {failed}"));
            }
            let run = self.id();
            let next = self.id();
            self.branch(&active, &run, &next);
            self.label(&run);
            let error = self.rt("catch", &[]);
            self.body += &body;
            self.rt("restore_error", &[&error]);
            self.jump(&next);
            self.label(&next);
        }
    }
    fn write_back(&mut self) {
        for arg in self.mutable_args.clone() {
            let v = self.load(&arg);
            self.rt("update", &[&format!("%arg_{arg}"), &v]);
        }
    }
    fn ret(&mut self, v: &str) {
        self.save(".result", v);
        self.jump(&self.exit.clone());
        let dead = self.id();
        self.label(&dead)
    }
    fn block(&mut self, tail: bool) -> R<()> {
        self.scoped(|p| p.block_body(tail))
    }
    fn block_body(&mut self, tail: bool) -> R<()> {
        self.need("{")?;
        while !self.eat("}") {
            self.stmt(tail)?;
            self.eat(";");
        }
        Ok(())
    }
    fn some_pattern(&mut self, v: &str, name: &str) -> String {
        match name {
            "false" => self.cmp("eq", v, "0"),
            "true" => self.cmp("eq", v, "1"),
            _ => {
                if name != "_" {
                    let inner = self.rt("option_inner", &[v]);
                    if let Some(ty) = self.types.get(v).cloned() {
                        self.types.insert(inner.clone(), ty);
                    }
                    self.bind_local(name);
                    self.save(name, &inner);
                }
                self.cmp("ne", v, "-1")
            }
        }
    }
    fn match_payload(&mut self, valid: String, key: &str, value: &str) -> String {
        match key {
            "true" | "false" => {
                let bit = if key == "true" { "1" } else { "0" };
                let equal = self.cmp("eq", value, bit);
                self.val(&format!("and i64 {valid}, {equal}"))
            }
            "_" => valid,
            _ => {
                self.bind_local(key);
                self.save(key, value);
                valid
            }
        }
    }
    fn check_variant(&self, owner: &str, variant: &str) -> R<()> {
        if self
            .variants
            .get(owner)
            .is_some_and(|tags| !tags.is_empty() && !tags.contains(variant))
        {
            return Err(format!("unknown variant {owner}.{variant}"));
        }
        Ok(())
    }
    fn enum_prefix(&self) -> Option<(String, usize)> {
        let mut tag = self.at(0).to_owned();
        let mut off = 1;
        while !self.enums.contains(&tag) && self.at(off) == "." {
            tag += ".";
            tag += self.at(off + 1);
            off += 2;
        }
        if let Some(name) = self
            .aliases
            .get(&format!("{}.{}", self.at(0), self.at(2)))
            .filter(|n| self.enums.contains(*n))
        {
            tag = name.clone();
            off = 3;
        }
        (self.enums.contains(&tag) && self.at(off) == ".").then_some((tag, off))
    }
    fn arm(&mut self, v: &str) -> R<String> {
        let mut result = self.single_arm(v)?;
        while self.eat("|") {
            let other = self.single_arm(v)?;
            result = self.val(&format!("or i64 {result}, {other}"));
        }
        Ok(result)
    }
    fn single_arm(&mut self, v: &str) -> R<String> {
        if self.at(0) == "std" && self.at(1) == "." && self.at(2) == "Option" {
            self.i += 3;
        }
        if self.at(0) == "Option" && self.at(1) == "." {
            self.i += 1;
        }
        if self.at(0) == "." && self.at(1) == "None" && self.at(2) == "{" && self.at(3) == "}" {
            self.i += 4;
            return Ok(self.cmp("eq", v, "-1"));
        }
        if self.at(0) == "." && self.at(1) == "Some" && self.at(2) == "{" {
            self.i += 3;
            let name = self.take()?;
            let explicit = self.eat(":");
            if explicit && self.at(0) == "." {
                let inner = self.rt("option_inner", &[v]);
                let test = self.single_arm(&inner)?;
                self.eat(",");
                self.need("}")?;
                let present = self.cmp("ne", v, "-1");
                return Ok(self.val(&format!("and i64 {present}, {test}")));
            }
            let key = if explicit { self.take()? } else { name };
            self.eat(",");
            self.need("}")?;
            if key != ".." {
                let inner = self.rt("option_inner", &[v]);
                self.save(&key, &inner);
            }
            return Ok(self.cmp("ne", v, "-1"));
        }
        if self.eat("(") {
            let mut ok = "1".to_string();
            let mut i = 0;
            while !self.eat(")") {
                let item = self.rt("index", &[v, &i.to_string()]);
                let test = self.single_arm(&item)?;
                ok = self.val(&format!("and i64 {ok}, {test}"));
                i += 1;
                self.eat(",");
            }
            return Ok(ok);
        }
        if self.type_name(0) == "std.sys.IoKind.Other" {
            self.i += 7;
            self.need("{")?;
            let key = self.take()?;
            self.need("}")?;
            let code = self.field(v, "code");
            self.save(&key, &code);
            return Ok(self.cmp("ne", &code, "-1"));
        }
        if let Some((tag, off)) = self.enum_prefix() {
            self.i += off + 1;
            let id = self.take()?;
            self.check_variant(&tag, &id)?;
            let actual = self.rt("variant", &[v]);
            let expected = if matches!(tag.as_str(), "std.sys.Exit" | "std.Result") {
                self.lit(&id)
            } else {
                self.lit(&format!("{tag}.{id}"))
            };
            let mut valid = self.rt("eq", &[&actual, &expected]);
            if !matches!(tag.as_str(), "std.sys.Exit" | "std.Result") {
                let short = self.lit(&id);
                let shorthand = self.rt("eq", &[&actual, &short]);
                valid = self.val(&format!("or i64 {valid}, {shorthand}"));
            }
            if self.eat("(") {
                let mut i = 0;
                while !self.eat(")") {
                    let name = self.take()?;
                    let field = self.field(v, &i.to_string());
                    valid = self.match_payload(valid, &name, &field);
                    self.eat(",");
                    i += 1;
                }
            }
            if self.eat("{") {
                while !self.eat("}") {
                    let k = self.take()?;
                    if k != ".." {
                        let x = self.field(v, &k);
                        let explicit = self.eat(":");
                        if explicit && (self.enum_prefix().is_some() || self.at(0) == ".") {
                            let nested = self.single_arm(&x)?;
                            valid = self.val(&format!("and i64 {valid}, {nested}"));
                            self.eat(",");
                            continue;
                        }
                        let name = if explicit { self.take()? } else { k };
                        if !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
                            return Err("invalid pattern binding".into());
                        }
                        valid = self.match_payload(valid, &name, &x);
                    }
                    self.eat(",");
                }
            }
            return Ok(valid);
        }

        if self.eat("_") {
            return Ok("1".into());
        }
        if self.at(1) == "=>"
            && self.at(0).starts_with(|c: char| c.is_ascii_lowercase())
            && !matches!(self.at(0), "true" | "false")
            && !self.constants.contains(self.at(0))
        {
            let key = self.take()?;
            self.bind_local(&key);
            self.save(&key, v);
            return Ok("1".into());
        }
        if self.at(0) == "." && self.at(1) == "Some" && self.at(2) == "(" {
            self.i += 3;
            let name = self.take()?;
            self.need(")")?;
            return Ok(self.some_pattern(v, &name));
        }
        if self.at(0) == "." && self.at(2) == "(" {
            self.i += 1;
            let tag = self.take()?;
            self.need("(")?;
            let expected = self.lit(&tag);
            let mut valid = self.rt("variant_is", &[v, &expected]);
            let mut i = 0;
            while !self.eat(")") {
                let key = self.take()?;
                let x = self.rt("variant_field", &[v, &i.to_string()]);
                if key == "std"
                    && self.at(0) == "."
                    && self.at(2) == "."
                    && self.at(4) == "{"
                    && self.at(5) == ".."
                {
                    self.i += 4;
                    self.skip("{", "}")?;
                } else {
                    valid = self.match_payload(valid, &key, &x);
                }
                i += 1;
                if !self.eat(",") {
                    self.need(")")?;
                    break;
                }
            }
            return Ok(valid);
        }
        if self.at(0) == "." && !matches!(self.at(1), "None" | "Less" | "Equal" | "Greater") {
            self.i += 1;
            let name = self.take()?;
            let tag = self.lit(&name);
            let mut valid = self.rt("variant_is", &[v, &tag]);
            if self.eat("{") {
                while !self.eat("}") {
                    let field = self.take()?;
                    if field != ".." {
                        let value = self.field(v, &field);
                        let key = if self.eat(":") { self.take()? } else { field };
                        valid = self.match_payload(valid, &key, &value);
                    }
                    self.eat(",");
                }
            }
            return Ok(valid);
        }
        let k = self.expr(0)?;
        Ok(self.rt("eq", &[v, &k]))
    }
    fn try_block(&mut self, tail: bool, lhs: Option<String>) -> R<()> {
        let end = self.id();
        let catch = self.id();
        let old = std::mem::replace(&mut self.catch, catch.clone());
        let start = self.i;
        self.skip("{", "}")?;
        if self.eat("catch") {
            self.skip("{", "}")?;
        }
        let tail = tail && self.at(0) == "}";
        self.i = start;
        let expected = lhs
            .as_ref()
            .and_then(|k| self.types.get(k))
            .and_then(|t| self.known_type(t));
        let mut joined = None;
        if let Some(k) = &lhs {
            let v = self.value_block()?;
            joined = self.frame.block_value.take();
            if let Some(t) = &expected {
                t.check(joined.clone())?;
            }
            self.store_sources(k, &v)?;
            self.save(k, &v);
        } else {
            self.block(tail)?
        }
        let mut pending = self.frame.pending_errors.remove(&catch).unwrap_or_default();
        self.catch = old;
        self.jump(&end);
        self.label(&catch);
        let e = self.rt("catch", &[]);
        if !self.eat("catch") {
            if let Some(k) = lhs {
                self.save(&k, "-1");
            }
            self.jump(&end);
            self.label(&end);
            return Ok(());
        }
        self.need("{")?;
        let mut handled = HashMap::new();
        while !self.eat("}") {
            let mark = self.mark();
            let variant = self.enum_prefix();
            let pattern = self.type_name(0);
            let gzip = self
                .type_name(0)
                .starts_with("std.compress.gzip.GzipError.");
            let mut typ = self.take()?;
            while self.eat(".") {
                typ = self.take()?
            }
            if typ == "_" || typ.starts_with(|c: char| c.is_ascii_lowercase()) {
                pending.clear();
            } else if let Some((owner, _)) = &variant {
                self.check_variant(owner, &typ)?;
                let tags = handled.entry(owner.clone()).or_insert_with(BTreeSet::new);
                tags.insert(typ.clone());
                if self
                    .variants
                    .get(owner)
                    .is_none_or(|all| all.is_subset(tags))
                {
                    pending.retain(|e| !self.same_error(e, owner));
                }
            } else {
                pending.retain(|e| !self.same_error(e, &pattern));
            }
            if typ.starts_with(|c: char| c.is_ascii_lowercase()) {
                self.bind_local(&typ);
                self.save(&typ, &e);
            }
            let next = self.id();
            let record = self.known_type(&pattern);
            if variant.is_some()
                || pattern.starts_with("http.FetchError.")
                || matches!(record, Some(Value::Record(_)))
            {
                let name = match variant {
                    Some((owner, _)) if matches!(owner.as_str(), "std.sys.Exit" | "std.Result") => {
                        typ.clone()
                    }
                    Some((owner, _)) => format!("{owner}.{typ}"),
                    None => record.map_or(pattern, |t| t.label()),
                };
                let tag = self.lit(&name);
                let actual = self.rt("variant", &[&e]);
                let valid = self.rt("eq", &[&actual, &tag]);
                let y = self.id();
                self.branch(&valid, &y, &next);
                self.label(&y)
            } else if gzip {
                let tag = self.lit(&typ);
                let valid = self.rt("eq", &[&e, &tag]);
                let y = self.id();
                self.branch(&valid, &y, &next);
                self.label(&y)
            } else if matches!(typ.as_str(), "Invalid" | "Errno" | "IoError") {
                let why = self.field(
                    &e,
                    match typ.as_str() {
                        "Errno" => "code",
                        "IoError" => "kind",
                        _ => "why",
                    },
                );
                let valid = self.cmp("ne", &why, "-1");
                let y = self.id();
                self.branch(&valid, &y, &next);
                self.label(&y)
            }
            if self.eat("{") {
                while !self.eat("}") {
                    let k = self.take()?;
                    if k == ".." {
                        self.eat(",");
                        continue;
                    }
                    let v = self.field(&e, &k);
                    let binding = if self.eat(":") { self.take()? } else { k };
                    self.bind_local(&binding);
                    self.save(&binding, &v);
                    self.eat(",");
                }
            }
            self.need("=>")?;
            let mut result = None;
            if self.at(0) == "{" && lhs.is_some() {
                result = Some(self.value_block()?);
                joined = Value::join(joined, self.frame.block_value.take())?;
            } else if self.at(0) == "{" {
                self.block(tail)?
            } else if lhs.is_some()
                && !matches!(self.at(0), "fail" | "return" | "continue" | "break")
            {
                let start = self.i;
                let arm = self.expr(0)?;
                joined = Value::join(joined, self.fact(start, &arm))?;
                result = Some(arm);
            } else if !matches!(
                self.at(0),
                "if" | "fail" | "return" | "continue" | "break" | "let"
            ) && self.at(1) != "="
            {
                let start = self.i;
                let v = self.expr(0)?;
                if tail {
                    self.check_return(start, &v)?;
                    self.ret(&v)
                }
            } else {
                self.stmt(tail)?
            }
            self.end_scope(mark);
            if let (Some(k), Some(v)) = (&lhs, result) {
                self.store_sources(k, &v)?;
                self.save(k, &v);
            }
            self.jump(&end);
            self.label(&next);
            self.eat(",");
        }
        if let (Some(k), Some(t)) = (lhs, joined) {
            if let Some(ty) = expected {
                ty.check(Some(t))?;
                self.types.insert(k, ty.label());
            } else {
                self.types.insert(k, t.label());
            }
        }
        for error in pending {
            self.check_failure(&error)?;
        }
        self.abort(&e);
        self.jump(&end);
        self.label(&end);
        Ok(())
    }
    fn stmt(&mut self, tail: bool) -> R<()> {
        if self.at(0) == "{" {
            let start = self.i;
            self.skip("{", "}")?;
            let returns = tail && self.at(0) == "}";
            self.i = start;
            return self.block(returns);
        }
        if self.eat("assert") {
            let l = self.t[self.i - 1].1;
            let v = self.condition()?;
            if !matches!(self.at(0), "," | ";" | "}" | "0u8")
                && self.t[self.i].1 == self.t[self.i - 1].1
            {
                return Err("incomplete assert expression".into());
            }
            let ok = self.id();
            let bad = self.id();
            self.branch(&v, &ok, &bad);
            self.label(&bad);
            let msg = self.lit(&format!("assertion failed at line {l}"));
            self.rt("std.sys.Stdio.eprintln", &[&msg]);
            self.ret("1");
            self.jump(&ok);
            self.label(&ok);
            return Ok(());
        }
        if self.at(0) == "scope" && self.at(1) == "{" {
            self.i += 1;
            let mark = self.rt("scope_mark", &[]);
            let start = self.i;
            self.skip("{", "}")?;
            let yields = tail && self.at(0) == "}";
            self.i = start;
            self.block(yields)?;
            self.rt("scope_drain", &[&mark]);
            return Ok(());
        }
        if self.eat("provide") {
            let saved = self.provide()?;
            let start = self.i;
            self.skip("{", "}")?;
            let yields = tail && self.at(0) == "}";
            self.i = start;
            self.block(yields)?;
            self.restore_env(saved);
            return Ok(());
        }
        let on_error = self.eat("errdefer");
        if on_error || self.eat("defer") {
            let start = self.i;
            let flag = self.id();
            let before = self.frame.moved.clone();
            let origins = self.frame.origins.clone();
            self.save(&flag, "1");
            let pos = self.body.len();
            let done = self.id();
            let old = std::mem::replace(&mut self.catch, done.clone());
            if self.at(0) == "{" {
                self.block(false)?;
            } else {
                self.expr(0)?;
            }
            if self.t[start..self.i].iter().any(|(t, _)| {
                matches!(
                    t.as_str(),
                    "defer" | "errdefer" | "return" | "assert" | "break" | "continue" | "recur"
                )
            }) {
                return Err("unsupported control flow in defer".into());
            }
            self.jump(&done);
            self.label(&done);
            self.catch = old;
            let body = self.body.split_off(pos);
            self.frame.moved = before;
            self.frame.origins = origins;
            self.deferred.push((flag, body, on_error));
            return Ok(());
        }
        if self.eat("if") {
            // Only a final conditional with an else returns its branch values.
            let mut probe = self.i;
            let mut depth = 0;
            let mut has_else = false;
            while probe < self.t.len() {
                let tok = &self.t[probe].0;
                if tok == "{" {
                    depth += 1
                }
                if tok == "}" {
                    depth -= 1;
                    if depth == 0 {
                        if self.t.get(probe + 1).is_some_and(|x| x.0 == "else") {
                            has_else = true;
                        } else {
                            break;
                        }
                    }
                }
                probe += 1;
            }
            let yields = tail && has_else && self.t.get(probe + 1).is_some_and(|t| t.0 == "}");
            // Foreign services in a branch for a different OS need not exist
            // on this host. Only fold complete, literal target comparisons.
            let host_os = if cfg!(target_os = "macos") {
                "1u8"
            } else {
                "0u8"
            };
            if ["std", ".", "os", ".", "target_os", "(", ")"]
                .iter()
                .enumerate()
                .all(|(i, s)| self.at(i) == *s)
                && self.at(9) == "{"
                && matches!(self.at(7), "==" | "!=")
                && matches!(self.at(8), "0u8" | "1u8" | "2u8")
                && (self.at(8) == host_os) != (self.at(7) == "==")
            {
                self.i += 9;
                self.skip("{", "}")?;
                if self.eat("else") {
                    return if self.at(0) == "if" {
                        self.stmt(yields)
                    } else {
                        self.block(yields)
                    };
                }
                return Ok(());
            }
            let mark = self.mark();
            let c = self.condition()?;
            let before = self.frame.moved.clone();
            let prior_aliases = self.frame.origins.clone();
            let y = self.id();
            let n = self.id();
            let end = self.id();
            self.branch(&c, &y, &n);
            self.label(&y);
            self.block(yields)?;
            let then_moves = std::mem::replace(&mut self.frame.moved, before);
            let then_aliases = std::mem::replace(&mut self.frame.origins, prior_aliases);
            self.end_scope(mark);
            self.jump(&end);
            self.label(&n);
            if self.eat("else") {
                if self.at(0) == "if" {
                    self.stmt(yields)?
                } else {
                    self.block(yields)?
                }
            }
            self.jump(&end);
            self.join_moves(then_moves);
            borrow::merge(&mut self.frame.origins, then_aliases);
            self.label(&end);
            return Ok(());
        }
        if self.at(0) == "loop" && self.at(1) == "(" {
            self.i += 1;
            let start = self.i;
            let v = self.recur_loop(false)?;
            if tail && self.at(0) == "}" {
                self.check_return(start, &v)?;
                self.ret(&v)
            }
            return Ok(());
        }
        if self.eat("recur") {
            self.need("(")?;
            let top = self.loops.last().ok_or("recur outside loop")?.top.clone();
            let names = self
                .recur_args
                .get(&top)
                .ok_or("recur outside parameterized loop")?
                .clone();
            let mut values = vec![];
            while !self.eat(")") {
                let param = names.get(values.len()).ok_or("recur arity")?;
                let start = self.i;
                let v = self.expr(0)?;
                self.expect_type(
                    start,
                    &v,
                    self.types
                        .get(param)
                        .and_then(|ty| self.known_type(ty))
                        .as_ref(),
                )?;
                values.push(v);
                if !self.eat(",") {
                    self.need(")")?;
                    break;
                }
            }
            if names.len() != values.len() {
                return Err("recur arity".into());
            }
            let recur = self.loops.last().unwrap().recur.clone();
            for (name, value) in names.iter().zip(values) {
                let target = self.load(name);
                self.reinitialize(&target, self.sources(&value));
                if recur.is_some() {
                    self.save(&format!(".next.{top}.{name}"), &value)
                } else {
                    self.save(name, &value);
                }
            }
            self.check_back_edge()?;
            self.frame.terminated = true;
            self.jump(recur.as_ref().unwrap_or(&top));
            let dead = self.id();
            self.label(&dead);
            return Ok(());
        }
        if self.eat("while") || self.eat("loop") {
            let cond = self.t[self.i - 1].0 == "while";
            let top = self.id();
            let body = self.id();
            let end = self.id();
            self.jump(&top);
            self.label(&top);
            let start = self.i;
            let c = if cond { self.condition()? } else { "1".into() };
            self.branch(&c, &body, &end);
            self.label(&body);
            if cond {
                self.skip_absent(start, &end);
            }
            self.begin_iter(top, end.clone(), None, cond);
            self.loop_body()?;
            let result = self.end_iter()?;
            if tail && self.at(0) == "}" && self.vars.contains(&end) {
                if let Some(t) = &self.frame.result {
                    t.check(result.clone())?;
                }
                let value = self.branch_result(&end, result);
                self.ret(&value);
            }
            return Ok(());
        }
        if self.eat("for") {
            let k = self.take()?;
            if self.eat(":") {
                self.ty()?;
            }
            self.need("in")?;
            let it = self.expr(0)?;
            let mark = self.mark();
            self.bind_local(&k);
            self.iter(&k, &it);
            self.loop_body()?;
            self.end_iter()?;
            self.end_scope(mark);
            return Ok(());
        }
        if self.eat("break") || self.eat("continue") {
            self.frame.terminated = true;
            let state = self.loops.last().ok_or("loop")?;
            let (top, end) = (state.top.clone(), state.done.clone());
            if self.t[self.i - 1].0 == "break"
                && !matches!(self.at(0), "}" | ";" | "," | "")
                && self.t[self.i - 1].1 == self.t[self.i].1
            {
                let start = self.i;
                let value = self.expr(0)?;
                self.record_break(true, self.fact(start, &value))?;
                self.store_sources(&end, &value)?;
                self.save(&end, &value);
                self.jump(&end);
                let dead = self.id();
                self.label(&dead);
                return Ok(());
            }
            if self.t[self.i - 1].0 == "break" {
                self.record_break(false, None)?
            } else {
                self.check_back_edge()?
            }
            self.jump(if self.t[self.i - 1].0 == "break" {
                &end
            } else {
                &top
            });
            let l = self.id();
            self.label(&l);
            return Ok(());
        }
        if self.eat("match") {
            let v = self.expr(0)?;
            let end = self.id();
            let pos = self.i;
            self.skip("{", "}")?;
            let yields = tail && self.at(0) == "}";
            self.i = pos;
            self.need("{")?;
            let mut all_exit = true;
            let initial = self.frame.moved.clone();
            let mut merged = vec![];
            let prior_aliases = self.frame.origins.clone();
            let mut aliases = borrow::Origins::new();
            while !self.eat("}") {
                let mark = self.mark();
                let c = self.arm(&v)?;
                self.need("=>")?;
                let y = self.id();
                let n = self.id();
                self.branch(&c, &y, &n);
                self.label(&y);
                let exits = if self.at(0) == "{" {
                    self.block(yields)?;
                    self.frame.last_exit
                } else {
                    if yields
                        && !matches!(
                            self.at(0),
                            "return" | "fail" | "break" | "continue" | "assert"
                        )
                    {
                        let start = self.i;
                        let v = self.expr(0)?;
                        self.check_return(start, &v)?;
                        self.ret(&v)
                    } else {
                        self.stmt(false)?
                    }
                    std::mem::take(&mut self.frame.terminated)
                };
                all_exit &= exits;
                self.jump(&end);
                self.label(&n);
                self.end_scope(mark);
                if !exits {
                    merged.append(&mut self.frame.moved);
                    borrow::merge(&mut aliases, std::mem::take(&mut self.frame.origins));
                }
                self.frame.moved = initial.clone();
                self.frame.origins = prior_aliases.clone();
                self.eat(",");
            }
            self.frame.terminated = all_exit;
            self.frame.moved.clear();
            self.join_moves(merged);
            self.frame.origins = aliases;
            self.jump(&end);
            self.label(&end);
            return Ok(());
        }
        if self.eat("return") {
            let start = self.i;
            let v = if matches!(self.at(0), "}" | "," | ";")
                || self.t[self.i].1 > self.t[start - 1].1 && self.frame.result.is_none()
            {
                "0".into()
            } else {
                self.expr(0)?
            };
            if self.frame.result.is_some() && self.i == start {
                return Err("missing return value".into());
            }
            self.check_return(start, &v)?;
            self.frame.terminated = true;
            self.ret(&v);
            return Ok(());
        }
        if self.eat("fail") {
            self.fail_expr()?;
            self.frame.terminated = true;
            return Ok(());
        }
        let mut lhs = None;
        let mut bytes = false;
        let mut declared = None;
        let mut binding = false;
        let mut view_binding = false;
        if self.eat("let") {
            self.eat("mut");
            if self.eat("(") {
                let mut keys = vec![];
                while !self.eat(")") {
                    keys.push(self.take()?);
                    if !self.eat(",") {
                        self.need(")")?;
                        break;
                    }
                }
                if self.eat(":") {
                    self.ty()?;
                }
                self.need("=")?;
                let tuple = self.expr(0)?;
                for (i, k) in keys.iter().enumerate() {
                    let val = self.rt("index", &[&tuple, &i.to_string()]);
                    self.save(k, &val);
                }
                return Ok(());
            }
            if self.at(0) == "." && self.at(1) == "Some" {
                self.i += 2;
                self.need("(")?;
                let name = self.take()?;
                self.need(")")?;
                self.need("=")?;
                let value = self.expr(0)?;
                self.need("else")?;
                let present = self.cmp("ne", &value, "-1");
                let yes = self.id();
                let no = self.id();
                self.branch(&present, &yes, &no);
                self.label(&no);
                self.block(false)?;
                self.jump(&yes);
                self.label(&yes);
                let inner = self.rt("option_inner", &[&value]);
                self.save(&name, &inner);
                return Ok(());
            }
            if self.at(0) == "." && self.at(2) == "(" {
                let pattern = self.i;
                self.i += 2;
                self.skip("(", ")")?;
                self.need("=")?;
                let value = self.expr(0)?;
                self.need("else")?;
                let resume = self.i;
                self.i = pattern;
                let valid = self.single_arm(&value)?;
                self.i = resume;
                let ok = self.id();
                let fail = self.id();
                self.branch(&valid, &ok, &fail);
                self.label(&fail);
                self.block(false)?;
                self.jump(&ok);
                self.label(&ok);
                return Ok(());
            }
            if self.eat(".") {
                self.need("List")?;
                self.need("{")?;
                let name = self.take()?;
                self.need("}")?;
                self.need("=")?;
                let value = self.expr(0)?;
                self.need("else")?;
                let list = self.rt("is_list", &[&value]);
                let ok = self.id();
                let fail = self.id();
                self.branch(&list, &ok, &fail);
                self.label(&fail);
                self.block(false)?;
                self.jump(&ok);
                self.label(&ok);
                self.save(&name, &value);
                return Ok(());
            }
            let name = self.path_name()?;
            if self.eat("{") {
                let mut f = vec![];
                while !self.eat("}") {
                    let k = self.take()?;
                    if k != ".." {
                        let binding = if self.eat(":") {
                            self.take()?
                        } else {
                            k.clone()
                        };
                        f.push((k, binding))
                    }
                    self.eat(",");
                }
                self.need("=")?;
                let obj = self.expr(0)?;
                for (k, binding) in f {
                    let v = self.field(&obj, &k);
                    self.save(&binding, &v)
                }
                return Ok(());
            }
            binding = true;
            if self.eat(":") {
                view_binding = self.at(0) == "view";
                bytes = self.at(0) == "Vec" && self.at(2) == "u8";
                declared = Some(self.parsed_type()?);
            }
            self.need("=")?;
            lhs = Some(name)
        }
        if self.vars.contains(self.at(0))
            && self.at(1) == "="
            && self.at(2) == "try"
            && self.at(3) == "{"
        {
            lhs = Some(self.take()?);
            self.need("=")?;
        }
        if self.at(0) == "try" && self.at(1) == "{" {
            self.i += 1;
            if binding {
                let name = lhs.as_deref().ok_or("missing binding")?;
                self.declare(name, declared);
                if view_binding {
                    self.frame.view_slots.insert(self.frame.names[name].clone());
                }
                // The normal and catch paths must initialize the same cell.
                if self.frame.shared_names.contains(name) {
                    self.save_binding(name, "0");
                }
            }
            return self.try_block(tail, lhs);
        }
        let start = self.i;
        let v = if declared
            .as_deref()
            .is_some_and(|ty| ty.starts_with("Option<") || ty == "Option")
            && self.eat("try")
        {
            self.frame.try_depth += 1;
            let item = self.expr(10)?;
            self.frame.try_depth -= 1;
            let err = self.rt("catch", &[]);
            let ok = self.val(&format!("icmp eq i64 {err}, 0"));
            self.val(&format!("select i1 {ok}, i64 {item}, i64 -1"))
        } else if self.type_name(0) == "std.Default.default" {
            let ty = declared
                .as_ref()
                .ok_or("default needs an explicit type")?
                .clone();
            let local = format!("{}.{ty}", self.scope);
            let ty = self.aliases.get(&local).cloned().unwrap_or(ty);
            let fields = self
                .records
                .get(&ty)
                .ok_or("default needs a known record")?
                .clone();
            self.i += 5;
            self.need("(")?;
            self.need(")")?;
            let id = self.rt("obj", &[]);
            for field in fields.windows(3).filter(|f| f[1].0 == ":") {
                let v = match field[2].0.as_str() {
                    "f32" | "f64" => self.rt("float", &["0"]),
                    "bool" | "u8" | "u16" | "u32" | "u64" | "i32" | "i64" => "0".into(),
                    "str" => self.lit(""),
                    "Option" => "-1".into(),
                    _ => return Err(format!("unknown default for {}", field[2].0)),
                };
                self.put(&id, &field[0].0, &v);
            }
            id
        } else if bytes
            && self.at(0) == "Vec"
            && self.at(2) == "filled"
            && self.at(3) == "("
            && declared.as_ref().is_some_and(|ty| ty.starts_with("Vec<"))
        {
            self.i += 4;
            let args = self.args()?;
            if args.len() != 2 {
                return Err("Vec.filled needs a length and a value".into());
            }
            self.rt("Vec.filled", &[&args[0], &args[1]])
        } else if bytes && self.at(0) == "[" && self.at(1) == "]" {
            self.i += 2;
            self.rt("bytes", &["0"])
        } else {
            if self.at(0) == "[" && self.at(2) != ":" {
                self.frame.element = declared.as_deref().and_then(|ty| self.element_type(ty));
            }
            self.expr(0)?
        };
        if let Some(k) = lhs {
            self.expect_type(
                start,
                &v,
                declared
                    .as_deref()
                    .and_then(|ty| self.known_type(ty))
                    .as_ref(),
            )?;
            if binding {
                let inferred = declared
                    .clone()
                    .or_else(|| self.fact(start, &v).map(|t| t.label()));
                let origin = if view_binding {
                    self.loan_sources(&v)
                } else {
                    self.alias_origin(start, &v)
                };
                self.check_lifetime(&origin, None)?;
                self.declare(&k, inferred);
                if view_binding {
                    self.frame.view_slots.insert(self.frame.names[&k].clone());
                }
                if !origin.is_empty() {
                    self.frame
                        .origins
                        .insert(self.frame.names[&k].clone(), origin);
                }
            }
            let v = if self.u32s.contains(&k) {
                self.rt("to_u32", &[&v])
            } else {
                v
            };
            if binding {
                self.save_binding(&k, &v)
            } else {
                self.save(&k, &v)
            }
            if let Some(ty) = declared {
                self.types.insert(k, ty);
            }
        } else if matches!(
            self.at(0),
            "=" | "+=" | "-=" | "/=" | "*=" | "|=" | "&=" | "^="
        ) {
            let op = self.take()?;
            self.check_write(&v)?;
            let rhs_start = self.i;
            let rhs = self.expr(0)?;
            self.expect_type(
                rhs_start,
                &rhs,
                self.types
                    .get(&v)
                    .and_then(|ty| self.known_type(ty))
                    .as_ref(),
            )?;
            if op == "=" {
                let origins = if self
                    .place(&v)
                    .is_some_and(|p| self.frame.view_slots.contains(&p.slot))
                {
                    self.loan_sources(&rhs)
                } else if self.is_copy(&v) {
                    vec![]
                } else {
                    self.alias_origin(rhs_start, &rhs)
                };
                if let Some(place) = self.place(&v) {
                    self.check_lifetime(&origins, Some(&place.slot))?;
                }
                self.reinitialize(&v, origins);
            }
            let val = if op == "=" {
                rhs
            } else {
                self.rt(&op[..1], &[&v, &rhs])
            };
            let (m, a, b) = self.store.get(&v).ok_or("assignment target")?.clone();
            if m == "var" {
                let val = if self.u32s.contains(&a) {
                    self.rt("to_u32", &[&val])
                } else {
                    val
                };
                self.save(&a, &val)
            } else {
                self.rt(&m, &[&a, &b, &val]);
            }
        } else if tail && self.at(0) == "}" {
            self.check_return(start, &v)?;
            self.ret(&v)
        }
        Ok(())
    }
    fn declare(&mut self, name: &str, ty: Option<String>) {
        self.bind_local(name);
        if let Some(ty) = ty {
            if ty == "u32" {
                self.u32s.insert(name.into());
            }
            self.types.insert(name.into(), ty);
        }
    }
    fn start(&mut self) {
        self.frame = semantics::Frame::default();
        self.index_shared_names();
        self.types.clear();
        self.vars.clear();
        self.roots.clear();
        self.mutable_args.clear();
        self.u32s.clear();
        self.store.clear();
        self.body.clear();
        self.exit = self.id();
        self.deferred.clear();
        self.catch = self.id();
    }
    /// Hoist local storage to function entry, including loop temporaries.
    fn finish(&mut self, k: &str, args: Vec<String>) -> R<()> {
        self.param_types
            .insert(k.into(), std::mem::take(&mut self.frame.params));
        self.mut_signatures.insert(
            k.into(),
            args.iter().map(|x| self.mutable_args.contains(x)).collect(),
        );
        if self.functions.insert(k.into(), args.len()).is_some() {
            return Err(format!("duplicate {k}"));
        }
        self.jump(&self.catch.clone());
        self.label(&self.catch.clone());
        self.save(".result", "0");
        self.jump(&self.exit.clone());
        self.label(&self.exit.clone());
        self.run_deferred(0);
        self.write_back();
        for (idx, key) in std::mem::take(&mut self.frame.captures).iter().enumerate() {
            let value = self.load(key);
            self.rt("assign", &["%arg_env", &(idx + 1).to_string(), &value]);
        }
        let mut result = self.load(".result");
        if self.returns.get(k).is_some_and(|ty| ty == "u32") {
            result = self.rt("to_u32", &[&result]);
        }
        if !self.wasm {
            self.emit("call void @bc_leave()");
        }
        self.emit(&format!("ret i64 {result}"));
        self.out += &format!(
            "define i64 @b_{k}({}) {{\n",
            args.iter()
                .map(|a| format!("i64 %arg_{a}"))
                .collect::<Vec<_>>()
                .join(",")
        );
        if !self.wasm {
            let first = self.roots.len();
            self.out += &format!("call void @bc_enter(i32 {})\n", first + args.len());
            for (i, key) in args.iter().enumerate() {
                self.out += &format!("call void @bc_root(i32 {}, i64 %arg_{key})\n", first + i);
            }
            self.out += "call void @bc_collect()\n";
        }
        for v in &self.frame.slots {
            self.out += &format!("%slot_{v} = alloca i64\nstore i64 0, ptr %slot_{v}\n")
        }
        self.out += &self.body;
        self.out += "}\n";
        Ok(())
    }
    fn module(&mut self) -> R<()> {
        while !self.at(0).is_empty() {
            if self.eat(";") {
                continue;
            }
            if self.eat("namespace") {
                self.take()?;
                continue;
            }
            if self.eat("@") {
                self.need("derive")?;
                self.skip("(", ")")?;
                continue;
            }
            if self.eat("enum") {
                self.take()?;
                self.skip("{", "}")?;
                continue;
            }
            self.start();
            if self.eat("const") {
                let k = self.take()?;
                self.constants.insert(k.clone());
                self.need(":")?;
                self.ty()?;
                self.need("=")?;
                let v = self.expr(0)?;
                self.ret(&v);
                self.finish(&k, vec![])?;
                continue;
            }
            if self.eat("struct") {
                let name = self.take()?;
                self.need("{")?;
                let o = self.rt("obj", &[]);
                let mut fields = HashMap::new();
                while !self.eat("}") {
                    if self.eat("@") {
                        self.take()?;
                        while self.eat(".") {
                            self.take()?;
                        }
                        if self.at(0) == "(" {
                            self.skip("(", ")")?
                        }
                        continue;
                    }
                    self.eat("priv");
                    self.eat("pub");
                    let k = self.take()?;
                    self.need(":")?;
                    let bytes = self.at(0) == "Vec" && self.at(2) == "u8";
                    let ty = self.known_type(&self.type_name(0));
                    if fields.insert(k.clone(), ty.clone()).is_some() {
                        return Err(format!("duplicate field {name}.{k}"));
                    }
                    self.ty()?;
                    if self.eat("=") {
                        let start = self.i;
                        let v = if bytes && self.at(0) == "[" && self.at(1) == "]" {
                            self.i += 2;
                            self.rt("bytes", &["0"])
                        } else {
                            self.expr(0)?
                        };
                        self.expect_type(start, &v, ty.as_ref())?;
                        self.put(&o, &k, &v)
                    }
                    self.eat(",");
                }
                self.record_defs.insert(name.clone(), fields);
                self.ret(&o);
                self.finish(&name, vec![])?;
                continue;
            }
            self.eat("pub");
            self.need("fn")?;
            let name = self.take()?;
            self.need("(")?;
            let mut args = vec![];
            while !self.eat(")") {
                let mutable = self.eat("mut");
                self.eat("move");
                let k = self.take()?;
                if mutable {
                    self.mutable_args.push(k.clone());
                    let v = self.rt("deref", &[&format!("%arg_{k}")]);
                    self.save_binding(&k, &v)
                } else {
                    self.save_binding(&k, &format!("%arg_{k}"))
                }
                if k != "_" && args.contains(&k) {
                    return Err(format!("duplicate parameter {k}"));
                }
                self.need(":")?;
                if self.at(0) == "view" {
                    self.frame.view_args.insert(k.clone());
                }
                let ty = self.parsed_type()?;
                self.frame.params.push(self.known_type(&ty));
                if ty == "u32" {
                    let raw = self.load(&k);
                    let narrowed = self.rt("to_u32", &[&raw]);
                    self.save(&k, &narrowed);
                    self.u32s.insert(k.clone());
                }
                self.types.insert(k.clone(), ty);
                args.push(k);
                self.eat(",");
            }
            for (variable, key) in self.layer_states.get(&name).cloned().unwrap_or_default() {
                let id = self.lit(&key);
                let state = self.rt("layer_get", &[&id]);
                self.save(&variable, &state);
            }
            let value = self.eat("->");
            if value {
                self.frame.optional_view =
                    self.at(0) == "Option" && self.at(1) == "<" && self.at(2) == "view";
                if self.at(0) == "view"
                    || self.frame.optional_view
                    || self.view_params.contains_key(&name)
                {
                    let from = self
                        .view_params
                        .get(&name)
                        .filter(|v| !v.is_empty())
                        .ok_or("view result requires from clause")?;
                    let allowed = from
                        .iter()
                        .map(|i| {
                            args.get(*i)
                                .cloned()
                                .ok_or("invalid view source".to_owned())
                        })
                        .collect::<R<BTreeSet<_>>>()?;
                    self.frame.return_sources = Some(allowed);
                }
                let result = self.parsed_type()?;
                self.frame.result = self.known_type(&result);
            }
            self.frame.propagate = self.catch.clone();
            self.frame.contract = self.contracts.get(&name).cloned().unwrap_or_default();
            if let Some(layer) = self.current_layer.as_ref().and_then(|k| self.layers.get(k)) {
                self.frame
                    .contract
                    .needs
                    .extend(layer.needs.iter().cloned());
            }
            self.frame.contract.needs = self.expand_services(&self.frame.contract.needs);
            self.frame.infallible = Some(self.catch.clone());
            while self.eat("needs") || self.eat("fails") || self.eat("from") {
                if self.t[self.i - 1].0 == "fails" && self.at(1) != "}" {
                    self.frame.infallible = None;
                }
                self.skip("{", "}")?
            }
            while self.eat("requires") {
                let line = self.t[self.i - 1].1;
                let cond = self.condition()?;
                let ok = self.id();
                let bad = self.id();
                self.branch(&cond, &ok, &bad);
                self.label(&bad);
                let reason = self.lit(&format!("precondition failed at line {line}"));
                self.rt("fatal", &[&reason]);
                self.emit("unreachable");
                self.label(&ok);
            }
            self.block(value)?;
            self.finish(&name, args)?;
        }
        Ok(())
    }
}
mod borrow;
mod effects;
mod semantics;
use semantics::{Scalar, Value};
mod closure;
mod generic;
mod layer;
mod loops;
mod package;
mod project;
mod remote;
mod schema;
mod service;
mod shared;
mod sort;
mod wasm;
fn build() -> R<()> {
    let mut p = P::default();
    p.enums.insert("Ordering".into());
    p.prefixes.insert("Ordering".into());

    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" {
        println!("bloodc <file-or-directory> [--fetch] [--package name | --entry namespace.main | --driver file.blood | --lib fn1,fn2 | --shared export1,export2 | --test filter] [--native host.o | --object] [--static] [--wasm] [--check]");
        return Ok(());
    }
    let mut modes = 0;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--package" | "--entry" | "--lib" | "--driver" | "--shared" | "--test" => {
                modes += 1;
                i += 1;
                if i == args.len() || args[i].starts_with("--") {
                    return Err("missing argument".into());
                }
            }
            "--native" => {
                i += 1;
                if !args.get(i).is_some_and(|s| {
                    !s.starts_with('-') && s.ends_with(".o") && Path::new(s).is_file()
                }) {
                    return Err("--native expects a trusted .o file".into());
                }
            }
            "--static" | "--check" | "--object" | "--fetch" => (),
            "--wasm" => p.wasm = true,
            flag => return Err(format!("unknown flag {flag}")),
        }
        i += 1;
    }
    if modes > 1 {
        return Err("choose one entry mode".into());
    }
    let dir = args.first().ok_or("bloodc assembly | program.blood")?;
    let single = Path::new(dir).is_file();
    let extra = args.windows(2).find(|v| v[0] == "--driver").map(|v| &v[1]);
    p.test_filter = args
        .windows(2)
        .find(|w| w[0] == "--test")
        .map(|w| w[1].clone());
    let shared = args.iter().any(|s| s == "--shared");
    if p.wasm && !shared {
        return Err("--wasm requires --shared".into());
    }
    project::compile(&mut p, Path::new(dir), extra)?;
    let libmode = shared || args.iter().any(|s| s == "--lib");
    if shared && args.iter().any(|s| s == "--static") {
        return Err("static and shared conflict".into());
    }
    if !libmode {
        p.calls.push(("main".into(), 0));
    }
    for (symbol, count) in &p.calls {
        match p.functions.get(symbol) {
            Some(n) if n == count => (),
            Some(n) => {
                return Err(format!(
                    "{symbol}: expected {n} arguments, received {count}"
                ))
            }
            None => return Err(format!("unknown function {symbol}")),
        }
    }
    for (name, modes, line) in &p.mut_calls {
        if p.mut_signatures.get(name) != Some(modes) {
            return Err(format!(
                "line {line}: mut arguments do not match signature of {name}"
            ));
        }
    }
    for init in &p.initializers {
        if let Some(fields) = p.record_defs.get(&init.record) {
            let path = format!("line {}: {}.{}", init.line, init.record, init.field);
            if let Some(ty) = fields
                .get(&init.field)
                .ok_or_else(|| format!("{path}: unknown field"))?
            {
                ty.check(init.actual.clone())
                    .map_err(|e| format!("{path}: {e}"))?;
            }
        }
    }
    for (name, actuals, line) in &p.typed_calls {
        if let Some(params) = p.param_types.get(name) {
            for (i, (ty, actual)) in params.iter().zip(actuals).enumerate() {
                if let Some(ty) = ty {
                    ty.check(actual.clone())
                        .map_err(|e| format!("line {line}: {name} argument {}: {e}", i + 1))?;
                }
            }
        }
    }
    if !libmode && !p.functions.contains_key("main") {
        return Err("missing main".into());
    }
    let mut ir = format!(
        "declare i64 @rt(ptr, i64, i64, i64)\ndeclare i64 @bc_spawn(ptr,i64)\ndeclare void @bc_enter(i32)\ndeclare void @bc_leave()\ndeclare void @bc_root(i32,i64)\ndeclare void @bc_collect()\ndeclare i32 @blood_exit(i64)\n{}{}\n",
        p.globals, p.out
    );
    if !p.imports.is_empty() {
        if p.wasm {
            return Err("native hosts cannot be linked into WebAssembly".into());
        }
        ir+="declare ptr @bc_strings(i64,i32)\ndeclare void @bc_free_strings(ptr,i32)\ndeclare i64 @bc_string_result(ptr)\ndeclare ptr @bc_buffer(i64)\ndeclare void @bc_release(ptr,i64,i64)\ndeclare i64 @bc_host_result(i64)\n";
        for decl in &p.imports {
            ir += decl;
        }
        if !args
            .iter()
            .any(|a| matches!(a.as_str(), "--native" | "--check" | "--object"))
            && (shared || !libmode)
        {
            return Err(
                "missing native services: link their trusted implementation with --native host.o"
                    .into(),
            );
        }
    }
    ir += &p.route_dispatch()?;
    ir += &p.env_dispatch();
    ir += &p.dispatch();
    if !libmode {
        ir+="define i32 @main() {\n%r = call i64 @b_main()\n%exit = call i32 @blood_exit(i64 %r)\nret i32 %exit\n}\n";
    }
    if shared {
        ir = ir.replace("define i64 @b_", "define internal i64 @b_");
        ir += shared::DECL;
        ir += &p.bridges;
    }
    if p.wasm {
        let names = &args.windows(2).find(|a| a[0] == "--shared").unwrap()[1];
        return wasm::build(&ir, names, args.iter().any(|s| s == "--check"));
    }
    if args.iter().any(|s| s == "--check") {
        llvm::verify(&ir)?;
        println!("{} symbols checked", p.functions.len());
        return Ok(());
    }
    fs::create_dir_all("target").map_err(|e| e.to_string())?;
    fs::write("target/program.ll", &ir).map_err(|e| e.to_string())?;
    llvm::object(&ir)?;
    if libmode && !shared || args.iter().any(|a| a == "--object") {
        println!("{} symbols -> target/program.o", p.functions.len());
        return Ok(());
    }
    let bin = if shared {
        fs::write(
            "target/exports.h",
            format!("#pragma once\n#include <stdint.h>\n{}", p.header),
        )
        .map_err(|e| e.to_string())?;
        if cfg!(target_os = "macos") {
            "target/libblood.dylib"
        } else {
            "target/libblood.so"
        }
    } else if p.test_filter.is_some()
        || single
        || extra.is_some()
        || !p.functions.contains_key("assemble")
    {
        "target/program"
    } else {
        "target/bpack"
    };
    let lib = concat!(env!("CARGO_MANIFEST_DIR"), "/rt/target/release/librt.a");
    let mut linker = Command::new("cc");
    if shared {
        if cfg!(target_os = "macos") {
            linker.arg("-dynamiclib");
        } else {
            linker.args(["-shared", "-Wl,-Bsymbolic", "-Wl,--exclude-libs,ALL"]);
        }
    }

    if cfg!(target_os = "linux") && args.iter().any(|a| a == "--static") {
        linker.arg("-static");
    }
    if cfg!(target_os = "macos") {
        linker.args(["-framework", "CoreFoundation", "-liconv"]);
    }
    linker.arg("target/program.o");
    for pair in args.windows(2).filter(|p| p[0] == "--native") {
        linker.arg(&pair[1]);
    }
    let status = linker
        .args([lib, "-ldl", "-lpthread", "-lm", "-o", bin])
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("link".into());
    }
    println!("{} symbols -> {bin}", p.functions.len());
    Ok(())
}
fn main() {
    if let Err(e) = build() {
        eprintln!("{e}");
        std::process::exit(1)
    }
}

// Only a top-level "for" belongs to this vector, not one inside an element.
fn comprehension<'a>(tokens: impl Iterator<Item = &'a str>) -> Option<usize> {
    let mut depth = 0;
    for (i, t) in tokens.enumerate() {
        match t {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" if depth == 0 => break,
            ")" | "]" | "}" => depth -= 1,
            "," | ";" if depth == 0 => break,
            "for" if depth == 0 => return Some(i),
            _ => {}
        }
    }
    None
}

#[cfg(kani)]
#[kani::proof]
#[kani::unwind(7)]
fn comprehension_scope() {
    let a: bool = kani::any();
    let b: bool = kani::any();
    let stop: bool = kani::any();
    let inner = if a { "for" } else { "," };
    let close = if b { "]" } else { "x" };
    let separator = if stop { "," } else { "x" };
    let result = comprehension(["[", inner, close, separator, "for"].into_iter());
    assert_eq!(result, if b && !stop { Some(4) } else { None });
    kani::cover!(a && result.is_some());
    kani::cover!(!b && result.is_none());
    kani::cover!(b && stop);
}

fn known(op: &str) -> bool {
    include_str!("runtime.names").lines().any(|s| s == op)
}

fn quoted(b: &[u8], start: usize, depth: usize) -> Option<usize> {
    if depth > 96 {
        return None;
    }
    let mut n = start + 1;
    let mut braces = 0;
    while n < b.len() {
        if b[n] == 92 {
            n += 2;
            continue;
        }
        if braces == 0 && b[n] == 36 && b.get(n + 1) == Some(&36) {
            n += 2;
            continue;
        }
        if braces == 0 {
            if b[n] == b[start] {
                return Some(n + 1);
            }
            if b[n] == 36 && b.get(n + 1) == Some(&123) {
                braces = 1;
                n += 2;
                continue;
            }
        } else {
            match b[n] {
                34 | 39 => {
                    n = quoted(b, n, depth + 1)?;
                    continue;
                }
                123 => braces += 1,
                125 => braces -= 1,
                _ => {}
            }
        }
        n += 1;
    }
    None
}
fn decode_segment(s: &str) -> R<String> {
    let mut escaped = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            let t = it.next().ok_or("escape")?;
            if t == 'u' && it.clone().next() == Some('{') {
                it.next();
                let mut hex = String::new();
                loop {
                    let c = it.next().ok_or("unclosed Unicode escape")?;
                    if c == '}' {
                        break;
                    }
                    if !c.is_ascii_hexdigit() || hex.len() == 6 {
                        return Err("invalid Unicode escape".into());
                    }
                    hex.push(c);
                }
                let ch = u32::from_str_radix(&hex, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .ok_or("invalid Unicode character")?;
                for unit in ch.encode_utf16(&mut [0; 2]) {
                    escaped += &format!("\\u{unit:04x}");
                }
            } else if t == '0' {
                escaped.push_str("\\u0000");
            } else if t == 'x' {
                escaped.push_str("\\u00");
            } else {
                escaped.push(c);
                escaped.push(t)
            }
        } else if c.is_control() {
            escaped += &format!("\\u{:04x}", c as u32);
        } else {
            escaped.push(c)
        }
    }
    serde_json::from_str(&format!("\"{escaped}\"")).map_err(|e| e.to_string())
}
fn end_brace(s: &str) -> R<usize> {
    let mut n = 1;
    let mut depth = 1;
    let b = s.as_bytes();
    while n < b.len() {
        match b[n] {
            34 | 39 => {
                n = quoted(b, n, 0).ok_or("bad interpolated string")?;
                continue;
            }
            123 => depth += 1,
            125 => {
                depth -= 1;
                if depth == 0 {
                    return Ok(n);
                }
            }
            _ => {}
        }
        n += 1
    }
    Err("unterminated interpolation".into())
}
