// Browser slabs outlive the per-call arena. Keep ownership here so a wrong
// size, double free or oversized slice never reaches the allocator or Rust FFI.
use std::{cell::RefCell, collections::BTreeMap};

struct Slab {
    data: Box<[u128]>,
    bytes: usize,
}
thread_local! {
    static SLABS:RefCell<BTreeMap<usize,Slab>>=const {RefCell::new(BTreeMap::new())};
}
#[no_mangle]
pub extern "C" fn blood_alloc(bytes: usize, align: usize) -> *mut u8 {
    if !align.is_power_of_two() || align > 16 {
        return std::ptr::null_mut();
    }
    let len = bytes.max(1).div_ceil(16);
    let mut buf = Vec::<u128>::new();
    if buf.try_reserve_exact(len).is_err() {
        return std::ptr::null_mut();
    }
    buf.resize(len, 0);
    let mut data = buf.into_boxed_slice();
    let ptr = data.as_mut_ptr().cast::<u8>();
    SLABS.with_borrow_mut(|slabs| slabs.insert(ptr as usize, Slab { data, bytes }));
    ptr
}

#[no_mangle]
pub extern "C" fn blood_free(ptr: *mut u8, bytes: usize) {
    SLABS.with_borrow_mut(|slabs| {
        let key = ptr as usize;
        if slabs.get(&key).is_some_and(|s| s.bytes == bytes) {
            slabs.remove(&key);
        }
    });
}

pub fn fits(ptr: *const u8, n: u64, kind: u32) -> bool {
    let size = match kind {
        1 | 4 | 5 => 4,
        2 => 8,
        3 => 1,
        6 => 2,
        _ => return false,
    };
    let addr = ptr as usize;
    SLABS.with_borrow(|slabs| {
        slabs.range(..=addr).next_back().is_some_and(|(_, slab)| {
            let offset = addr - slab.data.as_ptr() as usize;
            offset <= slab.bytes && n <= ((slab.bytes - offset) / size) as u64
        })
    })
}
