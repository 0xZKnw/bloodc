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
    store: HashMap<String, (String, String, String)>,
    catch: String,
    loops: Vec<(String, String)>,
    constants: BTreeSet<String>,
    functions: HashMap<String, usize>,
    calls: Vec<(String, usize)>,
    prefixes: BTreeSet<String>,
    enums: BTreeSet<String>,
    services: HashMap<String, (String, usize)>,
    exports: HashMap<String, String>,
    bridges: String,
    header: String,
    test_filter: Option<String>,
    matches: Vec<String>,
    records: HashMap<String, Vec<(String, usize)>>,
    closures: Vec<String>,
    callbacks: BTreeSet<String>,
    numeric: bool,
    mutable_args: Vec<String>,
    mut_signatures: HashMap<String, Vec<bool>>,
    mut_calls: Vec<(String, Vec<bool>, usize)>,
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
            while n < b.len() && b[n].is_ascii_alphanumeric() {
                n += 1
            }
        } else if b[0].is_ascii_alphanumeric() || b[0] == 95 {
            while n < b.len() && (b[n].is_ascii_alphanumeric() || b[n] == 95) {
                n += 1
            }
        } else if [
            "=>", "->", "..", "??", "&&", "||", "|=", "&=", "*=", "-=", "==", "!=", "<=", ">=",
            "+=", "/=",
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
    fn ty(&mut self) -> R<()> {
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
    fn val(&mut self, s: &str) -> String {
        let v = format!("%{}", self.id());
        self.emit(&format!("{v} = {s}"));
        v
    }
    fn label(&mut self, l: &str) {
        self.emit(&format!("{l}:"))
    }
    fn jump(&mut self, l: &str) {
        self.emit(&format!("br label %{l}"))
    }
    fn branch(&mut self, c: &str, y: &str, n: &str) {
        let b = self.val(&format!("icmp ne i64 {c}, 0"));
        self.emit(&format!("br i1 {b}, label %{y}, label %{n}"))
    }
    fn save(&mut self, k: &str, v: &str) {
        self.vars.insert(k.into());
        self.emit(&format!("store i64 {v}, ptr %slot_{k}"))
    }
    fn load(&mut self, k: &str) -> String {
        let v = self.val(&format!("load i64, ptr %slot_{k}"));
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
        self.val(&format!(
            "call i64 @rt(ptr @{g}, i64 {}, i64 {}, i64 {})",
            args[0], args[1], args[2]
        ))
    }
    fn lit(&mut self, s: &str) -> String {
        self.rt(&format!(":{s}"), &[&s.len().to_string()])
    }
    fn field(&mut self, x: &str, k: &str) -> String {
        let key = self.lit(k);
        let v = self.rt("get", &[x, &key]);
        self.store.insert(v.clone(), ("set".into(), x.into(), key));
        v
    }
    fn put(&mut self, x: &str, k: &str, v: &str) {
        let key = self.lit(k);
        self.rt("set", &[x, &key, v]);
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
                self.var(k)
            };
            x = self.rt("concat", &[&x, &v]);
        }
        let v = self.lit(&decode_segment(s)?);
        Ok(self.rt("concat", &[&x, &v]))
    }
    fn var(&mut self, k: &str) -> String {
        if self.constants.contains(k) {
            self.calls.push((k.into(), 0));
            self.val(&format!("call i64 @b_{k}()"))
        } else {
            self.load(k)
        }
    }
    /// Precedence climbing with explicit control flow for lazy operators.
    fn value_block(&mut self) -> R<String> {
        self.need("{")?;
        loop {
            if self.at(0) == "if" {
                let mut j = 0;
                let mut level = 0;
                while self.at(j) != "" {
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
                    continue;
                }
            }
            if self.at(0) == "return" || self.at(0) == "fail" {
                self.stmt(false)?;
                self.eat(";");
                self.need("}")?;
                return Ok("0".into());
            }
            if self.at(0) == "let" {
                self.stmt(false)?;
                self.eat(";");
                continue;
            }
            let v = self.expr(0)?;
            if self.eat(";") && self.at(0) != "}" {
                continue;
            }
            self.need("}")?;
            return Ok(v);
        }
    }
    fn expr(&mut self, min: u8) -> R<String> {
        let mut z = self.take()?;
        if z.as_bytes()[0].is_ascii_digit() {
            z = z.replace('_', "")
        }
        while !self.vars.contains(&z) && self.prefixes.contains(&z) && self.eat(".") {
            z += ".";
            z += &self.take()?;
        }
        if !self.vars.contains(&z) {
            let local = format!("{}.{z}", self.scope);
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
        let mut x = match z.as_str() {
            _ if z
                .rsplit_once('.')
                .is_some_and(|(tag, _)| self.enums.contains(tag))
                && self.at(0) != "(" =>
            {
                let tag = self.lit(&z);
                if self.at(0) == "{"
                    && self
                        .at(1)
                        .starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                    && !matches!(self.at(1), "return" | "let" | "fail" | "break" | "continue")
                    && matches!(self.at(2), ":" | "," | "}")
                {
                    self.i += 1;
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
                let a = self.expr(9)?;
                self.rt("neg", &[&a])
            }
            _ if z.as_bytes()[0].is_ascii_digit() && z.contains('.') => {
                let d = z.parse::<f64>().map_err(|_| "float")?;
                self.rt("float", &[&d.to_bits().to_string()])
            }

            "|" => self.closure()?,
            _ if self.callbacks.contains(&z) && self.eat("(") => {
                let env = self.load(&z);
                let tag = self.rt("index", &[&env, "0"]);
                let arg = self.expr(0)?;
                self.need(")")?;
                self.val(&format!("call i64 @apply(i64 {tag}, i64 {env}, i64 {arg})"))
            }
            _ if self.services.contains_key(&z) => self.service_call(&z)?,
            "move" | "mut" | "try" => self.expr(10)?,
            "!" => {
                let v = self.expr(10)?;
                self.cmp("eq", &v, "0")
            }
            "false" => "0".into(),
            "true" => "1".into(),
            "(" if self.at(0) == "try" && self.at(1) != "{" => {
                self.i += 1;
                let v = self.expr(0)?;
                self.need(")")?;
                if self.at(0) == "is" && self.at(1) == "." && matches!(self.at(2), "Err" | "Ok") {
                    let ok = self.at(2) == "Ok";
                    self.i += 3;
                    let err = self.rt("catch", &[]);
                    self.cmp(if ok { "eq" } else { "ne" }, &err, "0")
                } else {
                    v
                }
            }
            "(" if self.eat(")") => "0".into(),
            "(" => {
                let e = self.expr(0)?;
                self.need(")")?;
                e
            }
            "." => {
                let k = self.take()?;
                match k.as_str() {
                    "None" => "-1".into(),
                    "Some" => self.expr(10)?,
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
                let a = self.rt("list", &[]);
                while !self.eat("]") {
                    let comp = (0..)
                        .take_while(|n| !matches!(self.at(*n), "" | "]" | "," | ";"))
                        .find(|n| self.at(*n) == "for");
                    if let Some(offset) = comp {
                        let start = self.i;
                        self.i += offset + 1;
                        let k = self.take()?;
                        self.need("in")?;
                        let it = self.expr(0)?;
                        self.need("]")?;
                        let end = self.i;
                        self.i = start;
                        let h = self.iter(&k, &it);
                        let v = self.expr(0)?;
                        self.rt("push", &[&a, &v]);
                        self.end_iter(h);
                        self.i = end;
                        break;
                    }
                    let v = self.expr(0)?;
                    if self.eat(";") {
                        let n = self.expr(0)?;
                        self.need("]")?;
                        if v != "0" {
                            return Ok(self.rt("repeat", &[&v, &n]));
                        }
                        return Ok(self.rt("bytes", &[&n]));
                    }
                    self.rt("push", &[&a, &v]);
                    if !self.eat(",") {
                        self.need("]")?;
                        break;
                    }
                }
                a
            }
            "if" => {
                let c = self.expr(0)?;
                let y = self.id();
                let n = self.id();
                let end = self.id();
                self.branch(&c, &y, &n);
                self.label(&y);
                let v = self.value_block()?;
                self.save(&end, &v);
                self.jump(&end);
                self.label(&n);
                self.need("else")?;
                let v = if self.at(0) == "if" {
                    self.expr(0)?
                } else {
                    self.value_block()?
                };
                self.save(&end, &v);
                self.jump(&end);
                self.label(&end);
                self.load(&end)
            }
            "match" => {
                let v = self.expr(0)?;
                self.need("{")?;
                let end = self.id();
                while !self.eat("}") {
                    let c = self.arm(&v)?;
                    self.need("=>")?;
                    let y = self.id();
                    let n = self.id();
                    self.branch(&c, &y, &n);
                    self.label(&y);
                    let e = if self.eat("fail") {
                        let v = self.expr(0)?;
                        self.abort(&v);
                        "0".into()
                    } else {
                        self.expr(0)?
                    };
                    self.save(&end, &e);
                    self.jump(&end);
                    self.label(&n);
                    self.eat(",");
                }
                let message = self.lit("non-exhaustive match");
                self.rt("fatal", &[&message]);
                self.emit("unreachable");
                self.label(&end);
                self.load(&end)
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
            _ if z.starts_with("0x") => u64::from_str_radix(z[2..].split('u').next().unwrap(), 16)
                .map_err(|_| "hex")?
                .to_string(),
            _ if z.as_bytes()[0].is_ascii_digit() => z.split(['u', 'i']).next().unwrap().into(),
            _ if matches!(z.as_str(), "std" | "Vec" | "Map" | "Set") => {
                let mut k = z;
                while self.eat(".") {
                    k += ".";
                    k += &self.take()?
                }
                if matches!(
                    k.as_str(),
                    "Vec.with_capacity" | "Vec.new" | "Map.new" | "Set.new"
                ) && self.at(0) == "<"
                {
                    self.skip("<", ">")?;
                }
                let mut schema = None;
                if matches!(
                    k.as_str(),
                    "std.json.decode" | "std.json.encode" | "std.json.decode_bytes"
                ) && self.at(0) == "<"
                {
                    let start = self.i + 1;
                    self.skip("<", ">")?;
                    let ty = self.t[start..self.i - 1]
                        .iter()
                        .map(|x| x.0.as_str())
                        .collect::<String>();
                    if ty == "std.json.Value" && k == "std.json.decode" {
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
                if k == "std.json.Value.Null" {
                    "-1".into()
                } else if k.starts_with("std.sys.IoKind.") {
                    self.lit(k.rsplit('.').next().unwrap())
                } else if matches!(k.as_str(), "std.os.AT_SYMLINK_NOFOLLOW" | "std.os.AT_FDCWD") {
                    self.rt(&k, &[])
                } else if k.starts_with("std.sys.FileKind.") {
                    self.lit(&k[17..])
                } else if k == "std.f64.PI" {
                    self.rt("float", &[&std::f64::consts::PI.to_bits().to_string()])
                } else {
                    self.need("(")?;
                    let mut a = self.args()?;
                    if let Some(s) = schema {
                        a.push(s)
                    }
                    if k == "std.json.put_f64" && a.len() == 3 {
                        let n = self.rt("format_float", &[&a[0], &a[2]]);
                        let (_, var, _) = self.store.get(&a[1]).ok_or("float offset")?.clone();
                        self.save(&var, &n);
                        return Ok(n);
                    }
                    if k == "std.text.find_byte_in" && a.len() == 4 {
                        let tail = a.pop().unwrap();
                        let end = a.pop().unwrap();
                        let start = a.pop().unwrap();
                        let range = self.rt("bounds", &[&start, &end]);
                        a.push(range);
                        a.push(tail);
                    }

                    if a.len() > 3 || !known(&k) {
                        return Err(format!("unsupported primitive {k}/{}", a.len()));
                    }
                    self.rt(&k, &a.iter().map(String::as_str).collect::<Vec<_>>())
                }
            }
            _ if self.eat("(") => {
                if matches!(z.as_str(), "attributes" | "execute_plan") {
                    let a = self.args()?;
                    if a.len() > 3 {
                        return Err("runtime arguments".into());
                    }
                    self.rt(&z, &a.iter().map(String::as_str).collect::<Vec<_>>())
                } else {
                    let mut a = vec![];
                    let mut resets = vec![];
                    let mut modes = vec![];
                    let call_line = self.t[self.i - 1].1;
                    while !self.eat(")") {
                        let mutable = self.eat("mut");
                        modes.push(mutable);
                        let v = self.expr(0)?;
                        if mutable {
                            let cell = self.rt("ref", &[&v]);
                            let loc = self.store.get(&v).ok_or("mutable location")?.clone();
                            resets.push((cell.clone(), loc));
                            a.push(cell)
                        } else {
                            a.push(v)
                        }
                        if !self.eat(",") {
                            self.need(")")?;
                            break;
                        }
                    }
                    self.calls.push((z.clone(), a.len()));
                    self.mut_calls.push((z.clone(), modes, call_line));
                    let result = self.val(&format!(
                        "call i64 @b_{z}({})",
                        a.iter()
                            .map(|x| format!("i64 {x}"))
                            .collect::<Vec<_>>()
                            .join(",")
                    ));
                    for (cell, (op, k, b)) in resets {
                        let val = self.rt("deref", &[&cell]);
                        if op == "var" {
                            self.save(&k, &val)
                        } else {
                            self.rt(&op, &[&k, &b, &val]);
                        }
                    }
                    result
                }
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
                let id = self.val(&format!("call i64 @b_{z}()"));
                while !self.eat("}") {
                    let k = self.take()?;
                    let v = if self.eat(":") {
                        self.expr(0)?
                    } else {
                        self.load(&k)
                    };
                    self.put(&id, &k, &v);
                    if !self.eat(",") {
                        self.need("}")?;
                        break;
                    }
                }
                id
            }
            _ => self.var(&z),
        };
        loop {
            if self.eat("?") {
                self.check();
                continue;
            }
            if self.eat("[") {
                let idx = self.expr(2)?;
                if self.eat("..") {
                    let n = self.expr(0)?;
                    x = self.rt("slice", &[&x, &idx, &n])
                } else {
                    let v = self.rt("index", &[&x, &idx]);
                    self.store.insert(v.clone(), ("assign".into(), x, idx));
                    x = v
                }
                self.need("]")?;
                continue;
            }
            if self.eat(".") {
                let mut m = self.take()?;
                if self.eat("(") {
                    if matches!(m.as_str(), "sort_by" | "sort_unstable_by") && self.at(0) == "|" {
                        self.sort_by(&x, false)?;
                        continue;
                    }
                    if m == "push_str_range" {
                        let a = self.args()?;
                        if a.len() != 3 {
                            return Err("push_str_range".into());
                        }
                        let part = self.rt("slice", &[&a[0], &a[1], &a[2]]);
                        x = self.rt("push_bytes", &[&x, &part]);
                        continue;
                    }
                    if m == "sort_by_key" && self.at(0) == "|" {
                        self.sort_by(&x, true)?;
                        continue;
                    }
                    if m == "get" {
                        m = "lookup".into()
                    }
                    let mut a = self.args()?;
                    a.insert(0, x.clone());
                    if !matches!(m.as_str(), "view_of") {
                        if a.len() > 3 || !known(&m) {
                            return Err(format!("unsupported method {m}/{}", a.len()));
                        }
                        x = self.rt(&m, &a.iter().map(String::as_str).collect::<Vec<_>>())
                    }
                } else {
                    x = if m == "len" {
                        self.rt("length", &[&x])
                    } else {
                        self.field(&x, &m)
                    }
                }
                continue;
            }
            if matches!(self.at(0), ">" | "<") && self.at(1) == self.at(0) && min <= 6 {
                let op = if self.at(0) == ">" { "lshr" } else { "shl" };
                self.i += 2;
                let y = self.expr(7)?;
                x = self.val(&format!("{op} i64 {x}, {y}"));
                continue;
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
            let op = self.take()?;
            if op == "is"
                && self.at(0) == "."
                && matches!(self.at(1), "List" | "Object" | "Bool")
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
            if op == "is" && self.at(0) == "std" && self.at(2) == "Option" {
                self.i += 3;
            }
            if op == "is" && self.at(1) == "Some" {
                if self.at(2) == "{" {
                    self.i += 3;
                    let k = self.take()?;
                    self.need("}")?;
                    if k != ".." {
                        self.save(&k, &x)
                    }
                    x = self.cmp("ne", &x, "-1");
                    continue;
                }
                self.i += 2;
                self.need("(")?;
                let k = self.take()?;
                self.need(")")?;
                self.save(&k, &x);
                x = self.cmp("ne", &x, "-1");
                continue;
            }
            if matches!(op.as_str(), "??" | "||" | "&&") {
                let end = self.id();
                let rhs = self.id();
                self.save(&end, &x);
                if op == "??" {
                    let none = self.cmp("eq", &x, "-1");
                    self.branch(&none, &rhs, &end)
                } else if op == "||" {
                    self.branch(&x, &end, &rhs)
                } else {
                    self.branch(&x, &rhs, &end)
                }
                self.label(&rhs);
                let fail = self.eat("fail");
                let v = self.expr(prec + 1)?;
                if fail {
                    self.abort(&v)
                } else {
                    self.save(&end, &v)
                }
                self.jump(&end);
                self.label(&end);
                x = self.load(&end);
                continue;
            }
            let y = self.expr(prec + 1)?;
            if self.numeric
                && matches!(op.as_str(), "+" | "-" | "*" | "/" | "<" | ">" | "<=" | ">=")
            {
                x = self.rt(&op, &[&x, &y]);
                continue;
            }
            x = match op.as_str() {
                "==" | "is" => self.rt("eq", &[&x, &y]),
                "!=" => {
                    let v = self.rt("eq", &[&x, &y]);
                    self.cmp("eq", &v, "0")
                }
                "<" | ">" | "<=" | ">=" => self.cmp(
                    match op.as_str() {
                        "<" => "ult",
                        ">" => "ugt",
                        "<=" => "ule",
                        _ => "uge",
                    },
                    &x,
                    &y,
                ),
                ".." => self.rt("range", &[&x, &y]),
                _ => self.val(&format!(
                    "{} i64 {x}, {y}",
                    match op.as_str() {
                        "+" => "add",
                        "-" => "sub",
                        "*" => "mul",
                        "/" => "udiv",
                        "%" => "urem",
                        "^" => "xor",
                        "|" => "or",
                        _ => "and",
                    }
                )),
            };
        }
        Ok(x)
    }
    fn iter(&mut self, k: &str, it: &str) -> String {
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
        self.save(k, &v);
        let next = self.val(&format!("add i64 {i}, 1"));
        self.save(&idx, &next);
        self.loops.push((top, done.clone()));
        done
    }
    fn end_iter(&mut self, done: String) {
        let (top, _) = self.loops.pop().unwrap();
        self.jump(&top);
        self.label(&done)
    }
    fn write_back(&mut self) {
        for arg in self.mutable_args.clone() {
            let v = self.load(&arg);
            self.rt("update", &[&format!("%arg_{arg}"), &v]);
        }
    }
    fn ret(&mut self, v: &str) {
        self.write_back();
        self.rt("leave", &[]);
        self.emit(&format!("ret i64 {v}"));
        let dead = self.id();
        self.label(&dead)
    }
    fn block(&mut self, tail: bool) -> R<()> {
        self.need("{")?;
        while !self.eat("}") {
            self.stmt(tail)?;
            self.eat(";");
        }
        Ok(())
    }
    fn arm(&mut self, v: &str) -> R<String> {
        let mut tag = self.at(0).to_owned();
        let mut off = 1;
        while !self.enums.contains(&tag) && self.at(off) == "." {
            tag += ".";
            tag += self.at(off + 1);
            off += 2;
        }
        if self.enums.contains(&tag) && self.at(off) == "." {
            self.i += off + 1;
            let id = self.take()?;
            let actual = self.rt("variant", &[v]);
            let expected = self.lit(&format!("{tag}.{id}"));
            if self.eat("{") {
                while !self.eat("}") {
                    let k = self.take()?;
                    if k != ".." {
                        let x = self.field(v, &k);
                        self.save(&k, &x);
                    }
                    self.eat(",");
                }
            }
            return Ok(self.rt("eq", &[&actual, &expected]));
        }

        if self.eat("_") {
            return Ok("1".into());
        }
        if self.at(0) == "." && self.at(1) == "Some" && self.at(2) == "(" {
            self.i += 3;
            let name = self.take()?;
            self.need(")")?;
            self.save(&name, v);
            return Ok(self.cmp("ne", v, "-1"));
        }
        let k = self.expr(0)?;
        Ok(self.rt("eq", &[v, &k]))
    }
    fn stmt(&mut self, tail: bool) -> R<()> {
        if self.eat("assert") {
            let l = self.t[self.i - 1].1;
            let v = self.expr(0)?;
            if !matches!(self.at(0), ";" | "}" | "0u8") && self.t[self.i].1 == self.t[self.i - 1].1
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
        if self.eat("provide") {
            self.skip("{", "}")?;
            return self.block(tail);
        }
        if self.eat("defer") {
            self.need("{")?;
            self.need("let")?;
            self.need("_")?;
            self.need("=")?;
            self.need("try")?;
            self.need("std")?;
            self.need(".")?;
            self.need("sys")?;
            self.need(".")?;
            self.need("Fs")?;
            self.need(".")?;
            if !self.eat("close") && !self.eat("remove_tree") {
                return Err("unsupported defer".into());
            }
            self.need("(")?;
            let id = self.expr(0)?;
            self.need(")")?;
            self.need("}")?;
            self.rt("defer", &[&id]);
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
            let c = self.expr(0)?;
            let y = self.id();
            let n = self.id();
            let end = self.id();
            self.branch(&c, &y, &n);
            self.label(&y);
            self.block(yields)?;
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
            self.label(&end);
            return Ok(());
        }
        if self.eat("while") || self.eat("loop") {
            let cond = self.t[self.i - 1].0 == "while";
            let top = self.id();
            let body = self.id();
            let end = self.id();
            self.jump(&top);
            self.label(&top);
            let c = if cond { self.expr(0)? } else { "1".into() };
            self.branch(&c, &body, &end);
            self.label(&body);
            self.loops.push((top, end.clone()));
            self.block(false)?;
            self.end_iter(end);
            return Ok(());
        }
        if self.eat("for") {
            let k = self.take()?;
            if self.eat(":") {
                self.ty()?;
            }
            self.need("in")?;
            let it = self.expr(0)?;
            let h = self.iter(&k, &it);
            self.block(false)?;
            self.end_iter(h);
            return Ok(());
        }
        if self.eat("break") || self.eat("continue") {
            let (top, end) = self.loops.last().ok_or("loop")?.clone();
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
            while !self.eat("}") {
                let c = self.arm(&v)?;
                self.need("=>")?;
                let y = self.id();
                let n = self.id();
                self.branch(&c, &y, &n);
                self.label(&y);
                if self.at(0) == "{" {
                    self.block(yields)?
                } else {
                    if yields {
                        let v = self.expr(0)?;
                        self.ret(&v)
                    } else {
                        self.stmt(false)?
                    }
                }
                self.jump(&end);
                self.label(&n);
                self.eat(",");
            }
            self.jump(&end);
            self.label(&end);
            return Ok(());
        }
        if self.eat("return") {
            let v = if self.at(0) == "}" {
                "0".into()
            } else {
                self.expr(0)?
            };
            self.ret(&v);
            return Ok(());
        }
        if self.eat("fail") {
            let e = self.expr(0)?;
            self.abort(&e);
            return Ok(());
        }
        let mut lhs = None;
        let mut bytes = false;
        if self.eat("let") {
            self.eat("mut");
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
            let name = self.take()?;
            if self.eat("{") {
                let mut f = vec![];
                while !self.eat("}") {
                    let k = self.take()?;
                    if k != ".." {
                        f.push(k)
                    }
                    self.eat(",");
                }
                self.need("=")?;
                let obj = self.expr(0)?;
                for k in f {
                    let v = self.field(&obj, &k);
                    self.save(&k, &v)
                }
                return Ok(());
            }
            if self.eat(":") {
                bytes = self.at(0) == "Vec" && self.at(2) == "u8";
                self.ty()?
            }
            self.need("=")?;
            lhs = Some(name)
        }
        if self.at(0) == "try" && self.at(1) == "{" {
            self.i += 1;
            let end = self.id();
            let catch = self.id();
            let old = std::mem::replace(&mut self.catch, catch.clone());
            if let Some(k) = &lhs {
                let v = self.value_block()?;
                self.save(k, &v);
            } else {
                self.block(tail)?
            }
            self.catch = old;
            self.jump(&end);
            self.label(&catch);
            self.need("catch")?;
            self.need("{")?;
            let e = self.rt("catch", &[]);
            self.save("e", &e);
            while !self.eat("}") {
                let mut typ = self.take()?;
                while self.eat(".") {
                    typ = self.take()?
                }
                let next = self.id();
                if typ == "Invalid" {
                    let why = self.field(&e, "why");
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
                        self.save(&k, &v);
                        self.eat(",");
                    }
                }
                self.need("=>")?;
                if self.at(0) == "{" {
                    self.block(tail)?
                } else if self.at(0) == "fail" && self.at(1) == "std" {
                    while self.at(0) != "," || self.at(1) != "}" {
                        self.take()?;
                    }
                    self.abort(&e)
                } else if lhs.is_some() && !matches!(self.at(0), "fail" | "return") {
                    let v = self.expr(0)?;
                    self.save(lhs.as_ref().unwrap(), &v)
                } else if tail && self.at(0) != "fail" && self.at(0) != "return" {
                    let v = self.expr(0)?;
                    self.ret(&v)
                } else {
                    self.stmt(false)?
                }
                self.jump(&end);
                self.label(&next);
                self.eat(",");
            }
            self.abort(&e);
            self.jump(&end);
            self.label(&end);
            return Ok(());
        }
        let v = if bytes && self.at(0) == "[" && self.at(1) == "]" {
            self.i += 2;
            self.rt("bytes", &["0"])
        } else {
            self.expr(0)?
        };
        if let Some(k) = lhs {
            self.save(&k, &v)
        } else if matches!(self.at(0), "=" | "+=" | "-=" | "/=" | "*=" | "|=" | "&=") {
            let op = self.take()?;
            let rhs = self.expr(0)?;
            let val = if op == "=" {
                rhs
            } else if self.numeric && !matches!(op.as_str(), "|=" | "&=") {
                self.rt(&op[..1], &[&v, &rhs])
            } else {
                let instr = match op.as_str() {
                    "+=" => "add",
                    "-=" => "sub",
                    "*=" => "mul",
                    "|=" => "or",
                    "&=" => "and",
                    _ => "udiv",
                };
                self.val(&format!("{instr} i64 {v}, {rhs}"))
            };
            let (m, a, b) = self.store.get(&v).ok_or("assignment target")?.clone();
            if m == "var" {
                let val = if self.u32s.contains(&a) {
                    self.val(&format!("and i64 {val}, 4294967295"))
                } else {
                    val
                };
                self.save(&a, &val)
            } else {
                self.rt(&m, &[&a, &b, &val]);
            }
        } else if tail && self.at(0) == "}" {
            self.ret(&v)
        }
        Ok(())
    }
    fn start(&mut self) {
        self.callbacks.clear();
        self.vars.clear();
        self.mutable_args.clear();
        self.u32s.clear();
        self.store.clear();
        self.body.clear();
        self.catch = self.id();
        self.rt("enter", &[]);
    }
    /// Hoist local storage to function entry, including loop temporaries.
    fn finish(&mut self, k: &str, args: Vec<String>) -> R<()> {
        self.mut_signatures.insert(
            k.into(),
            args.iter().map(|x| self.mutable_args.contains(x)).collect(),
        );
        if self.functions.insert(k.into(), args.len()).is_some() {
            return Err(format!("duplicate {k}"));
        }
        self.jump(&self.catch.clone());
        self.label(&self.catch.clone());
        self.write_back();
        self.rt("leave", &[]);
        self.emit("ret i64 0");
        self.out += &format!(
            "define i64 @b_{k}({}) {{\n",
            args.iter()
                .map(|a| format!("i64 %arg_{a}"))
                .collect::<Vec<_>>()
                .join(",")
        );
        for v in &self.vars {
            self.out += &format!("%slot_{v} = alloca i64\nstore i64 0, ptr %slot_{v}\n")
        }
        self.out += &self.body;
        self.out += "}\n";
        Ok(())
    }
    fn module(&mut self) -> R<()> {
        while self.at(0) != "" {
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
                    let k = self.take()?;
                    self.need(":")?;
                    let bytes = self.at(0) == "Vec" && self.at(2) == "u8";
                    self.ty()?;
                    if self.eat("=") {
                        let v = if bytes && self.at(0) == "[" && self.at(1) == "]" {
                            self.i += 2;
                            self.rt("bytes", &["0"])
                        } else {
                            self.expr(0)?
                        };
                        self.put(&o, &k, &v)
                    }
                    self.eat(",");
                }
                self.ret(&o);
                self.finish(&name, vec![])?;
                continue;
            }
            self.eat("pub");
            self.need("fn")?;
            self.numeric = self.t.iter().any(|(s, _)| {
                matches!(s.as_str(), "f32" | "f64")
                    || s.starts_with(|c: char| c.is_ascii_digit()) && s.contains('.')
            });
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
                    self.save(&k, &v)
                } else {
                    self.save(&k, &format!("%arg_{k}"))
                }
                if self.at(1) == "u32" {
                    self.u32s.insert(k.clone());
                }
                self.need(":")?;
                if self.eat("|") {
                    self.need("u64")?;
                    self.need("|")?;
                    self.need("->")?;
                    self.need("Ordering")?;
                    self.callbacks.insert(k.clone());
                } else {
                    self.ty()?;
                }
                args.push(k);
                self.eat(",");
            }
            let value = self.eat("->");
            if value {
                self.ty()?
            }
            while self.eat("needs") || self.eat("fails") {
                self.skip("{", "}")?
            }
            self.block(value)?;
            self.finish(&name, args)?;
        }
        Ok(())
    }
}
mod closure;
mod project;
mod schema;
mod service;
mod shared;
mod sort;
fn build() -> R<()> {
    let mut p = P::default();
    p.enums.insert("Ordering".into());
    p.prefixes.insert("Ordering".into());

    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" {
        println!("bloodc <file-or-directory> [--entry namespace.main | --driver file.blood | --lib fn1,fn2 | --shared export1,export2 | --test filter] [--static] [--check]");
        return Ok(());
    }
    let mut modes = 0;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--entry" | "--lib" | "--driver" | "--shared" | "--test" => {
                modes += 1;
                i += 1;
                if i == args.len() || args[i].starts_with("--") {
                    return Err("missing argument".into());
                }
            }
            "--static" | "--check" => (),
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
    project::compile(&mut p, Path::new(dir), extra)?;
    let shared = args.iter().any(|s| s == "--shared");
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
    if !libmode && !p.functions.contains_key("main") {
        return Err("missing main".into());
    }
    let mut ir = format!(
        "declare i64 @rt(ptr, i64, i64, i64)\ndeclare i32 @blood_exit(i64)\n{}{}\n",
        p.globals, p.out
    );
    ir += &p.dispatch();
    if !libmode {
        ir+="define i32 @main() {\n%r = call i64 @b_main()\n%exit = call i32 @blood_exit(i64 %r)\nret i32 %exit\n}\n";
    }
    if shared {
        ir = ir.replace("define i64 @b_", "define internal i64 @b_");
        ir += shared::DECL;
        ir += &p.bridges;
    }
    if args.iter().any(|s| s == "--check") {
        llvm::verify(&ir)?;
        println!("{} symbols checked", p.functions.len());
        return Ok(());
    }
    fs::create_dir_all("target").map_err(|e| e.to_string())?;
    fs::write("target/program.ll", &ir).map_err(|e| e.to_string())?;
    llvm::object(&ir)?;
    if libmode && !shared {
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
    let status = linker
        .args([
            "target/program.o",
            lib,
            "-ldl",
            "-lpthread",
            "-lm",
            "-o",
            bin,
        ])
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
            } else if t == 'x' {
                escaped.push_str("\\u00");
            } else {
                escaped.push(c);
                escaped.push(t)
            }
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
