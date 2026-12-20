//! Overlap-safe cloning without an intermediate payload array.
use std::ops::Range;

/// Like slice::copy_within, but clones each source value at most once.
pub(super) fn clone_within<T: Clone>(values: &mut [T], source: Range<usize>, dst: usize) {
    let len = values[source.clone()].len();
    let _ = &values[dst..dst + len];
    if dst < source.start {
        for offset in 0..len {
            values[dst + offset] = values[source.start + offset].clone();
        }
    } else if dst > source.start {
        for offset in (0..len).rev() {
            values[dst + offset] = values[source.start + offset].clone();
        }
    }
}

#[cfg(test)]
mod tests;
