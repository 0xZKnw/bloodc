// Index top-level declarations, then lower only symbols reachable from main.
// The source path and original token positions survive the indexing pass.
use super::*;
use std::path::PathBuf;
type Tok = (String, usize);
struct Unit {
    scope: String,
    path: PathBuf,
    tokens: Vec<Tok>,
}
fn gather(path: &Path, paths: &mut Vec<PathBuf>) -> R<()> {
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
            ) {
                gather(&p, paths)?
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
            if tokens.get(i + 2).is_none_or(|t| t.0 != "{") {
                return Err("unsupported test signature".into());
            }
            let l = tokens[i].1;
            let mut j = i + 3;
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
            let mut part = scan("fn main()->u8 {")?.t;
            part.pop();
            part.extend_from_slice(&tokens[i + 3..j - 1]);
            part.extend([("0u8".into(), l), ("}".into(), l), ("".into(), l)]);
            p.matches.push(format!("{}:{l} {name}", path.display()));
            defs.entry("__selected_test".into())
                .or_default()
                .push(Unit {
                    scope: scope.clone(),
                    path: path.to_owned(),
                    tokens: part,
                });
        }
        if depth == 0 && k == "extern" && tokens[i + 1].0 == "service" {
            p.service(&tokens[i + 2..]);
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
                    && !matches!(tokens[i - 1].0.as_str(), "needs" | "fails")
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
            scope: scope.clone(),
            path: path.to_owned(),
            tokens: part,
        });
    }
    Ok(())
}
pub fn compile(p: &mut P, root: &Path, extra: Option<&String>) -> R<()> {
    let mut paths = vec![];
    gather(root, &mut paths)?;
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
            }
        }
    }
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
    defs.retain(|_, u| !u.is_empty());
    for (k, u) in &defs {
        if u.len() == 1 && u[0].tokens[0].0 == "struct" {
            p.records.insert(k.clone(), u[0].tokens.clone());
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
            let (ir, h) = shared::bridge(ext, key, &unit.tokens)?;
            p.bridges += &ir;
            p.header += &h;
            pending.push(key.clone());
        }
    }
    while let Some(k) = pending.pop() {
        if p.functions.contains_key(&k) {
            continue;
        }
        let mut matches = defs
            .remove(&k)
            .ok_or_else(|| format!("unresolved symbol {k}"))?;
        if matches.len() != 1 {
            return Err(format!(
                "ambiguous symbol {k}: {} declarations",
                matches.len()
            ));
        }
        let u = matches.pop().unwrap();
        p.scope = u.scope;
        p.t = u.tokens;
        p.i = 0;
        let old = p.calls.len();
        p.module().map_err(|e| {
            format!(
                "{}:{} in {k}: {e} near {:?}",
                u.path.display(),
                p.t[p.i].1,
                p.at(0)
            )
        })?;
        for (callee, _) in &p.calls[old..] {
            pending.push(callee.clone())
        }
    }
    Ok(())
}
