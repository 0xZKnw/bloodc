#!/bin/sh
set -eu
tool=./target/release/bloodc
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
reject(){
    printf '%s\n' "$1" >"$tmp/input.blood"
    if "$tool" "$tmp/input.blood" 2>"$tmp/log"; then echo "unexpected success";exit 1;fi
    grep -F "$2" "$tmp/log"
}
reject 'fn main() -> u8 { missing() }' 'unresolved symbol'
reject 'fn main() -> u8 { std.unknown() }' 'unsupported primitive'
reject 'fn add(x:u8)->u8{x} fn main()->u8{add()}' 'expected 1 arguments'
reject 'fn change(mut x:u8){x=2} fn main()->u8{let n=1 change(n) n}' 'mut arguments'
reject 'fn main() -> u8 { absent }' 'unknown variable'
if "$tool" tests/hello.blood --wasm 2>"$tmp/log"; then exit 1; fi
grep -F -- '--wasm requires --shared' "$tmp/log"
reject 'fn main() -> u8 { let s = """missing }' 'unterminated multiline string'
reject 'extern service F { fn f() -> i64 = "ps_c_guard_eval"; } fn main()->u8{F.f()}' 'expected 3 arguments'
if "$tool" tests/hello.blood --native tests/hello.blood 2>"$tmp/log"; then exit 1; fi
grep -F -- '--native expects a trusted .o file' "$tmp/log"
