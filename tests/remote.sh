#!/bin/sh
set -eu
tool="$PWD/target/release/bloodc"
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
cd "$root"
mkdir -p repo/math/src repo/libs/base repo/util app
git init -q repo
commit(){
    git -C repo add .
    git -C repo -c user.email=fixture@example.invalid -c user.name=fixture -c commit.gpgsign=false commit -qm fixture
    git -C repo rev-parse HEAD
}
manifest(){
    echo "Package{name:\"demo\",deps:[Dep{name:\"math\",git:\"file://$root/repo\",rev:\"$1\",subdir:\"$2\"}]}" >app/package.blood
}
reject(){
    expected="$1"
    shift
    if "$tool" app/package.blood --check "$@" >log 2>&1; then
        echo "unexpected success for $expected"; exit 1
    fi
    grep -F -- "$expected" log
}
echo 'namespace demo; fn main()->u8{assert math.answer()==42; 0}' >app/main.blood
echo 'Workspace{members:["math","libs/*"]}' >repo/workspace.blood
echo 'Package{name:"math",src:"src",deps:[Dep{name:"base"}]}' >repo/math/package.blood
echo 'namespace math; pub fn answer()->u8{base.number()}' >repo/math/src/math.blood
echo 'Package{name:"base",deps:[Dep{name:"util",path:"../../util"}]}' >repo/libs/base/package.blood
echo 'Package{name:"util"}' >repo/util/package.blood
echo 'namespace util; pub fn one()->u8{1}' >repo/util/one.blood
echo 'namespace base; pub fn number()->u8{41+util.one()}' >repo/libs/base/value.blood
rev=$(commit)
echo 'namespace base; pub fn number()->u8{99}' >repo/libs/base/value.blood
commit >/dev/null
manifest main math
reject "full 40-digit commit"
manifest "$rev" ../math
reject "invalid git dependency subdir"
manifest "$rev" math
reject "use --fetch"
"$tool" app/package.blood --fetch
./target/program
mv repo unavailable
"$tool" app/package.blood
./target/program
mv unavailable repo
manifest "$rev" libs/base
reject "expected package math, found base"
echo 'Package{name:"math",src:"../.."}' >repo/math/package.blood
manifest "$(commit)" math
reject "dependency path escapes repository" --fetch
echo 'Package{name:"math",deps:[Dep{name:"bad",git:"file:///bad",rev:"0000000000000000000000000000000000000000"}]}' >repo/math/package.blood
manifest "$(commit)" math
reject "remote dependency cannot fetch local files" --fetch
ln -s math.blood repo/math/src/link.blood
manifest "$(commit)" math
reject "expected a regular source file" --fetch
