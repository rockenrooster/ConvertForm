//! Batch worker threads keep the big pixel buffers they used for the next picture. A 24-MP photo needs 72 MB to decode;
//! a fresh 72 MB allocation is 18,000 page faults, served one at a time per process, so 32 workers allocating afresh
//! for every file spend much of their time waiting on each other. Reused buffers are already in memory.
//!
//! Only threads that call [keep_buffers] keep any (batch workers, which end with their batch); elsewhere buffers are
//! freed as usual. The C decoders allocate through [crate::cf_rust_alloc], which takes from the same pool.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Mutex;

/// At most this many spare buffers per thread (the decode and resize buffers of one picture, and its output).
const KEEP: usize = 3;
/// Spare buffers above this size are freed rather than kept (a one-off 300-MP panorama).
const KEEP_MAX: usize = 512 * 1024 * 1024;

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    static SPARE: RefCell<Vec<Vec<u8>>> = const { RefCell::new(Vec::new()) };
}

/// Capacities of buffers lent to C code, by address (process-wide: C code may hand a buffer to another thread).
static LENT: Mutex<Option<HashMap<usize, usize>>> = Mutex::new(None);

/// This thread keeps spare buffers from now on, until it ends.
pub fn keep_buffers() {
    ENABLED.with(|enabled| enabled.set(true));
}

/// A buffer of exactly `len` bytes with unspecified contents (the caller overwrites all of it).
pub fn take(len: usize) -> Vec<u8> {
    let reused = SPARE.with(|spare| {
        let mut spare = spare.borrow_mut();
        // The smallest spare buffer that is big enough.
        let fit = spare.iter().enumerate().filter(|(_, b)| b.capacity() >= len).min_by_key(|(_, b)| b.capacity()).map(|(i, _)| i);
        fit.map(|i| spare.swap_remove(i))
    });
    let mut buffer = reused.unwrap_or_else(|| Vec::with_capacity(len));
    // SAFETY: the capacity is at least `len` and u8 has no invalid values; callers write every byte before reading.
    unsafe { buffer.set_len(len) };
    buffer
}

/// Gives a buffer back for the next picture on this thread (freed on threads that keep none).
pub fn give(buffer: Vec<u8>) {
    if buffer.capacity() == 0 || buffer.capacity() > KEEP_MAX || !ENABLED.with(Cell::get) {
        return;
    }
    SPARE.with(|spare| {
        let mut spare = spare.borrow_mut();
        if spare.len() < KEEP {
            spare.push(buffer);
            return;
        }
        // Keep the largest ones.
        if let Some((i, smallest)) = spare.iter().enumerate().min_by_key(|(_, b)| b.capacity()).map(|(i, b)| (i, b.capacity()))
            && smallest < buffer.capacity()
        {
            spare[i] = buffer;
        }
    });
}

/// Lends a buffer of at least `len` bytes to C code; [reclaim] gets it back as a Vec.
pub(crate) fn lend(len: usize) -> *mut u8 {
    let mut buffer = take(len.max(1));
    let ptr = buffer.as_mut_ptr();
    let capacity = buffer.capacity();
    std::mem::forget(buffer);
    LENT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(ptr as usize, capacity);
    ptr
}

/// The Vec of a lent buffer, `len` bytes long.
///
/// # Safety
/// `ptr` must come from [lend], not yet reclaimed, and `len` must not exceed what was asked for.
pub(crate) unsafe fn reclaim(ptr: *mut u8, len: usize) -> Option<Vec<u8>> {
    let capacity = LENT.lock().unwrap_or_else(|e| e.into_inner()).as_mut()?.remove(&(ptr as usize))?;
    Some(unsafe { Vec::from_raw_parts(ptr, len.min(capacity), capacity) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffers_are_reused_only_where_kept() {
        std::thread::spawn(|| {
            let a = take(1000);
            let address = a.as_ptr();
            give(a);
            assert_eq!(SPARE.with(|s| s.borrow().len()), 0, "not kept before keep_buffers");
            keep_buffers();
            let a = take(1000);
            let address2 = a.as_ptr();
            give(a);
            let b = take(800);
            assert_eq!(b.as_ptr(), address2, "the spare buffer is reused");
            assert_eq!(b.len(), 800);
            give(b);
            let ptr = lend(500) as usize;
            let back = std::thread::spawn(move || unsafe { reclaim(ptr as *mut u8, 500) }.map(|v| v.len())).join().unwrap();
            assert_eq!(back, Some(500), "reclaimed on another thread");
            let _ = address;
        })
        .join()
        .unwrap();
    }
}
