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
