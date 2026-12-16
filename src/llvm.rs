use std::ffi::{c_void, CStr, CString};
type Ptr = *mut c_void;
#[link(name = "LLVM-19")]
extern "C" {
    fn LLVMInitializeX86TargetInfo();
    fn LLVMInitializeX86Target();
    fn LLVMInitializeX86TargetMC();
    fn LLVMInitializeX86AsmPrinter();
    fn LLVMGetDefaultTargetTriple() -> Ptr;
    fn LLVMGetTargetFromTriple(t: Ptr, target: *mut Ptr, msg: *mut Ptr) -> i32;
    fn LLVMCreateTargetMachine(
        t: Ptr,
        triple: Ptr,
        cpu: *const u8,
        feat: *const u8,
        level: i32,
        reloc: i32,
        model: i32,
    ) -> Ptr;
    fn LLVMContextCreate() -> Ptr;
    fn LLVMCreateMemoryBufferWithMemoryRangeCopy(p: *const u8, n: usize, name: *const u8) -> Ptr;
    fn LLVMParseIRInContext(c: Ptr, buf: Ptr, m: *mut Ptr, msg: *mut Ptr) -> i32;
    fn LLVMVerifyModule(m: Ptr, action: i32, msg: *mut Ptr) -> i32;
    fn LLVMTargetMachineEmitToFile(tm: Ptr, m: Ptr, path: *mut i8, kind: i32, msg: *mut Ptr)
        -> i32;
}
pub fn object(ir: &str) -> Result<(), String> {
    lower(ir, true)
}
pub fn verify(ir: &str) -> Result<(), String> {
    lower(ir, false)
}
fn lower(ir: &str, emit: bool) -> Result<(), String> {
    unsafe {
        LLVMInitializeX86TargetInfo();
        LLVMInitializeX86Target();
        LLVMInitializeX86TargetMC();
        LLVMInitializeX86AsmPrinter();
        let mut msg = std::ptr::null_mut();
        let mut t = msg;
        let mut m = msg;
        let tr = LLVMGetDefaultTargetTriple();
        let err = |s: Ptr| CStr::from_ptr(s.cast()).to_string_lossy().into_owned();
        if LLVMGetTargetFromTriple(tr, &mut t, &mut msg) != 0 {
            return Err(err(msg));
        }
        let tm = LLVMCreateTargetMachine(t, tr, b"generic\0".as_ptr(), b"\0".as_ptr(), 2, 2, 0);
        let buf =
            LLVMCreateMemoryBufferWithMemoryRangeCopy(ir.as_ptr(), ir.len(), b"blood\0".as_ptr());
        if LLVMParseIRInContext(LLVMContextCreate(), buf, &mut m, &mut msg) != 0
            || LLVMVerifyModule(m, 2, &mut msg) != 0
        {
            return Err(err(msg));
        }
        if !emit {
            return Ok(());
        }
        let path = CString::new("target/program.o").unwrap();
        if LLVMTargetMachineEmitToFile(tm, m, path.as_ptr() as *mut _, 1, &mut msg) != 0 {
            return Err(err(msg));
        }
        Ok(())
    }
}
