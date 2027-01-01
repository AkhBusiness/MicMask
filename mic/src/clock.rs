//! The Windows performance counter, in the same 100 ns units that WASAPI stamps its packets with,
//! and the "Pro Audio" thread priority.

use std::ffi::c_void;
use std::sync::OnceLock;

#[link(name = "kernel32")]
extern "system" {
    fn QueryPerformanceCounter(value: *mut i64) -> i32;
    fn QueryPerformanceFrequency(value: *mut i64) -> i32;
}

#[link(name = "avrt")]
extern "system" {
    fn AvSetMmThreadCharacteristicsW(task: *const u16, index: *mut u32) -> *mut c_void;
    fn AvRevertMmThreadCharacteristics(handle: *mut c_void) -> i32;
}

/// Now, in 100 ns units of the performance counter.
pub fn now_100ns() -> i64 {
    static FREQUENCY: OnceLock<i64> = OnceLock::new();
    let frequency = *FREQUENCY.get_or_init(|| {
        let mut f = 0;
        unsafe { QueryPerformanceFrequency(&mut f) };
        f.max(1)
    });
    let mut counter = 0;
    unsafe { QueryPerformanceCounter(&mut counter) };
    (counter as i128 * 10_000_000 / frequency as i128) as i64
}

/// Asks Windows to schedule this thread as audio work, until dropped.
pub struct AudioPriority(*mut c_void);

impl AudioPriority {
    pub fn enter() -> AudioPriority {
        let task: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
        let mut index = 0;
        AudioPriority(unsafe { AvSetMmThreadCharacteristicsW(task.as_ptr(), &mut index) })
    }
}

impl Drop for AudioPriority {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { AvRevertMmThreadCharacteristics(self.0) };
        }
    }
}
