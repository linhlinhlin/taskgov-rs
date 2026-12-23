//! Fixed-capacity O(1) ring buffer for bounded-memory 24/7 telemetry history.

/// Bounded circular buffer with constant memory footprint after initialization.
///
/// Guarantees zero heap reallocations during steady-state 24/7 service execution,
/// directly supporting the `< 35 MiB Peak RSS` KPI.
#[derive(Debug, Clone)]
pub struct RingBuffer<T> {
    buf: Vec<T>,
    capacity: usize,
    head: usize,
}

impl<T> RingBuffer<T> {
    /// Creates a new ring buffer with the given positive `capacity`.
    ///
    /// # Panics
    /// Panics if `capacity == 0`.
    pub fn with_capacity(capacity: usize) -> Self {
        assert!(
            capacity > 0,
            "RingBuffer capacity must be greater than zero"
        );
        Self {
            buf: Vec::with_capacity(capacity),
            capacity,
            head: 0,
        }
    }

    /// Pushes a new item in O(1), overwriting the oldest entry when full.
    pub fn push(&mut self, value: T) {
        if self.buf.len() < self.capacity {
            self.buf.push(value);
            self.head = self.buf.len() % self.capacity;
        } else {
            self.buf[self.head] = value;
            self.head = (self.head + 1) % self.capacity;
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    #[inline]
    pub fn is_full(&self) -> bool {
        self.buf.len() == self.capacity
    }

    /// Returns the most recently pushed element, if any.
    pub fn latest(&self) -> Option<&T> {
        if self.buf.is_empty() {
            return None;
        }
        if self.buf.len() < self.capacity {
            self.buf.last()
        } else {
            let idx = if self.head == 0 {
                self.capacity - 1
            } else {
                self.head - 1
            };
            self.buf.get(idx)
        }
    }

    /// Returns the oldest element currently retained, if any.
    pub fn oldest(&self) -> Option<&T> {
        if self.buf.is_empty() {
            return None;
        }
        if self.buf.len() < self.capacity {
            self.buf.first()
        } else {
            self.buf.get(self.head)
        }
    }

    /// Iterates elements in chronological order from oldest to newest.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        let (first, second) = if self.buf.len() < self.capacity {
            (&self.buf[..], &self.buf[0..0])
        } else {
            (&self.buf[self.head..], &self.buf[..self.head])
        };
        first.iter().chain(second.iter())
    }

    /// Clears stored elements without freeing pre-allocated capacity.
    pub fn clear(&mut self) {
        self.buf.clear();
        self.head = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::RingBuffer;

    #[test]
    fn maintains_chronological_order_and_bounded_memory() {
        let mut rb = RingBuffer::with_capacity(4);
        assert!(rb.is_empty());
        assert_eq!(rb.latest(), None);

        rb.push(10);
        rb.push(20);
        assert_eq!(rb.len(), 2);
        assert_eq!(rb.oldest(), Some(&10));
        assert_eq!(rb.latest(), Some(&20));
        assert_eq!(rb.iter().copied().collect::<Vec<_>>(), vec![10, 20]);

        rb.push(30);
        rb.push(40);
        assert!(rb.is_full());
        assert_eq!(rb.iter().copied().collect::<Vec<_>>(), vec![10, 20, 30, 40]);

        // Overwrite oldest entries without growing capacity.
        let cap_before = rb.capacity();
        rb.push(50);
        rb.push(60);
        assert_eq!(rb.capacity(), cap_before);
        assert_eq!(rb.len(), 4);
        assert_eq!(rb.oldest(), Some(&30));
        assert_eq!(rb.latest(), Some(&60));
        assert_eq!(rb.iter().copied().collect::<Vec<_>>(), vec![30, 40, 50, 60]);
    }

    #[test]
    fn high_churn_push_never_exceeds_capacity() {
        let mut rb = RingBuffer::with_capacity(300);
        for i in 0..10_000u32 {
            rb.push(i);
        }
        assert_eq!(rb.len(), 300);
        assert_eq!(rb.oldest(), Some(&9_700));
        assert_eq!(rb.latest(), Some(&9_999));
    }
}
