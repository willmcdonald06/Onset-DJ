// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reused memory. A segment needs hundreds of buffers of up to 50 MB. Handing them back
//! to the system each time makes it map and clear tens of thousands of pages a second,
//! which on a machine short of memory stalls the whole process, the audio thread too.

use std::ops::{Deref, DerefMut};
use std::sync::{Mutex, PoisonError};

/// Smaller buffers are left to the allocator, which keeps them by itself.
const MIN: usize = 1 << 14;

static FREE: Mutex<Vec<Vec<f32>>> = Mutex::new(Vec::new());

/// A slice of floats whose memory is used again.
pub struct Buffer(Vec<f32>);

impl Buffer {
    pub fn zeros(length: usize) -> Self {
        let mut memory = memory(length);
        memory.resize(length, 0.0);
        Self(memory)
    }

    pub fn copy(x: &[f32]) -> Self {
        Self::padded(x, x.len())
    }

    /// `x`, and zeros up to `length`.
    pub fn padded(x: &[f32], length: usize) -> Self {
        let mut memory = memory(length.max(x.len()));
        memory.extend_from_slice(x);
        memory.resize(length.max(x.len()), 0.0);
        Self(memory)
    }
}

/// Empty, with room for `length`.
fn memory(length: usize) -> Vec<f32> {
    if length < MIN {
        return Vec::with_capacity(length);
    }
    let mut free = FREE.lock().unwrap_or_else(PoisonError::into_inner);
    let fits = free
        .iter()
        .enumerate()
        .filter(|(_, m)| m.capacity() >= length && m.capacity() / 2 <= length)
        .min_by_key(|(_, m)| m.capacity());
    match fits {
        Some((i, _)) => {
            let mut memory = free.swap_remove(i);
            memory.clear();
            memory
        }
        None => {
            drop(free);
            Vec::with_capacity(length)
        }
    }
}

/// Give the memory kept for reuse back to the system.
pub fn release() {
    FREE.lock().unwrap_or_else(PoisonError::into_inner).clear();
}

impl Drop for Buffer {
    fn drop(&mut self) {
        if self.0.capacity() >= MIN {
            FREE.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(std::mem::take(&mut self.0));
        }
    }
}

impl Clone for Buffer {
    fn clone(&self) -> Self {
        Self::copy(self)
    }
}

impl Deref for Buffer {
    type Target = [f32];

    fn deref(&self) -> &[f32] {
        &self.0
    }
}

impl DerefMut for Buffer {
    fn deref_mut(&mut self) -> &mut [f32] {
        &mut self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reused_memory_is_clean() {
        for _ in 0..3 {
            let mut a = Buffer::zeros(MIN);
            assert!(a.iter().all(|v| *v == 0.0));
            a.fill(7.0);
            let b = Buffer::padded(&a[..10], MIN + 5);
            assert_eq!(b.len(), MIN + 5);
            assert_eq!(b.iter().sum::<f32>(), 70.0);
            assert_eq!(a.clone().iter().sum::<f32>(), a.iter().sum::<f32>());
        }
    }
}
