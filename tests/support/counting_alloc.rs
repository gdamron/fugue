//! Counts the heap allocations and frees a piece of code makes on the
//! calling thread. Including this file installs the counting allocator for
//! the whole test binary.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

// Counted per thread, and only while a measurement is open, so tests running
// at once and the test harness do not see each other.
thread_local! {
    static MEASURING: Cell<bool> = const { Cell::new(false) };
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
    static FREES: Cell<usize> = const { Cell::new(0) };
}

struct Counting;

fn count(counter: &'static std::thread::LocalKey<Cell<usize>>) {
    if MEASURING.try_with(Cell::get).unwrap_or(false) {
        let _ = counter.try_with(|c| c.set(c.get() + 1));
    }
}

// SAFETY: every call goes to the system allocator with the caller's own
// arguments, and counting neither allocates nor unwinds. `alloc_zeroed` and
// `realloc` default to calling `alloc`, so they count too.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(&ALLOCS);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count(&FREES);
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// Closes the measurement when dropped, so a panic inside one leaves the
/// thread's next test uncounted.
struct Open;

impl Drop for Open {
    fn drop(&mut self) {
        MEASURING.set(false);
    }
}

/// Runs `f`, returning its result and the (allocations, frees) it made on
/// this thread.
pub fn measured<T>(f: impl FnOnce() -> T) -> (T, (usize, usize)) {
    ALLOCS.set(0);
    FREES.set(0);
    MEASURING.set(true);
    let open = Open;
    let out = f();
    drop(open);
    (out, (ALLOCS.get(), FREES.get()))
}
