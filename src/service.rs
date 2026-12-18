// Link selected external service declarations to the Unix adapter. This
// resolves the quoted foreign symbol; the service and method names are local.
use super::*;
impl P {
    pub fn service(&mut self, tokens: &[(String, usize)]) {
        let Some((service, _)) = tokens.first() else {
            return;
        };
        let mut i = 2;
        while i + 3 < tokens.len() {
            if tokens[i].0 == "@" && tokens[i + 1].0 == "target" {
                while i < tokens.len() && tokens[i].0 != ")" {
                    i += 1;
                }
                i += 1;
                continue;
            }
            if tokens[i].0 != "fn" {
                break;
            }
            let key = format!("{service}.{}", tokens[i + 1].0);
            let Some(end) = tokens[i..].iter().position(|t| t.0 == ";").map(|n| n + i) else {
                return;
            };
            if end >= i + 4 && tokens[end - 2].0 == "=" {
                let foreign = tokens[end - 1].0.trim_matches('"');
                if let Some(signature) = host_signature(foreign) {
                    self.prefixes.insert(service.clone());
                    self.services
                        .insert(key, (foreign.into(), signature.len() - 1));
                    i = end + 1;
                    continue;
                }
                let arity = match foreign {
                    "read" if tokens[i..end].iter().filter(|t| t.0 == ":").count() == 2 => 2,
                    "clearenv" => 0,
                    "llistxattr" | "execvp" | "umount2" | "dup2" | "chmod" | "symlink" | "link" => {
                        2
                    }
                    "utimensat" => 4,
                    "arc4random" | "getuid" | "getgid" | "fork" => 0,
                    "pipe" | "close" | "chdir" | "umask" | "_exit" | "unshare" | "chroot" => 1,
                    "setpgid"
                    | "kill"
                    | "sethostname"
                    | "posix_spawn_file_actions_addclosefrom_np"
                    | "posix_spawn_file_actions_addinherit_np" => 2,
                    "lgetxattr" | "socket" | "syscall" | "ioctl" | "setenv" | "lchown"
                    | "fcntl" | "open" | "renamex_np" | "poll" | "read" | "execve" | "waitpid" => 3,
                    "write" => {
                        if tokens[i..end].iter().any(|t| t.0 == "mut") {
                            3
                        } else {
                            2
                        }
                    }
                    "send" | "waitid" | "socketpair" | "sandbox_init_with_parameters" => 4,
                    "mount" | "prctl" | "renameat2" => 5,
                    _ => {
                        i = end + 1;
                        continue;
                    }
                };
                if tokens[i..end].iter().filter(|t| t.0 == ":").count() == arity {
                    self.prefixes.insert(service.clone());
                    let prefix = if tokens[i..end].iter().any(|t| t.0 == "fails") {
                        "checked."
                    } else {
                        ""
                    };
                    self.services
                        .insert(key, (format!("unix.{prefix}{foreign}"), arity));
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
        if let Some((service, _)) = key.rsplit_once('.') {
            self.require_service(
                self.service_owners
                    .get(service)
                    .map_or(service, String::as_str),
            )?;
        }
        if let Some(signature) = host_signature(&op) {
            return self.host_call(&op, &signature, args);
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
                "Number" => "is_number",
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
                ("Number", "value") => {
                    let name = if self.eat(":") { self.take()? } else { field };
                    let number = self.rt("json_number", &[value]);
                    self.save(&name, &number)
                }
                ("List", "items") | ("Bool", "value") => {
                    let name = if self.eat(":") { self.take()? } else { field };
                    self.save(&name, value)
                }
                ("Object", "keys" | "values") => {
                    let vec = self.rt(
                        if field == "keys" {
                            "object_keys"
                        } else {
                            "object_values"
                        },
                        &[value],
                    );
                    let name = if self.eat(":") { self.take()? } else { field };
                    self.save(&name, &vec)
                }
                _ => return Err(format!("unknown pattern field {field}")),
            }
            self.eat(",");
        }
        Ok(ok)
    }
}

// The native host is supplied explicitly by the link command. Resolve the
// calling convention from the trusted ABI, never from a guest type annotation.
fn host_signature(symbol: &str) -> Option<Vec<&'static str>> {
    include_str!("host.abi").lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next()? == symbol).then(|| words.collect())
    })
}
impl P {
    fn host_call(&mut self, symbol: &str, signature: &[&str], args: Vec<String>) -> R<String> {
        let mut types = vec![];
        let mut params = vec![];
        let mut buffers = vec![];
        for (kind, arg) in signature[1..].iter().zip(args) {
            match *kind {
                "cstr" | "argv" => {
                    let many = u8::from(*kind == "argv");
                    let data = self.val(&format!("call ptr @bc_strings(i64 {arg},i32 {many})"));
                    types.push("ptr");
                    params.push(format!("ptr {data}"));
                    buffers.push(format!("call void @bc_free_strings(ptr {data},i32 {many})"));
                }
                "in" | "out" => {
                    let n = self.rt("len", &[&arg]);
                    let data = self.val(&format!("call ptr @bc_buffer(i64 {arg})"));
                    types.extend(["ptr", "i64"]);
                    params.extend([format!("ptr {data}"), format!("i64 {n}")]);
                    let dst = if *kind == "out" { arg } else { "-1".into() };
                    buffers.push(format!(
                        "call void @bc_release(ptr {data},i64 {n},i64 {dst})"
                    ));
                }
                "i32" | "u32" => {
                    let raw = self.rt("raw", &[&arg]);
                    let v = self.val(&format!("trunc i64 {raw} to i32"));
                    types.push("i32");
                    params.push(format!("i32 {v}"));
                }
                "i64" | "u64" => {
                    let v = self.rt("raw", &[&arg]);
                    types.push("i64");
                    params.push(format!("i64 {v}"));
                }
                _ => return Err(format!("invalid native signature for {symbol}")),
            }
        }
        let ret = signature[0];
        self.imports
            .insert(format!("declare {ret} @{symbol}({})\n", types.join(",")));
        let call = format!("call {ret} @{symbol}({})", params.join(","));
        let v = if ret == "void" {
            self.emit(&call);
            String::new()
        } else {
            self.val(&call)
        };
        let copy = if ret == "ptr" {
            Some(self.val(&format!("call i64 @bc_string_result(ptr {v})")))
        } else {
            None
        };
        for cleanup in buffers {
            self.emit(&cleanup);
        }
        if let Some(copy) = copy {
            return Ok(copy);
        }
        if ret == "void" {
            return Ok("0".into());
        }
        let result = if ret == "i32" {
            self.val(&format!("sext i32 {v} to i64"))
        } else {
            v
        };
        Ok(self.val(&format!("call i64 @bc_host_result(i64 {result})")))
    }
}
