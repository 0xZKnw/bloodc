// Local Blood workspaces. Resolve the graph before indexing any source units.
use super::*;
use project::Tok;
use std::path::PathBuf;

type Fields = HashMap<String, Vec<Tok>>;

fn read(file: &Path) -> R<P> {
    let source = fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    scan(&source)
}

fn fields(p: &mut P, kind: &str) -> R<Fields> {
    p.need(kind)?;
    p.need("{")?;
    let mut result = Fields::new();
    while !p.eat("}") {
        let field = p.take()?;
        p.need(":")?;
        let start = p.i;
        while !matches!(p.at(0), "" | "}" | ",") && !(p.i > start && p.at(1) == ":") {
            match p.at(0) {
                "{" => p.skip("{", "}")?,
                "[" => p.skip("[", "]")?,
                "(" => p.skip("(", ")")?,
                _ => {
                    p.take()?;
                }
            }
        }
        if p.i == start
            || result
                .insert(field.clone(), p.t[start..p.i].to_vec())
                .is_some()
        {
            return Err(format!("invalid or duplicate {kind} field {field}"));
        }
        p.eat(",");
    }
    Ok(result)
}
fn string(t: &str) -> R<String> {
    serde_json::from_str(t).map_err(|_| format!("expected a string, found {t}"))
}
fn property(map: &Fields, key: &str) -> R<Option<String>> {
    map.get(key)
        .map(|v| match v.as_slice() {
            [(s, _)] => string(s),
            _ => Err(format!("invalid manifest field {key}")),
        })
        .transpose()
}
fn list<T>(map: &Fields, key: &str, item: impl Fn(&mut P) -> R<T>) -> R<Vec<T>> {
    let Some(ts) = map.get(key) else {
        return Ok(vec![]);
    };
    let mut p = P {
        t: ts.clone(),
        ..P::default()
    };
    p.need("[")?;
    let mut values = vec![];
    while !p.eat("]") {
        values.push(item(&mut p)?);
        p.eat(",");
    }
    if p.i != ts.len() {
        return Err(format!("invalid {key} list"));
    }
    Ok(values)
}

struct Package {
    dir: PathBuf,
    src: PathBuf,
    name: String,
    entry: Option<String>,
    deps: Vec<(String, Option<String>)>,
}
fn named(f: &Fields) -> R<String> {
    property(f, "name")?
        .filter(|s| !s.is_empty())
        .ok_or("missing package name".into())
}
impl Package {
    fn load(dir: &Path) -> R<Self> {
        let dir = dir
            .canonicalize()
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut p = read(&dir.join("package.blood"))?;
        let f = fields(&mut p, "Package")?;
        let name = named(&f)?;
        let src = dir.join(property(&f, "src")?.as_deref().unwrap_or("."));
        let entry = property(&f, "entry")?;
        let deps = list(&f, "deps", |p| {
            let d = fields(p, "Dep")?;
            Ok((named(&d)?, property(&d, "path")?))
        })?;
        Ok(Self {
            dir,
            src,
            name,
            entry,
            deps,
        })
    }
}
#[derive(Default)]
pub struct Graph {
    root: String,
    pub entry: String,
    pub owners: HashMap<PathBuf, String>,
    edges: HashMap<String, BTreeSet<String>>,
    dirs: HashMap<String, PathBuf>,
}
impl Graph {
    pub fn is_root(&self, path: &Path) -> bool {
        self.owners.get(path) == Some(&self.root)
    }
    fn visit(&mut self, pkg: Package, active: &mut Vec<String>) -> R<()> {
        let name = pkg.name;
        if active.contains(&name) {
            active.push(name);
            return Err(format!("package cycle: {}", active.join(" -> ")));
        }
        if let Some(old) = self.dirs.insert(name.clone(), pkg.dir.clone()) {
            if old != pkg.dir {
                return Err(format!("duplicate package {name}"));
            }
        }
        if self.edges.contains_key(&name) {
            return Ok(());
        }
        active.push(name.clone());
        let mut edges = BTreeSet::new();
        for (dep, path) in pkg.deps {
            if !edges.insert(dep.clone()) {
                return Err(format!("duplicate dependency {dep} in {name}"));
            }
            let dir = if let Some(path) = path {
                pkg.dir.join(path)
            } else if let Some(dir) = self.dirs.get(&dep) {
                dir.clone()
            } else if matches!(dep.as_str(), "http" | "tls" | "tar") {
                continue;
            } else {
                return Err(format!("missing dependency {dep} of {name}"));
            };
            let child = Package::load(&dir)?;
            if child.name != dep {
                return Err(format!("expected package {dep}, found {}", child.name));
            }
            self.visit(child, active)?;
        }
        active.pop();
        let mut files = vec![];
        project::gather(&pkg.src, &mut files, true)?;
        for path in files {
            if self.owners.insert(path.clone(), name.clone()).is_some() {
                return Err(format!("overlapping package sources at {}", path.display()));
            }
        }
        self.edges.insert(name, edges);
        Ok(())
    }
    pub fn allows(&self, from: &Path, to: &Path) -> bool {
        match (self.owners.get(from), self.owners.get(to)) {
            (Some(a), Some(b)) => a == b || self.edges[a].contains(b),
            _ => true,
        }
    }
    pub fn resolve(root: &Path, chosen: &str) -> R<Self> {
        // A bare "package.blood" has an empty parent until made absolute.
        let mut root = root.canonicalize().map_err(|e| e.to_string())?;
        if root.is_file() {
            root.pop();
        }
        let mut graph = Self::default();
        let workspace = root
            .ancestors()
            .find(|p| p.join("workspace.blood").is_file());
        if let Some(ws) = workspace {
            let f = fields(&mut read(&ws.join("workspace.blood"))?, "Workspace")?;
            let mut candidates = BTreeSet::new();
            for member in list(&f, "members", |p| string(&p.take()?))? {
                if let Some(base) = member.strip_suffix("/*") {
                    let dir = ws.join(base);
                    if !dir.exists() {
                        continue;
                    }
                    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
                        let path = entry.map_err(|e| e.to_string())?.path();
                        if path.join("package.blood").is_file() {
                            candidates.insert(path);
                        }
                    }
                } else {
                    candidates.insert(ws.join(member));
                }
            }
            for dir in candidates {
                let pkg = Package::load(&dir)?;
                if graph.dirs.insert(pkg.name.clone(), pkg.dir).is_some() {
                    return Err(format!("duplicate package {}", pkg.name));
                }
            }
        }
        let pkg = if chosen.is_empty() || root.join("package.blood").is_file() {
            Package::load(&root)?
        } else {
            Package::load(
                graph
                    .dirs
                    .get(chosen)
                    .ok_or_else(|| format!("unknown workspace package {chosen}"))?,
            )?
        };
        if !chosen.is_empty() && pkg.name != chosen {
            return Err(format!("unknown package {chosen}"));
        }
        graph.root = pkg.name.clone();
        graph.entry = pkg
            .entry
            .clone()
            .unwrap_or_else(|| format!("{}.main", pkg.name));
        graph.visit(pkg, &mut vec![])?;
        Ok(graph)
    }
}
