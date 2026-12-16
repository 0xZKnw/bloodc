#!/bin/sh
set -eu
tool=./target/release/bloodc
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
reject(){
    printf '%s\n' "$1" >"$tmp/input.blood"
    if "$tool" "$tmp/input.blood" 2>"$tmp/log"; then echo "unexpected success";exit 1;fi
    grep -F -- "$2" "$tmp/log"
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
reject 'fn main()->u8{256}' '256 out of range for u8'
reject 'fn main()->u8{let n:i8=-129 0}' '-129 out of range for i8'
reject 'fn main()->u8{let n=0x100u8 0}' '256 out of range for u8'
reject 'fn main()->u8{let n=1u42 0}' 'invalid integer suffix'
reject 'fn main()->u8{let n:u8="oops" 0}' 'expected u8, found str'
reject 'fn main()->u8{let n:u8=0 n=true 0}' 'expected u8, found bool'
reject 'fn main()->u8{return false}' 'expected u8, found bool'
reject 'fn main()->u8{return}' 'missing return value'
reject 'fn main()->u8{true}' 'expected u8, found bool'
reject 'fn f(x:u8){} fn main()->u8{f(256) 0}' 'argument 1: 256 out of range'
reject 'fn f(x:str){} fn main()->u8{let n:u8=2 f(n) 0}' 'argument 1: expected str'
reject 'fn f(x:u8,x:u8){} fn main()->u8{f(1,2) 0}' 'duplicate parameter'
reject 'fn f(mut a:u8,mut b:u8){} fn main()->u8{let x=1 f(mut x,mut x) 0}' 'multiple mutable arguments'
reject 'fn main()->u8{{let hidden=1} hidden}' 'unknown variable hidden'
reject 'fn main()->u8{fail 1}' 'unhandled fail'
cat >"$tmp/input.blood" <<'EOF_TEST'
test "early exit" { if true { return } assert false }
test "propagated error" { fail 1 }
EOF_TEST
"$tool" "$tmp/input.blood" --test 'early exit'
./target/program
"$tool" "$tmp/input.blood" --test 'propagated error'
if ./target/program; then echo 'uncaught test failure returned success'; exit 1; fi
reject 'struct S{n:u8} fn main()->u8{let s=S{bad:1} 0}' 'S.bad: unknown field'
reject 'struct S{n:u8} fn main()->u8{let s=S{n:1,n:2} 0}' 'duplicate field S.n'
reject 'struct S{n:u8,n:str} fn main()->u8{let s=S{} 0}' 'duplicate field S.n'
reject 'struct S{n:u8} fn main()->u8{let s=S{n:true} 0}' 'S.n: expected u8, found bool'
reject 'struct S{n:u8} fn main()->u8{let s=S{n} 0}' 'unknown variable n'
reject 'fn main()->u8{if 1 {return 1} 0}' 'expected bool, found integer'
reject 'fn main()->u8{while "no" {} 0}' 'expected bool, found str'
reject 'fn main()->u8{assert 1; 0}' 'expected bool, found integer'
reject 'fn flag()->bool{true} fn main()->u8{flag()}' 'expected u8, found bool'
reject 'fn flag()->bool{true} fn take(n:u8){} fn main()->u8{take(flag()) 0}' 'argument 1: expected u8'
reject 'fn main()->u8{let n = 1 n=false 0}' 'found bool'
reject 'fn main()->u8{let flag:bool=2+3 0}' 'expected bool'
reject 'fn main()->u8{if true && 3 {return 1} 0}' 'expected bool'
reject 'fn main()->u8{let n=true + 1 0}' 'operator + does not accept bool'
reject 'fn main()->u8{let x=2 if !x {return 1} 0}' 'expected bool'
reject 'struct S{n:u8} fn main()->u8{let s=S{n:1} s.n=false 0}' 'expected u8'
reject 'struct S{n:u8} fn f(mut a:u8,mut b:u8){} fn main()->u8{let s=S{n:1} f(mut s.n,mut s.n) 0}' 'multiple mutable arguments'
reject 'struct S{n:u8} fn f(mut a:S,mut b:u8){} fn main()->u8{let s=S{n:1} f(mut s,mut s.n) 0}' 'multiple mutable arguments'
reject 'fn f(mut a:u8,mut b:u8){} fn main()->u8{let xs:Vec<u8> =[1,2] let i=0 f(mut xs[i],mut xs[1]) 0}' 'multiple mutable arguments'
reject 'fn f(mut a:str,b:str){} fn main()->u8{let s="hi" f(mut s,s) 0}' 'shared and mutable arguments'
reject 'fn eat(move s:str){} fn main()->u8{let x="one" eat(move x) eat(x) 0}' 'use after move'
reject 'fn eat(move s:str){} fn main()->u8{let x="one" eat(move x) let n=x.len() 0}' 'use after move'
reject 'fn eat(move s:str){} fn main()->u8{let x="one" if true {eat(move x)} eat(x) 0}' 'use after move'
reject 'fn f() needs { Reader } {} fn main()->u8{f() 0}' 'missing service Reader'
reject 'fn f() needs { Reader } {} fn g(){f()} fn main()->u8{g() 0}' 'missing service Reader'
reject 'service R{fn n()->u8;} layer L:R{fn n()->u8{1}} fn f()->u8 needs {R}{R.n()} fn main()->u8{provide {L} {let n=f()} f()}' 'missing service R'
reject 'struct E{} fn f()->u8 fails {E}{fail E{}} fn main()->u8{f()?}' 'unhandled error E'
reject 'struct E{} fn f()->u8 fails {E}{fail E{}} fn main()->u8{f()}' 'fallible call f'
reject 'struct E{} struct F{} fn f()->u8 fails {F}{fail E{}} fn main()->u8{f() ?? 1}' 'unhandled error E'
reject 'struct A{} struct B{} fn main()->u8{let b:B=A{} 0}' 'expected B, found A'
reject 'struct A{} struct B{} fn f(b:B){} fn main()->u8{f(A{}) 0}' 'expected B, found A'
reject 'struct A{} fn f()->A{true} fn main()->u8{let a=f() 0}' 'expected A, found bool'
reject 'fn main()->u8{let txt=std.sys.Fs.read_text("a") ?? "" 0}' 'missing service std.sys.Fs'
reject 'fn main()->u8{let s="str" let x=move s let y="$s" 0}' 'use after move'
reject 'fn f(mut a:str,mut b:str){} fn main()->u8{let a="a" let b=a f(mut a,mut b) 0}' 'multiple mutable arguments'
reject 'fn main()->u8{let xs:Vec<u8> = [false] 0}' 'expected u8, found bool'
reject 'fn main()->u8{let xs:Vec<u8> = [0] xs.push("a") 0}' 'expected u8, found str'
reject 'fn main()->u8{let n=if true {false} else {1} 0}' 'expected bool'
reject 'fn main()->u8{let n:u8=1 let x:u8=n+256 0}' '256 out of range'
reject 'struct A{} struct B{} fn main()->u8{let x=A{} x=B{} 0}' 'expected A, found B'
reject 'struct A{n:u8} fn main()->u8{let a=A{n:2} a.missing}' 'A.missing: unknown field'
reject 'struct E{} struct F{} fn f() fails {E}{fail E{}} fn main()->u8{try{f()?} catch {F{}=>()} 0}' 'unhandled error E'
reject 'struct E{} struct F{} fn f()->u8 fails {F}{let x:Option<u8> = .None match x {.Some(n)=>n,.None=>fail E{}}} fn main()->u8{f() ?? 1}' 'unhandled error E'
