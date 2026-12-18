"""Build and smoke-test Thermite, its benchmarks and the PsychoScript ABI."""
import ctypes as c
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from upstream import COMPILER, PROGRAM, cases, host_object


def main():
    root = Path(sys.argv[1])
    standalone = len(sys.argv) == 2
    fixtures = root if standalone else Path(sys.argv[2])
    host = host_object(fixtures, standalone)
    tool = "psychoscript-standalone" if standalone else "psychoscript"
    target = PROGRAM.parent
    symbols = []
    for mode, name in sorted(cases(root)):
        if mode == "--shared":
            symbols.append(name)
        if mode != "--entry":
            continue
        extra = []
        if "psychoscript/" in name:
            output = tool
            extra = ["--native", host]
        elif "bench-producers/" in name:
            output = "bench-" + Path(name).stem
        else:
            output = "thermite"
        subprocess.run([COMPILER, root, mode, name, *extra], check=True)
        shutil.copy2(PROGRAM, target / output)

    with tempfile.TemporaryDirectory() as work:
        env = dict(PATH="/usr/bin:/bin", HOME=work, TMPDIR=work)

        def execute(tool, *args):
            return subprocess.check_output([target / tool, *args], env=env, cwd=work,
                                           stderr=subprocess.STDOUT, timeout=30)

        assert json.loads(execute(tool, "--eval", "return 6*7"))["value"] == 42

        if not standalone:
            assert b"usage: thermite" in execute("thermite", "--help")
            print(execute("thermite", "--version").decode().strip())
            # Exercise only the generated local file/random example in this tempdir.
            assert json.loads(execute("thermite", "init", "--json"))["backend"] == "local"

            def run(action, *extra):
                return execute("thermite", action, "--stage", "dev", "--json", *extra)

            assert json.loads(run("plan"))["summary"]["create"] == 2
            applied = json.loads(run("apply", "--yes").splitlines()[-1])
            assert applied["outcome"] == "converged" and len(applied["applied"]) == 2
            state = json.loads(run("status"))
            assert state["resources"] == 2 and state["pending"] == []
            file = Path(work) / "out/dev/hello.txt"
            assert file.read_text() == f"hello from dev, {state['outputs']['id']}\n"
            destroyed = json.loads(run("destroy", "--yes").splitlines()[-1])
            assert destroyed["outcome"] == "converged"
            assert destroyed["serial"] > applied["serial"] and not file.exists()
            assert json.loads(run("status"))["resources"] == 0
            # The build plugin calculates cache keys using signed JS bitwise operators.
            sha = (fixtures / "plugins/build/lib/sha256.js").read_text()
            sha = sha.replace("export function sha256", "function sha256")
            for text in ("abc", "0123456789" * 17):
                expr = f"{sha}\nreturn sha256({json.dumps(text)})"
                value = json.loads(execute("psychoscript", "--eval", expr))["value"]
                assert value == hashlib.sha256(text.encode()).hexdigest()

            expr = "return new URL('/a?x=3', 'https://example.test/').href"
            assert json.loads(execute("psychoscript", "--eval", expr))["value"] == "https://example.test/a?x=3"

            # Distinguish a failed read from clean EOF and preserve the previous value.
            args = [target / "thermite", "secret", "set", "sample", "--json"]
            subprocess.run(args, cwd=work, env=env, input=b"synthetic", capture_output=True,
                           check=True, timeout=30)
            store = Path(work) / ".thermite/secrets.json"
            before = store.read_bytes()
            assert store.stat().st_mode & 0o077 == 0
            with (Path(work) / "write-only").open("wb") as stream:
                result = subprocess.run(args, cwd=work, env=env, stdin=stream,
                                        capture_output=True, timeout=30)
            assert result.returncode == 1
            assert json.loads(result.stdout)["diagnostics"][0]["code"] == "E_STDIN"
            assert store.read_bytes() == before

    assert len(symbols) == len(set(symbols)) == (45 if standalone else 41)
    subprocess.run([COMPILER, root, "--shared", ",".join(symbols), "--native", host], check=True)
    suffix = "dylib" if sys.platform == "darwin" else "so"
    lib = target / ("lib" + tool + "." + suffix)
    shutil.copy2(target / ("libblood." + suffix), lib)
    shutil.copy2(target / "exports.h", target / (tool + ".h"))
    ps = c.CDLL(str(lib))
    for symbol in symbols:
        getattr(ps, symbol)
    assert ps.ps_abi_version() == 1
    ps.ps_runtime_new.restype = c.c_uint64
    handle = ps.ps_runtime_new()
    assert handle
    evaluate = ps.ps_runtime_eval
    evaluate.argtypes = [c.c_uint64, c.c_char_p, c.c_size_t, c.c_char_p, c.c_size_t]
    evaluate.restype = c.c_int64
    source = b"return 6*7"
    buf = c.create_string_buffer(65536)
    try:
        n = evaluate(handle, source, len(source), buf, 0)
        assert 0 < n < len(buf) and buf.raw == bytes(len(buf))
        assert evaluate(handle, source, len(source), buf, len(buf)) == n
        assert json.loads(buf.raw[:n])["value"] == 42
        if standalone:
            typescript = ps.ps_runtime_set_typescript
            typescript.argtypes = [c.c_uint64, c.c_uint32]
            typescript.restype = c.c_int32
            assert typescript(0, 1) == -1
            annotated = b"interface Box<T> { v: T }\nconst x: Box<number> = {v: 42}; return x.v"
            for enabled in (False, True, False):
                assert typescript(handle, enabled) == 0
                length = evaluate(handle, annotated, len(annotated), buf, len(buf))
                assert 0 < length < len(buf)
                result = json.loads(buf.raw[:length])
                assert result["ok"] is enabled, result
                if enabled:
                    assert result["value"] == 42
            ps.ps_host_write_reply.argtypes = [c.c_char_p, c.c_size_t]
            ps.ps_host_write_reply.restype = c.c_int64
            assert ps.ps_host_write_reply(b"42", 2) == -102
            start = ps.ps_session_start
            start.argtypes, start.restype = evaluate.argtypes, evaluate.restype
            script = b"let n=0; ({step: function(){ n+=1; return n }})"
            length = start(handle, script, len(script), buf, len(buf))
            assert length > 0 and json.loads(buf.raw[:length])["ok"]
            save, load = ps.ps_runtime_snapshot_to_bytes, ps.ps_runtime_snapshot_from_bytes
            save.argtypes = load.argtypes = [c.c_uint64, c.c_char_p, c.c_size_t]
            save.restype, load.restype = c.c_int64, c.c_int32
            needed = save(handle, buf, 0)
            assert 16 < needed <= 16 * 1024 * 1024
            snapshot = c.create_string_buffer(needed)
            assert save(handle, snapshot, needed) == needed
            assert load(handle, snapshot, 0) == -3
            assert load(handle, snapshot, needed) == 0
        error = b'throw new Error("expected")'
        size = evaluate(handle, error, len(error), buf, len(buf))
        assert size > 0 and not json.loads(buf.raw[:size])["ok"]
        assert evaluate(handle, b"\xff", 1, buf, len(buf)) == -3
    finally:
        ps.ps_runtime_free(c.c_uint64(handle))
    assert evaluate(handle, source, len(source), buf, len(buf)) == -1
    print(f"PASS {tool} CLI, {len(symbols)} exports and runtime lifecycle")


if __name__ == "__main__":
    main()
