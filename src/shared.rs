// ABI for native extensions. Slices are pointer/count pairs. Copying keeps
// foreign addresses out of the tagged arena, even for mutable arguments.
use super::*;

fn c_type(ty: &str) -> R<(&'static str, &'static str, u32)> {
    match ty {
        "f32" => Ok(("float", "float", 1)),
        "f64" => Ok(("double", "double", 2)),
        "u8" => Ok(("uint8_t", "i8", 3)),
        "i32" => Ok(("int32_t", "i32", 5)),
        "u64" => Ok(("uint64_t", "i64", 7)),
        "i64" => Ok(("int64_t", "i64", 8)),
        "u16" => Ok(("uint16_t", "i16", 6)),
        "u32" => Ok(("uint32_t", "i32", 4)),
        _ => Err(format!("unsupported export type {ty}")),
    }
}

pub fn bridge(
    external: &str,
    name: &str,
    ts: &[(String, usize)],
    wasm: bool,
) -> R<(String, String)> {
    if !external.starts_with(|c: char| c.is_ascii_alphabetic())
        || !external
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
        || external.starts_with("bc_")
        || matches!(
            external,
            "apply" | "rt" | "blood_exit" | "blood_alloc" | "blood_free" | "memory"
        )
    {
        return Err("invalid export name".into());
    }
    let mut sig = P {
        t: ts.to_vec(),
        i: 2,
        ..Default::default()
    };
    sig.need("(")?;
    let (mut params, mut header, mut args) = (vec![], vec![], vec![]);
    let (mut code, mut writeback) = (String::new(), String::new());
    while !sig.eat(")") {
        let i = args.len();
        let mutable = sig.eat("mut");
        sig.take()?;
        sig.need(":")?;
        let slice = sig.eat("[");
        let ty = sig.take()?;
        let (c, t, kind) = c_type(&ty)?;
        if slice {
            if kind >= 7 {
                return Err("unsupported 64-bit integer slice".into());
            }
            sig.need("]")?;
            let qual = if mutable { "" } else { "const " };
            header.push(format!("{qual}{c} *arg{i}, uint64_t count{i}"));
            if wasm {
                params.push(format!("ptr %p{i}, i32 %len{i}"));
                code += &format!("%n{i} = zext i32 %len{i} to i64\n");
            } else {
                params.push(format!("ptr %p{i}, i64 %n{i}"));
            }
            let m = u32::from(mutable);
            code+=&format!("%v{i} = call i64 @bc_import(ptr %p{i}, i64 %n{i}, i32 {kind}, i32 {m})\n%bad{i} = icmp eq i64 %v{i}, -1\nbr i1 %bad{i}, label %invalid, label %load{i}\nload{i}:\n");
            if mutable {
                writeback+=&format!("%saved{i} = call i32 @bc_export(ptr %p{i}, i64 %n{i}, i32 {kind}, i64 %v{i})\n%failed{i} = icmp ne i32 %saved{i}, 0\nbr i1 %failed{i}, label %invalid, label %next{i}\nnext{i}:\n");
            }
        } else {
            if mutable || ty == "u8" {
                return Err("unsupported export scalar argument".into());
            }
            header.push(format!("{c} arg{i}"));
            params.push(format!("{t} %p{i}"));
            code += &match ty.as_str() {
                "f32" => format!(
                    "%f{i} = fpext float %p{i} to double\n%v{i} = call i64 @bc_box(double %f{i})\n"
                ),
                "f64" => format!("%v{i} = call i64 @bc_box(double %p{i})\n"),
                "i64" | "u64" => format!("%v{i} = call i64 @bc_{ty}(i64 %p{i})\n"),
                "i32" => format!("%v{i} = call i64 @bc_signed(i32 %p{i})\n"),
                _ => format!("%v{i} = zext {t} %p{i} to i64\n"),
            };
        }
        args.push(format!("i64 %v{i}"));
        if !sig.eat(",") {
            sig.need(")")?;
            break;
        }
    }
    let result = if sig.eat("->") {
        sig.take()?
    } else {
        "void".into()
    };
    sig.need("{")?;
    let (c, t, conversion, ret, bad) = match result.as_str() {
        "void" => ("void", "void", "", "ret void", "ret void"),
        "i64" | "u64" => (
            if result == "u64" {
                "uint64_t"
            } else {
                "int64_t"
            },
            "i64",
            "%r = call i64 @bc_integer(i64 %result)",
            "ret i64 %r",
            "ret i64 -1",
        ),
        "i32" | "u32" => (
            if result == "u32" {
                "uint32_t"
            } else {
                "int32_t"
            },
            "i32",
            "%bits = call i64 @bc_integer(i64 %result)\n  %r = trunc i64 %bits to i32",
            "ret i32 %r",
            "ret i32 -1",
        ),
        "f64" => (
            "double",
            "double",
            "%r = call double @bc_number(i64 %result)",
            "ret double %r",
            "ret double 0x7FF8000000000000",
        ),
        "f32" => (
            "float",
            "float",
            "%d = call double @bc_number(i64 %result)\n%r = fptrunc double %d to float",
            "ret float %r",
            "ret float 0x7FF8000000000000",
        ),
        _ => return Err(format!("unsupported export return type {result}")),
    };
    let args = args.join(", ");
    let params = params.join(", ");
    let header = if header.is_empty() {
        "void".into()
    } else {
        header.join(", ")
    };
    let ir = format!(
        r#"
define {t} @{external}({params}) {{
  call void @bc_reset()
  {code}
  %result = call i64 @b_{name}({args})
  %error = call i64 @bc_error()
  %failed = icmp ne i64 %error, 0
  br i1 %failed, label %invalid, label %finish
finish:
  {writeback}
  {conversion}
  call void @bc_reset()
  {ret}
invalid:
  call void @bc_reset()
  {bad}
}}
"#
    );
    Ok((ir, format!("{c} {external}({header});\n")))
}
pub const DECL: &str = r#"
declare void @bc_reset()
declare i64 @bc_error()
declare i64 @bc_import(ptr,i64,i32,i32)
declare i32 @bc_export(ptr,i64,i32,i64)
declare i64 @bc_i64(i64)
declare i64 @bc_u64(i64)
declare i64 @bc_signed(i32)
declare i64 @bc_integer(i64)
declare i64 @bc_box(double)
declare double @bc_number(i64)
"#;
