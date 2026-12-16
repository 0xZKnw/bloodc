use super::*;

// Use the linker shipped with rustc, matching the runtime archive.
fn linker() -> R<std::path::PathBuf> {
    let out = Command::new("rustc")
        .args(["--print", "target-libdir"])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("cannot find rustc target library directory".into());
    }
    let dir = String::from_utf8(out.stdout).map_err(|e| e.to_string())?;
    Ok(Path::new(dir.trim())
        .parent()
        .ok_or("invalid rustc library path")?
        .join("bin/rust-lld"))
}

pub fn build(ir: &str, names: &str, check: bool) -> R<()> {
    fs::create_dir_all("target").map_err(|e| e.to_string())?;
    fs::write("target/program.wasm.ll", ir).map_err(|e| e.to_string())?;
    let status = Command::new(std::env::var_os("WASM_CC").unwrap_or_else(|| "clang".into()))
        .args([
            "--target=wasm32-unknown-unknown",
            "-Wno-override-module",
            "-x",
            "ir",
            "-c",
            "target/program.wasm.ll",
            "-o",
            "target/program.wasm.o",
        ])
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(
            "wasm32 compilation failed (set WASM_CC to a Clang with the wasm32 target)".into(),
        );
    }
    if check {
        return Ok(());
    }
    let lib = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rt/target/wasm32-unknown-unknown/release/librt.a"
    );
    if !Path::new(lib).is_file() {
        return Err("run make wasm-runtime first".into());
    }
    let mut ld = Command::new(linker()?);
    ld.args([
        "-flavor",
        "wasm",
        "--no-entry",
        "--strip-all",
        "--export-memory",
        "--export=blood_alloc",
        "--export=blood_free",
        "--fatal-warnings",
    ]);
    for name in names.split(',') {
        ld.arg(format!("--export={name}"));
    }
    let status = ld
        .args(["target/program.wasm.o", lib, "-o", "target/libblood.wasm"])
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("wasm32 link failed".into());
    }
    println!(
        "{} exports -> target/libblood.wasm",
        names.split(',').count()
    );
    Ok(())
}
