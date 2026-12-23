//! What `std` would otherwise provide to the library builds: an allocator and a panic handler.
use core::alloc::{GlobalAlloc, Layout};

struct Heap;
#[global_allocator]
static HEAP: Heap = Heap;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    #[cfg(target_arch = "wasm32")]
    core::arch::wasm32::unreachable();
    #[cfg(not(target_arch = "wasm32"))]
    // SAFETY: always sound.
    unsafe {
        abort()
    }
}

// Precompiled parts of `core` mention it in their unwind tables, but nothing here ever unwinds. It
// is weak, so that programs may also link Rust libraries that bring the real one.
#[cfg(target_vendor = "apple")]
core::arch::global_asm!(
    ".globl _rust_eh_personality",
    ".weak_definition _rust_eh_personality",
    ".p2align 2",
    "_rust_eh_personality:",
    "ret",
);
#[cfg(not(any(target_arch = "wasm32", target_vendor = "apple", windows)))]
core::arch::global_asm!(".weak rust_eh_personality", ".p2align 2", "rust_eh_personality:", "ret");
#[cfg(windows)]
#[unsafe(no_mangle)]
extern "C" fn rust_eh_personality() {}

#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(unix, link(name = "c"))]
unsafe extern "C" {
    fn malloc(size: usize) -> *mut u8;
    fn realloc(p: *mut u8, size: usize) -> *mut u8;
    fn free(p: *mut u8);
    fn abort() -> !;
}
#[cfg(not(target_arch = "wasm32"))]
// SAFETY: nothing in this crate asks for more than `malloc`'s 16-byte alignment.
unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        unsafe { malloc(l.size()) }
    }
    unsafe fn dealloc(&self, p: *mut u8, _: Layout) {
        unsafe { free(p) }
    }
    unsafe fn realloc(&self, p: *mut u8, _: Layout, size: usize) -> *mut u8 {
        unsafe { realloc(p, size) }
    }
}

/// Power-of-two size classes with free lists: a few hundred bytes of code and O(1) everything.
/// Fragmentation is bounded because almost all data lives in arenas.
#[cfg(target_arch = "wasm32")]
mod wasm {
    use core::cell::UnsafeCell;
    pub struct State(pub UnsafeCell<([usize; 32], usize, usize)>);
    // SAFETY: this WebAssembly module has no threads.
    unsafe impl Sync for State {}
    /// Free lists, start and end of untouched memory.
    pub static STATE: State = State(UnsafeCell::new(([0; 32], 0, 0)));
    pub fn class(size: usize) -> usize {
        size.max(16).next_power_of_two().trailing_zeros() as usize
    }
}
#[cfg(target_arch = "wasm32")]
// SAFETY: blocks are disjoint, 16-byte aligned and at least as large as requested.
unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        use core::arch::wasm32::{memory_grow, memory_size};
        if l.size() > 1 << 30 {
            return core::ptr::null_mut();
        }
        let k = wasm::class(l.size());
        unsafe {
            let (free, start, end) = &mut *wasm::STATE.0.get();
            if free[k] != 0 {
                let p = free[k];
                free[k] = *(p as *const usize);
                return p as *mut u8;
            }
            let size = 1 << k;
            if size > *end - *start {
                let pages = (size + 0xffff) >> 16;
                let at = memory_grow::<0>(pages);
                if at == usize::MAX {
                    return core::ptr::null_mut();
                }
                if at << 16 != *end {
                    *start = at << 16;
                }
                *end = memory_size::<0>() << 16;
            }
            let p = *start;
            *start += size;
            p as *mut u8
        }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe {
            let free = &mut (*wasm::STATE.0.get()).0[wasm::class(l.size())];
            *(p as *mut usize) = *free;
            *free = p as usize;
        }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        if size <= 1 << 30 && wasm::class(size) == wasm::class(l.size()) {
            return p;
        }
        unsafe {
            let q = self.alloc(Layout::from_size_align_unchecked(size, l.align()));
            if !q.is_null() {
                core::ptr::copy_nonoverlapping(p, q, size.min(l.size()));
                self.dealloc(p, l);
            }
            q
        }
    }
}
