//! Stopping an image conversion half-way. A thread working under [stoppable] can ask, between its steps, whether its
//! batch was stopped, and the slow encoders (WebP, JPEG XL) ask the same while they work: they end with an error then.

use std::cell::Cell;
use std::ffi::c_int;
use std::sync::atomic::{AtomicBool, Ordering};

thread_local! {
    static FLAG: Cell<*const AtomicBool> = const { Cell::new(std::ptr::null()) };
}

/// Runs `work`; what it converts on this thread ends early once `flag` is set.
pub fn stoppable<R>(flag: &AtomicBool, work: impl FnOnce() -> R) -> R {
    struct Restore(*const AtomicBool);
    impl Drop for Restore {
        fn drop(&mut self) {
            FLAG.set(self.0);
        }
    }
    let _restore = Restore(FLAG.replace(flag));
    work()
}

/// Whether the work on this thread is to end.
pub fn requested() -> bool {
    cf_stop_requested(cf_stop_flag()) != 0
}

/// This thread's flag (null outside [stoppable]), for an encoder to keep while it runs.
#[unsafe(no_mangle)]
extern "C" fn cf_stop_flag() -> *const AtomicBool {
    FLAG.get()
}

/// Called from the encoders' own threads too, always within the encode that [stoppable] encloses.
#[unsafe(no_mangle)]
extern "C" fn cf_stop_requested(flag: *const AtomicBool) -> c_int {
    // The flag is borrowed for as long as `stoppable` runs, and so for every call made inside it.
    unsafe { flag.as_ref() }.is_some_and(|f| f.load(Ordering::Relaxed)) as c_int
}
