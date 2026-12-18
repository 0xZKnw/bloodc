"""Compile each upstream entry and export separately and execute every Blood test.

Use verified sources prepared by make corpus and a complete Thermite checkout
at the same revision for the integration fixtures. No failures are allowlisted.
"""
import argparse
import collections
import functools
import hashlib
import json
import os
from pathlib import Path
import re
import resource
import subprocess
import tempfile

COMPILER = Path("target/release/bloodc").resolve()
PROGRAM = Path("target/program").resolve()
MANIFEST = json.loads(Path("tests/corpus.json").read_text())


def cases(root, seeded=None):
    for source in sorted(root.rglob("*.blood")):
        text = source.read_text()
        if re.search(r"^(?:pub )?fn main\(", text, re.M):
            yield "--entry", source.relative_to(root).as_posix()
        for symbol in re.findall(r'@export\("([^"]+)"\)', text):
            yield "--shared", symbol
        tests = r'^\s*test\s+("(?:[^"\\]|\\.)*")\s*(\(seed:\s*u64\))?\s*\{'
        for title, parameter in re.findall(tests, text, re.M):
            if parameter and seeded is not None:
                seeded.add(title)
            yield "--test", title


def run(cmd, timeout=180, **kwargs):
    try:
        result = subprocess.run(cmd, capture_output=True, timeout=timeout, **kwargs)
    except subprocess.TimeoutExpired:
        return "timeout", f"exceeded {timeout} seconds"
    if result.returncode:
        lines = (result.stderr or result.stdout).decode(errors="replace").strip().splitlines()
        reason = next((s for s in lines if "error:" in s or "panicked" in s), None)
        return str(result.returncode), reason or (lines[-1][:400] if lines else "")
    return "ok", ""


@functools.cache
def host_object(fixtures, standalone=False):
    source = fixtures / "blood/pkg/psychoscript/c/host_trampoline.c"
    expected = "179356ea44f28cf9058935fdc9a18fd9ee3b8c2027fd2cd9a63b4172d180f670"
    if standalone:
        (rel, expected), = MANIFEST["psychoscript"]["native"].items()
        source = fixtures / rel
    if hashlib.sha256(source.read_bytes()).hexdigest() != expected:
        raise ValueError(f"unexpected PsychoScript host source at {source}")
    out = PROGRAM.parent / ("ps_host.o" if standalone else "host_trampoline.o")
    subprocess.run(["cc", "-std=c11", "-O2", "-fPIC", "-c", source, "-o", out], check=True)
    return out


def exercise(project, root, mode, selector, fixtures, rust, seeded=False):
    cmd = [COMPILER, root, mode, selector]
    if project == "thorn" and mode == "--entry":
        cmd = ["bash", "tests/thorn.sh", selector]
    if project == "psychoscript" and mode != "--shared":
        cmd.extend(["--native", host_object(root, True)])
    elif mode == "--entry" and "psychoscript/" in selector:
        cmd.extend(["--native", host_object(fixtures)])
    if mode == "--shared":
        cmd.append("--check")
    status, why = run(cmd, timeout=900 if project == "thorn" else 180)
    if status != "ok":
        return "compile", why
    if mode != "--test":
        return "ok", ""
    with tempfile.TemporaryDirectory() as tmp:
        env = dict(PATH="/usr/bin:/bin", HOME=tmp, TMPDIR=tmp)
        if project == "thermite":
            env["THERMITE_VAULT_OUT"] = tmp
            if rust:
                env["THERMITE_TEST_RUST"] = str(rust.resolve())
        cwd = fixtures / "blood" if project == "thermite" else tmp
        # The full RegExp stress case repeatedly converts offsets in long strings.
        timeout = 900 if project == "psychoscript" and selector.startswith('"sync_dev #404:') else 180
        status, why = run([PROGRAM], cwd=cwd, env=env, timeout=timeout)
        if status != "ok":
            return "runtime", why or status
        if seeded:
            for seed in (1, 2, 3, 42, 100, 65535, 2**64 - 1):
                status, why = run([PROGRAM, str(seed)], cwd=cwd, env=env)
                if status != "ok":
                    return "runtime", f"seed {seed} failed {why or status}"
            if run([PROGRAM, "invalid"], cwd=cwd, env=env)[0] != "2":
                return "runtime", "accepted invalid seed"
        if not rust and selector.startswith('"store round trips a Rust apply'):
            return "skipped", "requires --rust-thermite"
        return "ok", ""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--corpus", type=Path, default=Path("target/corpus"))
    parser.add_argument("--fixtures", type=Path, default=Path("target/upstream-thermite"))
    parser.add_argument("--rust-thermite", type=Path)
    parser.add_argument("--allow-missing-rust", action="store_true",
                        help="report the optional cross-implementation test as skipped")
    parser.add_argument("--filter", default="")
    parser.add_argument("--output", type=Path, default=Path("target/upstream.jsonl"))
    parser.add_argument("projects", nargs="*")
    args = parser.parse_args()
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    projects = args.projects or list(MANIFEST)
    if "thermite" in projects:
        if not (args.fixtures / "blood/thermite/testdata/prepare-golden.json").is_file():
            parser.error("missing Thermite checkout at " + MANIFEST["thermite"]["commit"])
        # Some upstream cases use fixed paths even with a private TMPDIR.
        for pattern in ("thermite-blood-*", "thermite-plugin-test-*.txt"):
            for existing in Path("/tmp").glob(pattern):
                parser.error(f"upstream scratch path already occupied: {existing}")
    if args.rust_thermite and not os.access(args.rust_thermite, os.X_OK):
        parser.error("Rust Thermite executable is not accessible")
    checks = failed = 0
    with args.output.open("w") as log:
        for name in projects:
            root = args.corpus / name
            if name == "thorn":
                print(f"Thorn native workspace at {MANIFEST[name]['commit'][:7]} with public regex from Thermite")

            if not root.is_dir():
                parser.error(f"missing sources in {root}")
            counts = collections.Counter()
            seeded = set()
            for mode, selector in sorted(cases(root, seeded)):
                if not re.search(args.filter, selector):
                    continue
                checks += 1
                status, why = exercise(name, root, mode, selector, args.fixtures,
                                       args.rust_thermite, selector in seeded)
                counts[mode, status] += 1
                failed += status != "ok" and not (args.allow_missing_rust and status == "skipped")
                print(json.dumps(dict(project=name, mode=mode, selector=selector,
                                      status=status, reason=why)), file=log, flush=True)
                if status != "ok":
                    print(name, status, selector, why, flush=True)
            print(name, dict(counts), flush=True)
    if not checks:
        parser.error("no matching tests or programs")
    raise SystemExit(int(failed != 0))


if __name__ == "__main__":
    main()
