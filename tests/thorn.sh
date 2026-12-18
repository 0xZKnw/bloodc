#!/usr/bin/env bash
# Build the pinned upstream Mac CLI and both embedding examples with BloodC.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD
[[ $(uname -sm) == 'Darwin arm64' ]] || { echo 'Thorn native check requires Apple silicon' >&2; exit 1; }
base="$root/target/thorn-build-916dd0c"
mkdir -p "$base"
checkout() {
    local project=$1 commit=$2 dir="$base/${3:-$1}"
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
checkout thorn 916dd0c7f464bf23bc1d1c288f0dc3a1f58c2cce
# The optional upstream toolchain check needs prebuilt Node on Darwin.
# Keep that fixture separate from the registry embedded in the binary.
if [[ ${1:-} == --tools ]]; then
    [[ -x $base/thorn/bin/thorn ]] || { echo 'Run make thorn-test first' >&2; exit 1; }
    checkout thorn-packages f8fc0ad2fe5e0b7d5387b0b98685469167bb7285 mac-tools
    workspace=$(mktemp -d "$base/tools.XXXXXXXX")
    trap 'chmod -R u+w "$workspace"; rm -rf "$workspace"' EXIT
    mkdir "$workspace/tmp"
    env -i HOME="$workspace" THORN_HOME="$workspace/store" TMPDIR="$workspace/tmp" \
        THORN_REGISTRY="$base/mac-tools" PATH=/usr/bin:/bin:/usr/sbin:/sbin \
        bash "$base/thorn/tests/macos-tools.sh"
    exit
fi
checkout thorn-packages f9f95bb3df93c1b6061691409e0fbb581ccafb10
checkout psychoscript 792cf61ad96db5a7bfc3074b80e8f5ce043b7b0d
checkout casket aac4200949496e3ae3112e4cdd27910e9018d848
checkout thermite ebdfb7bec21680ffb237337c4534891080a8c555
cd "$base/thorn"
mkdir -p pkg bin .cache
[[ -d psychoscript ]] || cp -R ../psychoscript/blood/psychoscript .
[[ -d pkg/casket ]] || cp -R ../casket/lib pkg/casket
# The upstream deps.sh asks for blood-private. Use Thermite's public vendored regex.
[[ -d pkg/regex ]] || cp -R ../thermite/blood/pkg/regex pkg/regex
THORN_OPT="$(brew --prefix)/opt"
THORN_CC=$(command -v clang)
export THORN_DARWIN=1 THORN_OPT THORN_CC
export THORN_BUILD="$PWD" THORN_LIB="$PWD/.cache/native/usr/lib" THORN_REGISTRY="$base/thorn-packages"
if [[ ! -s .cache/host.o || ! -s .cache/assets.o || ! -s .cache/host-file.o ]]; then
    # Use installed Homebrew versions for this local build. Leave the upstream
    # checkout, archive hashes and compiler version checks for official builds intact.
    grep -v '^brew ' scripts/native.lock > .cache/native.lock
    while read -r kind name version; do
        [[ $kind == brew ]] || continue
        installed=$(brew list --versions "$name")
        echo "Thorn native dependency: $installed (upstream $version)"
        echo "brew $installed" >> .cache/native.lock
    done < scripts/native.lock
    sed 's@scripts/native.lock@.cache/native.lock@g' scripts/native > .cache/native-build
    bash .cache/native-build
    sed -e '/^if \[\[ -z \$imported \]\]; then$/,/^fi$/d' -e '/^scripts\/native$/d' -e '/^"\$THORN_CC" -c native\/assets.S -o .cache\/assets.o$/q' build.sh |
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
"$root/target/release/bloodc" . --entry cli/main.blood --check
build cli/main.blood
build examples/embed/app/main.blood
build tests/embedding/main.blood
bash tests/macos.sh
bash tests/profile.sh
bash tests/catalog.sh
# BSD script takes argv and echoes an EOF marker when stdin is /dev/null.
# Keep the upstream TTY checks, including colored, plain and JSON output.
bash -c '
    script() {
        [[ $1 == -qec && $3 == /dev/null ]] || return 1
        /usr/bin/script -q /dev/null /bin/bash -c "$2" </dev/null | sed "s/^$(printf "^D\b\b")//"
    }
    source "$0"
' tests/cli.sh
# Keep the fixture and every assertion. Supply the prebuilt consumer in
# place of the SDK build, which calls the unavailable official compiler.
{
    echo 'set -euo pipefail'
    echo 'tmp=$(mktemp -d "$PWD/.cache/library.XXXXXXXX")'
    grep '^trap ' tests/library.sh
    echo 'repo=$PWD'
    echo 'cp bin/consumer "$tmp/"'
    echo 'cd "$tmp"'
    sed -n '/^source .*lib.sh/,/^# Hosts reach/{ /^# Hosts reach/!p; }' tests/library.sh
    grep '^echo "standalone Blood host passed"' tests/library.sh
} | bash

# Use the negative example from the SDK test with the same compiler as the host.
(
    tmp=$(mktemp -d "$PWD/.cache/sealed.XXXXXXXX")
    trap 'rm -r "$tmp"' EXIT
    sed -n '/^namespace sealed;/,/^BLOOD$/ { /^BLOOD$/!p; }' tests/library.sh > "$tmp/main.blood"
    entry="${tmp#"$PWD/"}"/main.blood
    if "$root/target/release/bloodc" . --entry "$entry" --check >"$tmp/log" 2>&1; then
        echo "Engine built outside open()" >&2
        exit 1
    fi
    grep -q 'priv struct literal' "$tmp/log" || { cat "$tmp/log"; exit 1; }
)

# Darwin's upstream sandbox has no C compiler for GNU Make. Run the
# unmodified demo against a verified snapshot of Thorn's offline fixture.
(
    source tests/lib.sh
    tmp=$(mktemp -d "$PWD/.cache/example.XXXXXXXX")
    trap 'chmod -R u+w "$tmp"; rm -rf "$tmp"' EXIT
    hello_registry "$tmp/registry"
    git -C "$tmp/registry" init -q
    git -C "$tmp/registry" add .
    git -C "$tmp/registry" -c user.name=test -c user.email=test@example.org commit -qm hello
    env -i THORN_REGISTRY_URL="$tmp/registry" THORN_HOME="$tmp/example/store" \
        PATH=/empty THORN_OFFLINE=1 bin/thorn registry update
    env -i PATH=/empty bin/demo "$tmp/example" >"$tmp/out"
    grep -Eqx 'steps: [0-9]+, [0-9]+ built, hello@1.0.0: hello' "$tmp/out" || { cat "$tmp/out"; exit 1; }
    echo 'Thorn embedded demo passed'
)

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
