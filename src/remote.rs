// Cache immutable Git objects and materialize only regular Blood source files.
// No checkout, filters, submodules or package build scripts.
use super::*;
use std::path::{Component, PathBuf};

pub struct Remote {
    pub url: String,
    pub rev: String,
    pub subdir: String,
}

fn git(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_ASKPASS")
        .env_remove("SSH_ASKPASS")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "http.followRedirects=false",
            "-c",
            "credential.helper=",
        ]);
    cmd
}

fn run(cmd: &mut Command) -> R<Vec<u8>> {
    let result = cmd.output().map_err(|e| format!("git: {e}"))?;
    if !result.status.success() {
        return Err(format!(
            "git: {}",
            String::from_utf8_lossy(&result.stderr).trim()
        ));
    }
    Ok(result.stdout)
}

fn pinned(rev: &str) -> bool {
    rev.len() == 40 && rev.bytes().all(|c| c.is_ascii_hexdigit())
}

impl Remote {
    pub fn validate(&self) -> R<()> {
        if !pinned(&self.rev) {
            return Err("git dependency requires a full 40-digit commit rev".into());
        }
        let https = self
            .url
            .strip_prefix("https://")
            .is_some_and(|s| !s.starts_with('/') && s.contains('/') && !s.contains('@'));
        if !(https || self.url.starts_with("file:///"))
            || self
                .url
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            return Err("git dependency requires HTTPS or an absolute file URL".into());
        }
        if Path::new(&self.subdir)
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err("invalid git dependency subdir".into());
        }
        Ok(())
    }
    fn objects(&self, fetch: bool) -> R<PathBuf> {
        let cache = Path::new("target/blood-deps").join(&self.rev);
        let present = || {
            cache.join("HEAD").is_file()
                && run(git(&cache).args(["cat-file", "-t", &self.rev]))
                    .is_ok_and(|s| s == b"commit\n")
        };
        if !present() {
            if !fetch {
                return Err(format!("missing cached commit {}, use --fetch", self.rev));
            }
            fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
            run(git(&cache).args(["init", "--bare", "--quiet"]))?;
            let protocol = if self.url.starts_with("https://") {
                "https"
            } else {
                "file"
            };
            run(git(&cache).env("GIT_ALLOW_PROTOCOL", protocol).args([
                "-c",
                "fetch.fsckObjects=true",
                "fetch",
                "--quiet",
                "--depth=1",
                "--no-tags",
                "--no-recurse-submodules",
                "--",
                &self.url,
                &self.rev,
            ]))?;
            if !present() {
                return Err(format!("expected commit {}", self.rev));
            }
        }
        Ok(cache)
    }
}

pub struct Snapshot(pub PathBuf);
impl Drop for Snapshot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Snapshot {
    pub fn new(remote: &Remote, fetch: bool) -> R<Self> {
        let dir = remote.objects(fetch)?;
        let listing = run(git(&dir).args(["ls-tree", "-rz", &remote.rev]))?;
        let root = dir.join(format!("sources-{}", std::process::id()));
        fs::create_dir(&root).map_err(|e| format!("source snapshot: {e}"))?;
        let result = Self(root.canonicalize().map_err(|e| e.to_string())?);
        for entry in listing
            .split(|b| *b == 0)
            .filter(|s| s.ends_with(b".blood"))
        {
            let (meta, name) = std::str::from_utf8(entry)
                .map_err(|_| "invalid dependency filename")?
                .split_once('\t')
                .ok_or("invalid git tree")?;
            let path = Path::new(name);
            if !path
                .components()
                .all(|c| matches!(c,Component::Normal(n) if !n.eq_ignore_ascii_case(".git")))
            {
                return Err("invalid dependency path".into());
            }
            let mut fields = meta.split_whitespace();
            if !matches!(fields.next(), Some("100644" | "100755")) || fields.next() != Some("blob")
            {
                return Err(format!("expected a regular source file: {name}"));
            }
            let oid = fields
                .next()
                .filter(|s| pinned(s))
                .ok_or("invalid git object")?;
            let bytes = run(git(&dir).args(["cat-file", "blob", oid]))?;
            let file = result.0.join(path);
            fs::create_dir_all(file.parent().ok_or("missing source directory")?)
                .map_err(|e| e.to_string())?;
            use std::io::Write;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(file)
                .and_then(|mut f| f.write_all(&bytes))
                .map_err(|e| format!("{name}: {e}"))?;
        }
        Ok(result)
    }
}
