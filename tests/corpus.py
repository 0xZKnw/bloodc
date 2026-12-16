"""Reproduce the native compatibility checks against pinned upstream sources."""
from pathlib import Path
import hashlib, json, os, subprocess, tarfile, urllib.request, sys
os.chdir(Path(__file__).resolve().parents[1])
manifest=json.loads(Path('tests/corpus.json').read_text())
base=Path(sys.argv[1]) if len(sys.argv)>1 else Path('target/corpus')
def sha(data):
    return hashlib.sha256(data).hexdigest()
def prepare(name):
    dest=base/name
    spec=manifest[name]
    if not dest.exists():
        url=f"https://codeload.github.com/anomalyco/{name}/tar.gz/{spec['commit']}"
        print('Downloading',url,flush=True)
        with urllib.request.urlopen(url,timeout=180) as stream,tarfile.open(fileobj=stream,mode='r|gz') as archive:
            for item in archive:
                if not item.isfile() or not item.name.endswith('.blood'): continue
                rel=item.name.split('/',1)[1]
                if rel not in spec['files']:continue
                data=archive.extractfile(item).read()
                if sha(data)!=spec['files'][rel]:raise ValueError(rel)
                path=dest/rel
                path.parent.mkdir(exist_ok=True,parents=True)
                path.write_bytes(data)
    observed={p.relative_to(dest).as_posix():sha(p.read_bytes()) for p in dest.rglob('*.blood')}
    if observed!=spec['files']:raise RuntimeError(f'Unexpected contents for {dest}. Use a clean directory.')
    print(name,len(observed),'files verified',flush=True)
    return dest
def run(*args):
    subprocess.run(args,check=True,timeout=100)
compiler='target/release/bloodc'
for name in manifest:
    root=prepare(name)
    if name=='bpack':
        run(compiler,root)
        run(sys.executable,'assembly/verify.py',str(Path('target/bpack').resolve()))
    else:
        run(compiler,root,'--driver',f'tests/{name}.blood')
        run('target/program')
        if name=='hex':
            run(compiler,root,'--lib','hexsfx.sfx_render')
            run(compiler,root,'--driver','tests/sfx.blood')
            for i in range(21):
                run('target/program',str(i))
    print('PASS',name,'selected tests only',flush=True)
