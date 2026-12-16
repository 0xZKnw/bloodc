#!/usr/bin/env bash
# Build the pinned upstream Mac CLI and both embedding examples with BloodC.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD
[[ $(uname -sm) == 'Darwin arm64' ]] || { echo 'Thorn native check requires Apple silicon' >&2; exit 1; }
base="$root/target/thorn-build"
mkdir -p "$base"
checkout() {
    local project=$1 commit=$2 dir="$base/$1"
    if [[ ! -e $dir ]]; then
        local temp
        temp=$(mktemp -d "$base/source.XXXXXXXX")
        git -C "$temp" init -q
        git -C "$temp" fetch -q --depth=1 "https://github.com/anomalyco/$project.git" "$commit"
        git -C "$temp" checkout -q --detach FETCH_HEAD
        mv "$temp" "$dir"
    fi
    [[ $(git -C "$dir" rev-parse HEAD) == "$commit" ]] || { echo "unexpected revision in $dir" >&2; exit 1; }
    git -C "$dir" diff --exit-code HEAD -- .
}
checkout thorn 9520c15d0851596de3e9d644ea356f32e4adc00f
checkout thorn-packages f8fc0ad2fe5e0b7d5387b0b98685469167bb7285
checkout psychoscript 792cf61ad96db5a7bfc3074b80e8f5ce043b7b0d
checkout casket 2dc1267975c26dcd78a2da62bdadfa6eb940063d
checkout thermite cdf23f6282a770307c2e441a2bddd00e19e9dbf6
cd "$base/thorn"
mkdir -p pkg bin
[[ -d psychoscript ]] || cp -R ../psychoscript/blood/psychoscript .
[[ -d pkg/casket ]] || cp -R ../casket/lib pkg/casket
# The upstream deps.sh asks for blood-private. Use Thermite's public vendored regex.
[[ -d pkg/regex ]] || cp -R ../thermite/blood/pkg/regex pkg/regex
export THORN_DARWIN=1 THORN_OPT="$(brew --prefix)/opt" THORN_CC="$(command -v clang)"
export THORN_BUILD="$PWD" THORN_LIB="$PWD/.cache/native/usr/lib" THORN_REGISTRY="$base/thorn-packages"
if [[ ! -s .cache/host.o || ! -s .cache/assets.o || ! -s .cache/host-file.o ]]; then
    # Keep upstream's checksum checks, registry packaging and native build.
    # Stop before its invocation of the private compiler.
    sed '/^"\$THORN_CC" -c native\/assets.S -o .cache\/assets.o$/q' build.sh |
        sed 's@-c native/host.c -o .*@-Dthorn_capture=thorn_capture_file -c native/host.c -o .cache/host-file.o@' | bash
fi
"$THORN_CC" -std=c11 -O2 -Wall -Wextra -Werror -c "$root/tests/thorn_capture.c" -o .cache/capture.o
ld -r .cache/host-file.o .cache/capture.o -o .cache/host.o
build() {
    local entry=$1 output
    case "$entry" in
        cli/main.blood) output=thorn ;;
        tests/embedding/main.blood) output=consumer ;;
        examples/embed/app/main.blood) output=demo ;;
        *) echo "unexpected Thorn entry $entry" >&2; exit 1 ;;
    esac
    "$root/target/release/bloodc" . --entry "$entry" --object
    bash scripts/link target/program.o "$root/rt/target/release/librt.a" -ldl -lpthread -lm -o "bin/$output"
    cp "bin/$output" "$root/target/$output"
}
if [[ $# -gt 0 ]]; then
    build "$1"
    exit
fi
build cli/main.blood
build examples/embed/app/main.blood
build tests/embedding/main.blood
bash tests/macos.sh
# Keep the fixture and every assertion. Supply the prebuilt consumer in
# place of the SDK build, which calls the unavailable official compiler.
{
    echo 'set -euo pipefail'
    echo 'tmp=$(mktemp -d "$PWD/.cache/library.XXXXXXXX")'
    grep '^trap ' tests/library.sh
    echo 'cp bin/consumer "$tmp/"'
    echo 'cd "$tmp"'
    sed -n '/^mkdir -p data\/mirror/,$p' tests/library.sh
} | bash

# A failed build must preserve the tail of both streams, even past pipe capacity.
(
    tmp=$(mktemp -d "$PWD/.cache/log.XXXXXXXX")
    trap 'chmod -R u+w "$tmp"; rm -r "$tmp"' EXIT
    cd "$tmp"
    mkdir home
    cat > fail.js <<'JS'
export default thorn.build({
  name: "logcheck",
  script: `
    awk 'BEGIN { for (i=0;i<20000;i++) print "0123456789" }'
    echo log-stdout
    echo log-stderr >&2
    exit 23
  `,
})
JS
    if env -i HOME="$tmp/home" THORN_HOME="$tmp/store" PATH=/empty THORN_OFFLINE=1 \
        ../../bin/thorn build fail.js >log 2>&1; then exit 1; fi
    grep -qx log-stdout log
    grep -qx log-stderr log
    grep -q 'build exited 23' log
    echo 'Thorn log pressure and failure status passed'
)
