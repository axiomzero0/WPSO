//! Bounded typed arena.
//!
//! # How It Works
//!
//! [`BoundedArena`] owns one `Vec<T>` reserved to its full capacity at
//! construction and filled with a caller-supplied placeholder. A
//! separate length field tracks the pushed boundary.
//! [`push`](BoundedArena::push) writes into the reserved storage and
//! returns an explicit [`CapacityError`] when the capacity is
//! exhausted; the arena never grows. Accessors read and write slots
//! below the boundary.
//!
//! # Why It Works
//!
//! The repository's allocation policy forbids allocation on hot paths.
//! The e-graph's saturation loop and the extraction engine run on
//! arenas reserved up front from the input's instruction counts, so
//! their per-operation cost is a bounded index write with no allocator
//! interaction. Capacity exhaustion is an ordinary, reported budget
//! outcome (WPSO design section 13.9), not a failure to conceal.
//!
//! # Memory Management
//!
//! The one `Vec` allocation and the placeholder fills happen at
//! construction, outside the hot path. Drop frees the backing storage
//! (including unused placeholder slots) when the owner drops; nothing
//! in this type requires unsafe code.

/// Error reported when a bounded arena's capacity is exhausted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CapacityError {
    /// The capacity that was exhausted.
    pub capacity: usize,
}

impl std::fmt::Display for CapacityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "bounded arena capacity {} exhausted", self.capacity)
    }
}

impl std::error::Error for CapacityError {}

/// A typed slab arena with a fixed capacity and no growth.
///
/// The arena is deliberately single-purpose: hot-path storage with
/// precomputed capacity. Cold paths that need to grow use `Vec`
/// directly.
///
/// # Invariants
///
/// 1. `boundary <= capacity == slots.len()`.
/// 2. Slots at indices below `boundary` hold pushed values; slots at
///    or above it hold the construction placeholder until overwritten.
/// 3. Push never allocates.
pub struct BoundedArena<T> {
    slots: Vec<T>,
    boundary: usize,
}

impl<T> BoundedArena<T> {
    /// Creates an arena with the given capacity, filled with the
    /// placeholder. The constructor reserves all storage immediately;
    /// a failing global allocation aborts the process under the
    /// standard library's default allocation error handler, which is
    /// the documented behavior for the cold setup phase.
    #[must_use]
    pub fn new(capacity: usize, placeholder: T) -> Self
    where
        T: Clone,
    {
        Self {
            slots: vec![placeholder; capacity],
            boundary: 0,
        }
    }

    /// The arena's fixed capacity.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// The number of pushed slots.
    #[must_use]
    pub fn len(&self) -> usize {
        self.boundary
    }

    /// Whether no slot has been pushed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.boundary == 0
    }

    /// The number of free slots.
    #[must_use]
    pub fn free(&self) -> usize {
        self.capacity() - self.boundary
    }

    /// Appends a value, or reports exhaustion.
    ///
    /// # Errors
    ///
    /// Returns [`CapacityError`] when the arena is full; the value is
    /// dropped and nothing is written.
    pub fn push(&mut self, value: T) -> Result<(), CapacityError> {
        if self.boundary == self.slots.len() {
            return Err(CapacityError {
                capacity: self.slots.len(),
            });
        }
        self.slots[self.boundary] = value;
        self.boundary += 1;
        Ok(())
    }

    /// Reads the slot at `index`.
    ///
    /// # Panics
    ///
    /// Panics when `index` is at or beyond the pushed boundary; slot
    /// indices come from the arena's own push sequence, so an
    /// out-of-range index is a programming defect.
    #[must_use]
    pub fn get(&self, index: usize) -> &T {
        assert!(
            index < self.boundary,
            "arena slot {index} is beyond the pushed boundary {}",
            self.boundary
        );
        &self.slots[index]
    }

    /// Writes the slot at `index`.
    ///
    /// # Panics
    ///
    /// Panics when `index` is at or beyond the pushed boundary; see
    /// [`get`](Self::get).
    pub fn set(&mut self, index: usize, value: T) {
        assert!(
            index < self.boundary,
            "arena slot {index} is beyond the pushed boundary {}",
            self.boundary
        );
        self.slots[index] = value;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pushes_within_capacity() {
        let mut arena = BoundedArena::new(3, 0u32);
        assert!(arena.is_empty());
        assert_eq!(arena.free(), 3);
        arena.push(1).expect("first push");
        arena.push(2).expect("second push");
        assert_eq!(arena.len(), 2);
        assert_eq!(*arena.get(0), 1);
        assert_eq!(*arena.get(1), 2);
    }

    #[test]
    fn reports_exhaustion() {
        let mut arena = BoundedArena::new(1, 0u32);
        arena.push(7).expect("fits");
        let error = arena.push(8).expect_err("capacity is 1");
        assert_eq!(error.capacity, 1);
    }

    #[test]
    fn set_overwrites_in_place() {
        let mut arena = BoundedArena::new(2, 0u32);
        arena.push(5).expect("push");
        arena.set(0, 9);
        assert_eq!(*arena.get(0), 9);
    }

    #[test]
    #[should_panic(expected = "beyond the pushed boundary")]
    fn get_beyond_boundary_panics() {
        let arena = BoundedArena::<u32>::new(4, 0);
        let _ = arena.get(0);
    }
}
