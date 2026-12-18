// Index top-level declarations, then lower only symbols reachable from main.
// The source path and original token positions survive the indexing pass.
use super::*;
use std::path::PathBuf;
pub(super) type Tok = (String, usize);
#[derive(Clone)]
struct Unit {
    private: bool,
    scope: String,
    path: PathBuf,
    tokens: Vec<Tok>,
}
pub(super) fn gather(path: &Path, paths: &mut Vec<PathBuf>, manifest: bool) -> R<()> {
    if path.is_file() {
        paths.push(path.to_owned());
        return Ok(());
    }
    for ent in fs::read_dir(path).map_err(|e| e.to_string())? {
        let ent = ent.map_err(|e| e.to_string())?;
        let p = ent.path();
        if ent.file_type().map_err(|e| e.to_string())?.is_symlink() {
            continue;
        }
        if p.is_dir() {
            if !matches!(
                ent.file_name().to_str(),
                Some("target" | "node_modules" | ".git")
            ) && (!manifest || !p.join("package.blood").is_file())
            {
                gather(&p, paths, manifest)?;
            }
        } else if p.extension().and_then(|x| x.to_str()) == Some("blood") {
            paths.push(p)
        }
    }
    Ok(())
}
fn index(path: &Path, defs: &mut HashMap<String, Vec<Unit>>, p: &mut P) -> R<()> {
    let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let tokens = scan(&src)?.t;
    let mut scope = String::new();
    if tokens[0].0 == "namespace" {
        scope = tokens[1].0.clone();
        let mut j = 2;
        while tokens.get(j).is_some_and(|x| x.0 == ".") {
            scope += ".";
            scope += &tokens[j + 1].0;
            j += 2;
        }
    }
    let mut depth = 0i32;
    let mut export = None;
    let mut i = 0;
    while i + 1 < tokens.len() {
        let k = tokens[i].0.as_str();
        if k == "{" {
            depth += 1
        }
        if k == "}" {
            depth -= 1
        }
        if depth == 0 && k == "@" && tokens[i + 1].0 == "export" && i + 4 < tokens.len() {
            export = Some(tokens[i + 3].0.trim_matches('"').to_string());
        }
        if depth == 0
            && k == "test"
            && p.test_filter
                .as_ref()
                .is_some_and(|filter| tokens[i + 1].0.contains(filter))
        {
            let name = &tokens[i + 1].0;
            let seeded = tokens.get(i + 2..i + 7).is_some_and(|ts| {
                ts.iter()
                    .map(|t| t.0.as_str())
                    .eq(["(", "seed", ":", "u64", ")"])
            });
            let body = i + if seeded { 7 } else { 2 };
            if tokens.get(body).is_none_or(|t| t.0 != "{") {
                return Err("unsupported test signature".into());
            }
            let l = tokens[i].1;
            let mut j = body + 1;
            let mut braces = 1;
            while j < tokens.len() && braces != 0 {
                match tokens[j].0.as_str() {
                    "{" => braces += 1,
                    "}" => braces -= 1,
                    _ => {}
                }
                j += 1;
            }
            if braces != 0 {
                return Err("unclosed test".into());
            }
            // A test is a fallible unit block. A bare return succeeds, and
            // blood_exit converts a propagated error into a failing status.
            let mut part = scan(if seeded {
                r#"fn main() needs { std.test.Asserts, std.sys.Env } fails { TestFailure } {
                  let seed: u64 = std.text.parse_u64(std.sys.Env.arg(0) ?? "0") ?? { return 2u8 };"#
            } else {
                "fn main() needs { std.test.Asserts } fails { TestFailure } {"
            })?
            .t;
            part.pop();
            part.extend_from_slice(&tokens[body + 1..j - 1]);
            part.extend([("0u8".into(), l), ("}".into(), l), ("".into(), l)]);
            p.matches.push(format!("{}:{l} {name}", path.display()));
            defs.entry("__selected_test".into())
                .or_default()
                .push(Unit {
                    private: false,
                    scope: scope.clone(),
                    path: path.to_owned(),
                    tokens: part,
                });
        }
        if depth == 0 && k == "layer" {
            i += index_layer(path, &scope, &tokens[i..], defs, p)?;
            continue;
        }
        if depth == 0 && k == "extern" && tokens[i + 1].0 == "service" {
            p.service(&tokens[i + 2..]);
            if !scope.is_empty() {
                let prefix = &tokens[i + 2].0;
                p.service_owners
                    .insert(prefix.clone(), format!("{scope}.{prefix}"));
                for service in p
                    .services
                    .keys()
                    .filter(|key| key.starts_with(&format!("{prefix}.")))
                {
                    p.prefixes.insert(scope.clone());
                    p.prefixes.insert(format!("{scope}.{prefix}"));
                    p.aliases
                        .insert(format!("{scope}.{service}"), service.clone());
                }
            }
        }
        if depth == 0 && k == "enum" {
            let mut j = i + 1;
            let mut name = tokens[j].0.clone();
            while j + 2 < tokens.len() && tokens[j + 1].0 == "." {
                p.prefixes.insert(name.clone());
                name += ".";
                name += &tokens[j + 2].0;
                j += 2;
            }
            if !name.is_empty() {
                p.prefixes.insert(name.clone());
                if !scope.is_empty() && !name.contains('.') {
                    p.aliases.insert(format!("{scope}.{name}"), name.clone());
                }
                // Record variants with fields so a following if-body cannot
                // be consumed as a constructor or destructuring pattern.
                let tags = p.variants.entry(name.clone()).or_default();
                let mut level = 0;
                for pair in tokens[j + 1..].windows(2) {
                    match pair[0].0.as_str() {
                        "{" => level += 1,
                        "}" if level <= 1 => break,
                        "}" => level -= 1,
                        variant
                            if level == 1
                                && variant.starts_with(|c: char| c.is_ascii_uppercase()) =>
                        {
                            tags.insert(variant.to_owned());
                            if pair[1].0 == "{" {
                                p.payloads.insert(format!("{name}.{variant}"));
                            }
                        }
                        _ => {}
                    }
                }
                if i > 0 && tokens[i - 1].0 == "copy" {
                    p.copy_types.insert(name.clone());
                }
                p.enums.insert(name);
            }
        }
        if depth != 0 || !matches!(k, "fn" | "struct" | "const") {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        let mut key = tokens[i].0.clone();
        while i + 2 < tokens.len() && tokens[i + 1].0 == "." {
            p.prefixes.insert(key.clone());
            i += 2;
            key += ".";
            key += &tokens[i].0
        }
        if matches!(k, "struct" | "enum")
            && (start > 0 && tokens[start - 1].0 == "copy"
                || start >= 5 && tokens[start - 5..start].iter().any(|t| t.0 == "Copy"))
        {
            p.copy_types
                .insert(if scope.is_empty() || key.contains('.') {
                    key.clone()
                } else {
                    format!("{scope}.{key}")
                });
        }
        if let Some(ext) = export.take() {
            let qualified = if scope.is_empty() || key.contains('.') {
                key.clone()
            } else {
                format!("{scope}.{key}")
            };
            p.exports.insert(ext, qualified);
        }
        let mut part = vec![tokens[start].clone(), (key.clone(), tokens[i].1)];
        i += 1;
        let mut nesting = 0;
        let mut body = false;
        while i + 1 < tokens.len() {
            let s = tokens[i].0.as_str();
            if k == "const"
                && nesting == 0
                && tokens[i].1 > tokens[i - 1].1
                && tokens[i - 1].0 != "="
            {
                break;
            }
            if matches!(s, "{" | "(" | "[") {
                if s == "{"
                    && nesting == 0
                    && !matches!(tokens[i - 1].0.as_str(), "needs" | "fails" | "from")
                {
                    body = true
                }
                nesting += 1
            }
            if matches!(s, "}" | ")" | "]") {
                nesting -= 1
            }
            part.push(tokens[i].clone());
            i += 1;
            if nesting == 0 && ((body && s == "}") || s == ";") {
                break;
            }
        }
        if part.last().unwrap().0 == ";" {
            part.pop();
        }
        if k == "const" {
            p.constants.insert(key.clone());
        }
        part.push((String::new(), tokens[i - 1].1));
        defs.entry(key).or_default().push(Unit {
            private: start > 0 && tokens[start - 1].0 == "priv",
            scope: scope.clone(),
            path: path.to_owned(),
            tokens: part,
        });
    }
    Ok(())
}
pub fn compile(p: &mut P, root: &Path, extra: Option<&String>) -> R<()> {
    let mut paths = vec![];
    let selected = std::env::args()
        .collect::<Vec<_>>()
        .windows(2)
        .find(|a| a[0] == "--package")
        .map(|a| a[1].clone())
        .or_else(|| (root.file_name()?.to_str()? == "package.blood").then(String::new));
    let fetch = std::env::args().skip(2).any(|s| s == "--fetch");
    if fetch && selected.is_none() {
        return Err("--fetch requires a package".into());
    }
    let graph = selected
        .map(|name| package::Graph::resolve(root, &name, fetch))
        .transpose()?;
    if let Some(graph) = &graph {
        paths.extend(graph.owners.keys().cloned())
    } else {
        gather(root, &mut paths, false)?
    }
    paths.sort();
    let mut defs = HashMap::new();
    for path in &paths {
        if matches!(
            path.file_name().and_then(|x| x.to_str()),
            Some("package.blood" | "workspace.blood")
        ) {
            continue;
        }
        index(path, &mut defs, p).map_err(|e| format!("{}: {e}", path.display()))?
    }
    if let Some(graph) = &graph {
        let (ns, name) = graph.entry.rsplit_once('.').unwrap_or(("", &graph.entry));
        let mut candidates = vec![];
        for key in [name, &graph.entry] {
            if let Some(units) = defs.get_mut(key) {
                for i in (0..units.len()).rev() {
                    if units[i].tokens[0].0 == "fn"
                        && (key == graph.entry || units[i].scope == ns)
                        && graph.is_root(&units[i].path)
                    {
                        candidates.push(units.remove(i));
                    }
                }
            }
        }
        if candidates.len() != 1 {
            return Err(format!("expected one package entry {}", graph.entry));
        }
        candidates[0].tokens[1].0 = "main".into();
        defs.insert("main".into(), candidates);
    }
    if p.test_filter.is_some() {
        if p.matches.len() != 1 {
            return Err(format!(
                "expected exactly one matching test, found {}\n{}",
                p.matches.len(),
                p.matches.join("\n")
            ));
        }
        eprintln!("{}", p.matches[0]);
        let unit = defs.remove("__selected_test").unwrap();
        defs.insert("main".into(), unit);
    }
    if let Some(driver) = extra {
        defs.remove("main");
        index(Path::new(driver), &mut defs, p)?;
    }
    let entry = std::env::args()
        .collect::<Vec<_>>()
        .windows(2)
        .find(|a| a[0] == "--entry")
        .map(|a| a[1].clone());
    if let Some(file) = entry.as_ref().filter(|e| e.ends_with(".blood")) {
        let mains = defs.get_mut("main").ok_or("no main declared")?;
        mains.retain(|u| u.path.strip_prefix(root).unwrap_or(&u.path) == Path::new(file));
        if mains.len() != 1 {
            return Err(format!("expected one main in {file}"));
        }
    }
    if p.test_filter.is_some() || entry.as_ref().is_some_and(|e| e.ends_with(".blood")) {
        let mains = &defs["main"];
        // A selected program directory may supply its own definitions for
        // names that also occur in sibling programs in the source tree.
        let dir = mains[0].path.parent().unwrap().to_owned();
        for (symbol, units) in &mut defs {
            if units.len() > 1
                && (symbol.contains('.') || units.iter().all(|u| u.scope == units[0].scope))
                && units
                    .iter()
                    .filter(|u| u.path.parent() == Some(&dir))
                    .count()
                    == 1
            {
                units.retain(|u| u.path.parent() == Some(&dir));
            } else if units.len() > 1 && symbol.contains('.') {
                // A standalone example may shadow a workspace definition.
                // Outside the example, prefer a unique package declaration.
                let packaged = |u: &Unit| {
                    u.path
                        .parent()
                        .is_some_and(|p| p.join("package.blood").is_file())
                };
                if units.iter().filter(|u| packaged(u)).count() == 1 {
                    units.retain(packaged);
                }
            }
        }
    }
    // A constant and a callable may share a spelling. Preserve both
    // declarations and resolve a bare reference separately from a call.
    let mut renamed = Vec::new();
    for (key, units) in &mut defs {
        if units.len() == 2 && units.iter().any(|u| u.tokens[0].0 == "fn") {
            if let Some(i) = units.iter().position(|u| u.tokens[0].0 == "const") {
                let mut unit = units.remove(i);
                let name = format!(".const.{key}");
                unit.tokens[1].0 = name.clone();
                p.constant_names.insert(key.clone(), name.clone());
                renamed.push((name, vec![unit]));
            }
        }
    }
    defs.extend(renamed);
    let mut qualified = vec![];
    for (key, units) in &defs {
        for u in units {
            if !u.scope.is_empty() && !key.contains('.') && (units.len() > 1 || key != "main") {
                let fq = format!("{}.{key}", u.scope);
                p.aliases.insert(
                    fq.clone(),
                    if units.len() == 1 {
                        key.clone()
                    } else {
                        fq.clone()
                    },
                );
                if units.len() > 1 {
                    qualified.push((key.clone(), fq, u.scope.clone()));
                }
            }
        }
    }
    for (key, fq, scope) in qualified {
        let units = defs.get_mut(&key).unwrap();
        if let Some(pos) = units.iter().position(|u| u.scope == scope) {
            let mut u = units.remove(pos);
            u.tokens[1].0 = fq.clone();
            if u.tokens[0].0 == "const" {
                p.constants.insert(fq.clone());
            }
            defs.entry(fq).or_default().push(u);
        }
    }
    // Distinct files can each define a private helper in the same namespace.
    let mut local = HashMap::new();
    let mut split = vec![];
    for (name, units) in &mut defs {
        if units.len() < 2 || !name.contains('.') {
            continue;
        }
        let mut paths = BTreeSet::new();
        if !units
            .iter()
            .all(|u| u.tokens[0].0 == "fn" && paths.insert(u.path.clone()))
        {
            continue;
        }
        let short = name.rsplit('.').next().unwrap();
        for (i, mut u) in units.drain(..).enumerate() {
            let unique = format!("{name}.__file{i}");
            local
                .entry(u.path.clone())
                .or_insert_with(HashMap::new)
                .insert(short.to_owned(), unique.clone());
            u.tokens[1].0 = unique.clone();
            split.push((unique, vec![u]));
        }
    }
    defs.extend(split);
    for u in defs.values_mut().flatten() {
        if let Some(mapping) = local.get(&u.path) {
            for i in 2..u.tokens.len() - 1 {
                if u.tokens[i - 1].0 != "." && u.tokens[i + 1].0 == "(" {
                    if let Some(f) = mapping.get(&u.tokens[i].0) {
                        u.tokens[i].0 = f.clone();
                    }
                }
            }
        }
    }
    defs.retain(|_, u| !u.is_empty());
    for (k, u) in &defs {
        if u.len() == 1 && u[0].tokens.get(2).is_some_and(|t| t.0 == "<") {
            p.generics.register(&u[0].tokens)?;
        }
        if u.len() == 1 && u[0].tokens[0].0 == "fn" {
            let ts = &u[0].tokens;
            if let Some(params) = borrow::view_params(ts)? {
                p.view_params.insert(k.clone(), params);
            }
            let mut contract = effects::Contract::parse(ts);
            let ns = &u[0].scope;
            if !ns.is_empty() {
                for set in [&mut contract.needs, &mut contract.fails] {
                    *set = std::mem::take(set)
                        .into_iter()
                        .map(|name| {
                            if name.contains('.') || name == "TestFailure" {
                                name
                            } else {
                                format!("{ns}.{name}")
                            }
                        })
                        .collect();
                }
            }
            p.contracts.insert(k.clone(), contract);
            if k.contains('.') {
                p.methods
                    .insert(k.clone(), ts.get(3).is_some_and(|x| x.0 == "mut"));
            }
            if let Some(i) = ts.windows(2).position(|w| w[0].0 == ")" && w[1].0 == "->") {
                if let Some(t) = ts.get(i + 2) {
                    if matches!(t.0.as_str(), "|" | "||") {
                        let mut q = P {
                            t: ts.clone(),
                            i: i + 2,
                            ..Default::default()
                        };
                        p.returns.insert(k.clone(), q.callback_type()?);
                        continue;
                    }
                    let mut ty = t.0.clone();
                    let mut j = i + 3;
                    if ty == "view" {
                        ty = ts.get(j).ok_or("missing view type")?.0.clone();
                        j += 1;
                    }
                    while j + 1 < ts.len() && ts[j].0 == "." {
                        ty.push('.');
                        ty += &ts[j + 1].0;
                        j += 2;
                    }
                    if ty == "Option" && ts.get(j).is_some_and(|t| t.0 == "<") {
                        j += 1;
                        ty.push('<');
                        while j < ts.len() && ts[j].0 != ">" {
                            ty += &ts[j].0;
                            j += 1;
                        }
                        ty.push('>');
                    }
                    if let Some(full) = p.aliases.get(&format!("{}.{ty}", u[0].scope)) {
                        ty = full.clone();
                    }
                    p.returns.insert(k.clone(), ty);
                }
            }
        }
        if u.len() == 1 && u[0].tokens[0].0 == "struct" {
            p.records.insert(k.clone(), u[0].tokens.clone());
        }
    }

    for (name, tags) in [
        (
            "http.FetchError",
            &[
                "NoAddress",
                "Network",
                "Timeout",
                "TooManyRedirects",
                "BadUrl",
                "Short",
                "Tls",
            ][..],
        ),
        ("std.Result", &["Ok", "Err"][..]),
        ("std.sync.SendError", &["Full", "Closed"][..]),
        ("std.sys.Exit", &["Code", "Signal"][..]),
        ("http.FetchBody", &["Text", "Bytes"][..]),
    ] {
        p.enums.insert(name.into());
        for tag in tags {
            p.payloads.insert(format!("{name}.{tag}"));
        }
    }
    if extra.is_none() {
        if let Some(entry) = entry.filter(|e| !e.ends_with(".blood")) {
            let resolved = p.aliases.get(&entry).unwrap_or(&entry);
            if let Some(mut u) = defs.remove(resolved) {
                for x in &mut u {
                    x.tokens[1].0 = "main".into()
                }
                defs.insert("main".into(), u);
            } else {
                return Err(format!("cannot resolve entry {entry}"));
            }
        }
    }
    eprintln!("{} sources, {} indexed symbols", paths.len(), defs.len());
    let mut pending = vec!["main".to_string()];
    if let Some(exports) = std::env::args()
        .collect::<Vec<_>>()
        .windows(2)
        .find(|a| a[0] == "--lib")
    {
        pending = exports[1]
            .split(',')
            .map(|name| {
                p.aliases
                    .get(name)
                    .cloned()
                    .unwrap_or_else(|| name.to_owned())
            })
            .collect();
    }
    if let Some(names) = std::env::args()
        .collect::<Vec<_>>()
        .windows(2)
        .find(|a| a[0] == "--shared")
    {
        pending.clear();
        for ext in names[1].split(',') {
            let full = p
                .exports
                .get(ext)
                .ok_or_else(|| format!("unknown @export {ext}"))?;
            let key = p.aliases.get(full).unwrap_or(full);
            let unit = defs
                .get(key)
                .and_then(|v| v.first())
                .ok_or_else(|| format!("missing function {full}"))?;
            let (ir, h) = shared::bridge(ext, key, &unit.tokens, p.wasm)?;
            p.bridges += &ir;
            p.header += &h;
            pending.push(key.clone());
        }
    }
    // A public type with private fields can only be constructed in its defining namespace.
    let sealed: HashMap<_, _> = defs
        .iter()
        .filter(|(key, us)| {
            us.len() == 1
                && p.records
                    .get(*key)
                    .is_some_and(|ts| ts.iter().any(|t| t.0 == "priv"))
        })
        .map(|(key, us)| (key.clone(), us[0].scope.clone()))
        .collect();
    let owners: HashMap<_, _> = defs
        .iter()
        .filter(|(_, us)| graph.is_some() && us.len() == 1)
        .map(|(key, us)| (key.clone(), (us[0].path.clone(), us[0].private)))
        .collect();
    while let Some(k) = pending.pop() {
        if p.functions.contains_key(&k) {
            continue;
        }
        let mut matches = if let Some((base, tokens)) = p.generics.instances.get(&k) {
            let mut u = defs[base][0].clone();
            u.tokens = tokens.clone();
            vec![u]
        } else {
            defs.remove(&k)
                .ok_or_else(|| format!("unresolved symbol {k}"))?
        };
        if matches.len() != 1 {
            return Err(format!(
                "ambiguous symbol {k}: {} declarations",
                matches.len()
            ));
        }
        let u = matches.pop().unwrap();
        p.scope = u.scope;
        p.t = p.expand_generics(u.tokens, 0)?;
        p.i = 0;
        let old = p.calls.len();
        p.direct_env = p.layer_methods.contains(&k);
        p.current_layer = k
            .rsplit_once('.')
            .filter(|_| p.direct_env)
            .map(|(ns, _)| ns.to_owned());
        p.module().map_err(|e| {
            format!(
                "{}:{} in {k}: {e} near {:?}",
                u.path.display(),
                p.t[p.i].1,
                p.at(0)
            )
        })?;
        for (idx, (callee, _)) in p.calls.iter().enumerate().skip(old) {
            if sealed.get(callee).is_some_and(|scope| *scope != p.scope) {
                return Err(format!("{k}: priv struct literal {callee}"));
            }
            let source = p.call_sources.get(&idx).unwrap_or(&u.path);
            if let (Some(graph), Some((path, private))) = (
                &graph,
                owners.get(
                    p.generics
                        .instances
                        .get(callee)
                        .map_or(callee, |(base, _)| base),
                ),
            ) {
                if !graph.allows(source, path) {
                    return Err(format!("{k}: undeclared dependency for {callee}"));
                }
                if *private && graph.owners[source] != graph.owners[path] {
                    return Err(format!("{k}: private symbol {callee}"));
                }
            }
            pending.push(callee.clone())
        }
    }
    Ok(())
}

fn index_layer(
    path: &Path,
    scope: &str,
    tokens: &[Tok],
    defs: &mut HashMap<String, Vec<Unit>>,
    p: &mut P,
) -> R<usize> {
    let mut q = P {
        t: tokens.to_owned(),
        i: 1,
        ..P::default()
    };
    let name = q.path_name()?;
    let mut layer = layer::Layer {
        path: path.to_owned(),
        scope: scope.into(),
        ..Default::default()
    };
    if q.at(0) == "(" {
        q.skip("(", ")")?;
    }
    if q.eat("=") {
        q.need("{")?;
        while !q.eat("}") {
            let key = q.path_name()?;
            layer
                .group
                .push(if !key.contains('.') && !scope.is_empty() {
                    format!("{scope}.{key}")
                } else {
                    key
                });
            q.eat(",");
        }
    } else {
        q.need(":")?;
        loop {
            let service = q.path_name()?;
            layer
                .services
                .push(if !service.contains('.') && !scope.is_empty() {
                    format!("{scope}.{service}")
                } else {
                    service
                });
            if !q.eat(",") {
                break;
            }
        }
        if q.eat("needs") {
            layer.needs = effects::Contract::parse(&q.t[q.i - 1..]).needs;
            q.skip("{", "}")?;
        }
        q.need("{")?;
        while q.eat("let") {
            let variable = q.take()?;
            q.need(":")?;
            q.ty()?;
            q.need("=")?;
            let start = q.i;
            while !matches!(q.at(0), "fn" | "let" | "}" | ";") {
                match q.at(0) {
                    "(" => q.skip("(", ")")?,
                    "{" => q.skip("{", "}")?,
                    "[" => q.skip("[", "]")?,
                    _ => {
                        q.take()?;
                    }
                }
            }
            let mut init = q.t[start..q.i].to_vec();
            init.push(("".into(), 0));
            layer.initializers.push((variable, init));
            q.eat(";");
        }
        while !q.eat("}") {
            let start = q.i;
            q.need("fn")?;
            let method = q.take()?;
            let symbol = format!("{name}.{method}");
            q.skip("(", ")")?;
            if q.eat("->") {
                q.ty()?;
            }
            while q.eat("needs") || q.eat("fails") || q.eat("from") {
                q.skip("{", "}")?;
            }
            q.skip("{", "}")?;
            let mut part = q.t[start..q.i].to_vec();
            part[1].0 = symbol.clone();
            part.push(("".into(), 0));
            layer.methods.push(method);
            if !layer.initializers.is_empty() {
                p.layer_states.insert(
                    symbol.clone(),
                    layer
                        .initializers
                        .iter()
                        .map(|(var, _)| (var.clone(), format!("{name}.{var}")))
                        .collect(),
                );
            }
            defs.entry(symbol).or_default().push(Unit {
                private: false,
                scope: scope.to_owned(),
                path: path.to_owned(),
                tokens: part,
            });
            q.eat(";");
        }
    }
    if !scope.is_empty() && !name.contains('.') {
        p.aliases.insert(format!("{scope}.{name}"), name.clone());
    }
    p.layers.insert(name, layer);
    Ok(q.i)
}
