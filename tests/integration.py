"""Exercise the native artifacts, including counterexamples for upstream tests."""
import tempfile, subprocess as sp, json, shutil, sys
from pathlib import Path

base=Path(sys.argv[1]) if len(sys.argv)>1 else Path("target/corpus")
bin=Path("target/tools")
bin.mkdir(exist_ok=True)
def build(repo,*args):
    sp.run(["target/release/bloodc",repo,*args],check=True,timeout=60)
def execute(exe,*args,fail=False):
    r=sp.run([exe,*args],capture_output=True,timeout=10,text=True)
    if fail:
        assert r.returncode==1 and r.stderr and not r.stdout, r
        return r.stderr
    assert r.returncode==0,r
    return r.stdout

program=Path("target/program")
filters={"bpack":["pulls bound","Dockerfile words","ignore globstar"],
         "thermite":["stage names and stacks","nearest names","a header is found",
                     "a download's errors","paths tidy","plan mode says"]}
for name,patterns in filters.items():
    src=base/name
    with tempfile.TemporaryDirectory() as d:
        copy=Path(d)/name
        for f in src.rglob("*.blood"):
            dst=copy/f.relative_to(src)
            dst.parent.mkdir(parents=True,exist_ok=True)
            shutil.copyfile(f,dst)
        for pattern in patterns:
            build(src,"--test",pattern)
            execute(program)
            # Invert the first assertion, in a disposable copy only.
            needle='test "'+pattern
            path,=[p for p in copy.rglob("*.blood") if needle in p.read_text()]
            original=path.read_text()
            a=original.index('assert ',original.index(needle))+7
            b=original.index('\n',a)
            path.write_text(original[:a]+'!('+original[a:b]+')'+original[b:])
            build(copy,"--test",pattern)
            assert "assertion failed" in execute(program,fail=True)
            path.write_text(original)
            print("PASS upstream + inverted assertion:",pattern,flush=True)
for pattern in ("floats print as serde_json", "canonical order is recursive",
                "pretty and compact are", "a place names its module",
                "an armed switch fires", "a handle goes where",
                "a question about null or truthiness", "S3 CAS retries",
                "a pending number has text", "member views and dig",
                "token numbers are matched", "driver zip", "S3 listing keeps",
                "backend URL survives", "native backend: reject", "an archive unpacks",
                "pax and gnu long names", "the text of a name and of an io error"):
    build(base/"thermite","--test",pattern)
    execute(program)
    print("PASS upstream:",pattern,flush=True)
for name,tool in [('thorn','thorn-search'),('thermite','thermite-args'),('casket','casket-plan')]:
    build(base/name,"--driver","examples/"+tool+".blood")
    shutil.copy2(program,bin/tool)
with tempfile.TemporaryDirectory() as d:
    folder=Path(d)
    for name,desc in [('beta','A dotted Tool'),('alpha','other'),('no-recipe','Tool'),('3invalid','Tool')]:
        path=folder/name
        path.mkdir()
        (path/'package.json').write_text(json.dumps({'description':desc}))
        if name!='no-recipe': (path/'build.js').write_text('')
    tool=bin/'thorn-search'
    assert execute(tool,d)=="alpha\nbeta\n"
    assert execute(tool,d,'TOOL')=="beta\n"
    assert execute(tool,d,'missing')==""
    (folder/'beta/package.json').write_text('{')
    assert 'invalid JSON' in execute(tool,d,fail=True)
    tool=bin/'casket-plan'
    spec=Path("examples/action.json")
    plan=json.loads(execute(tool,spec))
    assert plan['argv'][1]=='--build' and plan['env'][0]=='OUT='+plan['cwd']
    assert plan['mounts'][1]['writable'] is True
    bad=folder/'invalid.json'
    for obj in [{},dict(json.loads(spec.read_text()),network="on"),dict(json.loads(spec.read_text()),argv=[{"root":"invalid"}])]:
        bad.write_text(json.dumps(obj))
        execute(tool,bad,fail=True)
    tool=bin/'thermite-args'
    for flag in [[],['--json']]:
        v=json.loads(execute(tool,'plan','--dir','a"b','--stage','dev','--only','x','--only','y','--yes',*flag))
        assert v=={'command':['plan'],'dir':'a"b','stage':'dev','only':['x','y'],'yes':True,'force':False},v
    parsed=json.loads(execute(tool,'plan','--stage=old','--stage','prod','-y','--','--only'))
    assert parsed['command']==['plan','--only'] and parsed['stage']=='prod' and parsed['yes']
    assert 'unknown flag' in execute(tool,'--bad',fail=True)
    assert 'needs a value' in execute(tool,'--stage',fail=True)
print("PASS native example programs",flush=True)
build(base/'hex','--shared','hex_spring_step,hex_sfx_render')
sp.run([sys.executable,'tests/abi.py'],check=True)

# Compile the two original entry points unchanged. The mixed benchmark accepts
# TSV files in its working directory. Include one deliberately incorrect answer.
for stem in ("main","mixed"):
    build(base/"thermite","--entry",f"blood/bench-producers/{stem}.blood")
    exe=(bin/f"thermite-{stem}").resolve()
    shutil.copy2(program,exe)
    with tempfile.TemporaryDirectory() as d:
        folder=Path(d)
        if stem=="main":
            expected={str(n):n for n in [1000,3000,6000,12000]}
        else:
            (folder/"random.tsv").write_text("p\ta\np\tb\nr\ta.x\ta\nr\tb.x\tb\nr\tc.x\nr\ta.x\twrong\n")
            (folder/"paths.tsv").write_text("p\ta\np\ta.b\nr\ta.b.x\ta.b\nr\ta.c\ta\nr\ta[0]\ta\n")
            (folder/"deferred.tsv").write_text("d\ta\td1\td2\nd\ta.b\td3\nr\ta.b.x\td1\td2\nr\ta.b\td3\nr\ta\td1\td2\n")
            expected={"random":3,"paths":3,"deferred":3}
        r=sp.run([exe],cwd=d,capture_output=True,text=True,timeout=30,check=True)
        actual={}
        for line in r.stderr.splitlines():
            label,ns,hits=line.split()
            assert int(ns)>0 and label not in actual
            actual[label]=int(hits)
        assert actual==expected, r
        print("PASS Thermite bench-producers/"+stem+".blood",actual,flush=True)
