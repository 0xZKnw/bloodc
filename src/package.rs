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

struct Dependency {
    name: String,
    path: Option<String>,
    remote: Option<remote::Remote>,
}

fn confined(path: &Path, sandbox: Option<&Path>) -> R<PathBuf> {
    let path = path
        .canonicalize()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if sandbox.is_some_and(|root| !path.starts_with(root)) {
        return Err("dependency path escapes repository".into());
    }
    Ok(path)
}

struct Package {
    dir: PathBuf,
    src: PathBuf,
    name: String,
    entry: Option<String>,
    deps: Vec<Dependency>,
}
fn named(f: &Fields) -> R<String> {
    property(f, "name")?
        .filter(|s| !s.is_empty())
        .ok_or("missing package name".into())
}
impl Package {
    fn load(dir: &Path, sandbox: Option<&Path>) -> R<Self> {
        let dir = confined(dir, sandbox)?;
        let mut p = read(&dir.join("package.blood"))?;
        let f = fields(&mut p, "Package")?;
        let name = named(&f)?;
        let src = dir.join(property(&f, "src")?.as_deref().unwrap_or("."));
        let src = if sandbox.is_some() {
            confined(&src, sandbox)?
        } else {
            src
        };
        let entry = property(&f, "entry")?;
        let deps = list(&f, "deps", |p| {
            let d = fields(p, "Dep")?;
            let name = named(&d)?;
            let path = property(&d, "path")?;
            let remote = if let Some(url) = property(&d, "git")? {
                if path.is_some() {
                    return Err(format!("conflicting path and git for {name}"));
                }
                let remote = remote::Remote {
                    url,
                    rev: property(&d, "rev")?
                        .ok_or("missing git rev")?
                        .to_ascii_lowercase(),
                    subdir: property(&d, "subdir")?.unwrap_or_default(),
                };
                remote.validate()?;
                Some(remote)
            } else {
                if d.contains_key("rev") || d.contains_key("subdir") {
                    return Err("rev and subdir require git".into());
                }
                None
            };
            Ok(Dependency { name, path, remote })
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
// Resolve names within the dependency's own workspace, never by the order
// that unrelated packages happened to be visited in.
fn workspace_members(root: &Path, sandbox: Option<&Path>) -> R<HashMap<String, PathBuf>> {
    let mut members = HashMap::new();
    let workspace = root
        .ancestors()
        .take_while(|path| sandbox.is_none_or(|base| path.starts_with(base)))
        .find(|p| p.join("workspace.blood").is_file());
    if let Some(ws) = workspace {
        let f = fields(&mut read(&ws.join("workspace.blood"))?, "Workspace")?;
        let mut candidates = BTreeSet::new();
        for member in list(&f, "members", |p| string(&p.take()?))? {
            if let Some(base) = member.strip_suffix("/*") {
                let dir = ws.join(base);
                if sandbox.is_some()
                    && Path::new(base).components().any(|c| {
                        !matches!(
                            c,
                            std::path::Component::Normal(_) | std::path::Component::CurDir
                        )
                    })
                {
                    return Err("invalid remote workspace wildcard".into());
                }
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
            let pkg = Package::load(&dir, sandbox)?;
            if members.insert(pkg.name.clone(), pkg.dir).is_some() {
                return Err(format!("duplicate package {}", pkg.name));
            }
        }
    }
    Ok(members)
}

#[derive(Default)]
pub struct Graph {
    fetch: bool,
    snapshots: HashMap<String, remote::Snapshot>,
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
    fn visit(
        &mut self,
        pkg: Package,
        active: &mut Vec<String>,
        sandbox: Option<&Path>,
        members: &HashMap<String, PathBuf>,
    ) -> R<()> {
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
        for Dependency {
            name: dep,
            path,
            remote,
        } in pkg.deps
        {
            if !edges.insert(dep.clone()) {
                return Err(format!("duplicate dependency {dep} in {name}"));
            }
            let mut boundary = sandbox.map(Path::to_owned);
            let is_git = remote.is_some();
            let dir = if let Some(remote) = remote {
                // A downloaded manifest cannot initiate another download or
                // point to a local repository. Transitive pins must be cached.
                if sandbox.is_some() && remote.url.starts_with("file:") {
                    return Err("remote dependency cannot fetch local files".into());
                }
                if !self.snapshots.contains_key(&remote.rev) {
                    let snapshot = remote::Snapshot::new(&remote, self.fetch && sandbox.is_none())?;
                    self.snapshots.insert(remote.rev.clone(), snapshot);
                }
                let base = self.snapshots[&remote.rev].0.clone();
                let child = base.join(&remote.subdir);
                boundary = Some(base);
                child
            } else if let Some(path) = path {
                pkg.dir.join(path)
            } else if let Some(dir) = members.get(&dep) {
                dir.clone()
            } else if matches!(dep.as_str(), "http" | "tls" | "tar" | "xml" | "zip") {
                continue;
            } else {
                return Err(format!("missing dependency {dep} of {name}"));
            };
            let child = Package::load(&dir, boundary.as_deref())?;
            if child.name != dep {
                return Err(format!("expected package {dep}, found {}", child.name));
            }
            let remote_members;
            let child_members = if is_git {
                remote_members = workspace_members(&child.dir, boundary.as_deref())?;
                &remote_members
            } else {
                members
            };
            self.visit(child, active, boundary.as_deref(), child_members)?;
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
    pub fn resolve(root: &Path, chosen: &str, fetch: bool) -> R<Self> {
        // A bare "package.blood" has an empty parent until made absolute.
        let mut root = root.canonicalize().map_err(|e| e.to_string())?;
        if root.is_file() {
            root.pop();
        }
        let mut graph = Self {
            fetch,
            ..Self::default()
        };
        let members = workspace_members(&root, None)?;
        let pkg = if chosen.is_empty() || root.join("package.blood").is_file() {
            Package::load(&root, None)?
        } else {
            Package::load(
                members
                    .get(chosen)
                    .ok_or_else(|| format!("unknown workspace package {chosen}"))?,
                None,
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
        graph.visit(pkg, &mut vec![], None, &members)?;
        Ok(graph)
    }
}
