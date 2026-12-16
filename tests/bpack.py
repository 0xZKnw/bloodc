"""Offline OCI and isolated RUN integration, with no external container daemon."""
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile


def digest(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def inspect(path):
    with tarfile.open(path) as archive:
        def read(name):
            return archive.extractfile(name).read()

        def blob(desc):
            data = read("blobs/" + desc["digest"].replace(":", "/"))
            assert len(data) == desc["size"] and digest(data) == desc["digest"]
            return data

        entry, = json.loads(read("index.json"))["manifests"]
        manifest = json.loads(blob(entry))
        cfg = json.loads(blob(manifest["config"]))
        legacy, = json.loads(read("manifest.json"))
        assert json.loads(read(legacy["Config"])) == cfg
        layers = [blob(d) for d in manifest["layers"]]
        assert [digest(layer) for layer in layers] == cfg["rootfs"]["diff_ids"]
        assert [read(name) for name in legacy["Layers"]] == layers
        return cfg, layers


def verify(binary, root):
    ctx = root / "context"
    ctx.mkdir()
    recipe = ctx / "Dockerfile"
    output = root / "image.tar"
    dest = ["-o", f"type=oci,dest={output}"]
    env = dict(PATH="", HOME=str(root), BPACK_STORE=str(root / "images"))

    def build(*flags, error=0):
        proc = subprocess.run([binary, "build", *flags, ctx], env=env,
                              capture_output=True, timeout=40)
        assert proc.returncode == error, (proc.returncode, proc.stderr)
        return proc.stderr

    src = ctx / "input"
    src.write_bytes(b"one")
    (ctx / "ignore.me").touch()
    (ctx / ".dockerignore").write_text("*.me\n")
    recipe.write_text("""ARG BASE=scratch
FROM ${BASE} AS builder
ARG MSG=default
ENV VALUE=$MSG
WORKDIR /src
COPY . .
FROM scratch
COPY --chmod=0755 --from=builder /src/input /app/entry
LABEL purpose=test
EXPOSE 8080
ENTRYPOINT ["/app/entry"]
""")
    build("--target", "builder", "-t", "seed", "--build-arg", "MSG=hello")
    build(*dest, "--platform", "linux/arm64")
    cfg, layers = inspect(output)
    assert cfg["architecture"] == "arm64"
    assert cfg["config"]["Labels"] == {"purpose": "test"}
    assert cfg["config"]["ExposedPorts"] == {"8080/tcp": {}}
    assert cfg["config"]["Entrypoint"] == ["/app/entry"]
    layer, = layers
    with tarfile.open(fileobj=io.BytesIO(layer)) as tree:
        assert tree.getmember("app/entry").mode == 0o755
        assert tree.extractfile("app/entry").read() == b"one"
    before = output.read_bytes()
    build(*dest, "--platform", "linux/arm64")
    assert output.read_bytes() == before
    assert b"unknown target" in build(*dest, "--target", "missing", error=2)
    assert output.read_bytes() == before
    recipe.write_text("FROM seed\nLABEL derived=yes\n")
    build(*dest)
    cfg, layers = inspect(output)
    assert "VALUE=hello" in cfg["config"]["Env"]
    assert cfg["config"]["WorkingDir"] == "/src"
    with tarfile.open(fileobj=io.BytesIO(layers[-1])) as tree:
        assert "src/ignore.me" not in tree.getnames()
        assert tree.extractfile("src/input").read() == b"one"
    before = output.read_bytes()
    recipe.write_text("FROM scratch\nRUN exit 17\n")
    assert b"RUN requires" in build(*dest, "--platform", "linux/arm64", error=2)
    assert output.read_bytes() == before

    if sys.platform != "linux":
        assert b"Linux namespaces" in build(*dest, "--network=none", error=2)
        return
    if not shutil.which("unshare") or subprocess.run(["unshare", "-Ur", "true"]).returncode:
        print("RUN unavailable, user namespaces blocked on this host")
        return
    # Copy a local shell and its loader into an otherwise empty test image.
    shell = Path("/bin/sh").resolve()
    shutil.copyfile(shell, ctx / "sh")
    recipe_text = "FROM scratch\nCOPY --chmod=0755 sh /bin/sh\n"
    libs = subprocess.check_output(["ldd", shell], text=True)
    for i, lib in enumerate(re.findall(r"(/[^\s]+)", libs)):
        shutil.copyfile(lib, ctx / f"lib{i}")
        recipe_text += f"COPY --chmod=0755 lib{i} {lib}\n"
    recipe.write_text(recipe_text + "ENV MSG=inside\nRUN echo \"$MSG\" > /result\n")
    flags = [*dest, "--network=none"]
    build(*flags)
    _, layers = inspect(output)
    with tarfile.open(fileobj=io.BytesIO(layers[-1])) as tree:
        assert tree.extractfile("result").read() == b"inside\n"
    assert b"  cached" in build(*flags)
    assert b"  cached" not in build(*flags, "--no-cache")
    before = output.read_bytes()
    recipe.write_text(recipe_text + 'RUN ["/bin/sh","-c","exit 17"]\n')
    assert b"exit status 17" in build(*flags, error=2)
    assert output.read_bytes() == before
    print("isolated RUN, cache and failed publication passed")


if __name__ == "__main__":
    if not __debug__:
        sys.exit("assertions required")
    with tempfile.TemporaryDirectory() as tmp:
        verify(Path(sys.argv[1]).resolve(), Path(tmp))
    print("multi-stage OCI checks passed")
