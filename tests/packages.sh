#!/bin/sh
set -eu
tool="$PWD/target/release/bloodc"
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
mkdir -p "$root/app" "$root/libs/math/src" "$root/libs/unrelated" "$root/shared"
echo 'Workspace { members: ["app","libs/*"] }' >"$root/workspace.blood"
echo 'Package {name:"app",entry:"client.start",deps:[Dep{name:"math"}]}' >"$root/app/package.blood"
echo 'namespace client; fn start()->u8{assert math.answer()==42; 0}' >"$root/app/main.blood"
echo 'Package {name:"math",src:"src",deps:[Dep{name:"shared", path:"../../shared"}]}' >"$root/libs/math/package.blood"
echo 'namespace math; pub fn answer()->u8{shared.value()} priv fn hidden()->u8{1}' >"$root/libs/math/src/math.blood"
echo 'Package {name:"shared"}' >"$root/shared/package.blood"
echo 'namespace shared; pub fn value()->u8{42}' >"$root/shared/data.blood"
echo 'Package {name:"unrelated"}' >"$root/libs/unrelated/package.blood"
echo 'fn broken() { "never closed' >"$root/libs/unrelated/invalid.blood"
echo 'fn broken() { "never closed' >"$root/libs/math/invalid.blood"
"$tool" "$root" --package app
./target/program
"$tool" "$root/app/package.blood" --check
(cd "$root/app" && "$tool" package.blood --check)
reject(){
    if "$tool" "$root" --package app --check >"$root/log" 2>&1; then echo "unexpected success for $1";exit 1;fi
    grep -F "$1" "$root/log"
}
echo 'namespace client; fn start()->u8{math.hidden()}' >"$root/app/main.blood"
reject 'private symbol'
echo 'namespace client; fn start()->u8{shared.value()}' >"$root/app/main.blood"
reject 'undeclared dependency'
echo 'Package {name:"shared",deps:[Dep{name:"app"}]}' >"$root/shared/package.blood"
reject 'package cycle'
echo 'Package {name:"other"}' >"$root/shared/package.blood"
reject 'expected package shared'
echo 'Package {name:"app",deps:[Dep{name:"missing"}]}' >"$root/app/package.blood"
reject 'missing dependency'
echo 'Package {name:"math"}' >"$root/libs/unrelated/package.blood"
reject 'duplicate package'
