//! A queue of samples from the microphone thread to one output thread, without locks.
//! One thread pushes, one thread pops.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering};

pub struct Ring {
    data: UnsafeCell<Box<[f32]>>,
    mask: usize,
    head: AtomicUsize,
    tail: AtomicUsize,
    // When the last pushed sample was recorded: how many samples were pushed in all, and the time.
    stamp_lock: AtomicU64,
    stamp_count: AtomicU64,
    stamp_time: AtomicI64,
}

unsafe impl Send for Ring {}
unsafe impl Sync for Ring {}

impl Ring {
    /// `capacity` is rounded up to a power of two.
    pub fn new(capacity: usize) -> Ring {
        let size = capacity.next_power_of_two();
        Ring {
            data: UnsafeCell::new(vec![0.0; size].into_boxed_slice()),
            mask: size - 1,
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
            stamp_lock: AtomicU64::new(0),
            stamp_count: AtomicU64::new(0),
            stamp_time: AtomicI64::new(0),
        }
    }

    /// Adds samples and notes the time the last of them was recorded. Samples that don't fit are
    /// dropped. Only the microphone thread calls this.
    pub fn push(&self, samples: &[f32], end_time: i64) {
        let head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        let free = self.mask + 1 - head.wrapping_sub(tail);
        let count = samples.len().min(free);
        let data = unsafe { &mut *self.data.get() };
        for (i, sample) in samples[..count].iter().enumerate() {
            data[head.wrapping_add(i) & self.mask] = *sample;
        }
        self.head.store(head.wrapping_add(count), Ordering::Release);

        self.stamp_lock.fetch_add(1, Ordering::AcqRel);
        self.stamp_count.fetch_add(count as u64, Ordering::Relaxed);
        self.stamp_time.store(end_time, Ordering::Relaxed);
        self.stamp_lock.fetch_add(1, Ordering::AcqRel);
    }

    /// Takes everything that is waiting, in at most two pieces. Only the output thread calls this.
    pub fn pop_all(&self, mut take: impl FnMut(&[f32])) {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        let count = head.wrapping_sub(tail);
        if count == 0 {
            return;
        }
        let data = unsafe { &*self.data.get() };
        let start = tail & self.mask;
        let first = count.min(self.mask + 1 - start);
        take(&data[start..start + first]);
        if first < count {
            take(&data[..count - first]);
        }
        self.tail.store(head, Ordering::Release);
    }

    /// How many samples were pushed in all, and when the last one was recorded (0 if unknown).
    pub fn stamp(&self) -> (u64, i64) {
        loop {
            let before = self.stamp_lock.load(Ordering::Acquire);
            let count = self.stamp_count.load(Ordering::Relaxed);
            let time = self.stamp_time.load(Ordering::Relaxed);
            if before % 2 == 0 && self.stamp_lock.load(Ordering::Acquire) == before {
                return (count, time);
            }
            std::hint::spin_loop();
        }
    }
}
