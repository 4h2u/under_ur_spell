//! Lock-free single-producer single-consumer (SPSC) ring buffer for real-time audio.

use std::cell::{Cell, UnsafeCell};
use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[repr(align(64))]
struct CachePadded<T>(T);

struct RingInner<T> {
    buf: Box<[UnsafeCell<T>]>,
    mask: usize,
    head: CachePadded<AtomicUsize>,
    tail: CachePadded<AtomicUsize>,
}

// SAFETY: `RingInner` is only accessed through unique `RingProducer` (writes `tail` and
// producer-owned slots) and `RingConsumer` (writes `head` and consumer-owned slots) handles,
// synchronized with Acquire/Release atomic operations.
unsafe impl<T: Send> Send for RingInner<T> {}
// SAFETY: Disjoint slot ownership and Acquire/Release ordering ensure no data races.
unsafe impl<T: Send> Sync for RingInner<T> {}

impl<T: Copy + Default> RingInner<T> {
    fn new(capacity: usize) -> Self {
        let cap = capacity.max(1).next_power_of_two();
        let buf: Box<[UnsafeCell<T>]> = (0..cap).map(|_| UnsafeCell::new(T::default())).collect();
        Self {
            buf,
            mask: cap - 1,
            head: CachePadded(AtomicUsize::new(0)),
            tail: CachePadded(AtomicUsize::new(0)),
        }
    }

    #[inline]
    fn capacity(&self) -> usize {
        self.mask + 1
    }
}

/// Producer endpoint of a lock-free SPSC ring buffer.
pub struct RingProducer<T: Copy + Default> {
    inner: Arc<RingInner<T>>,
    _not_sync: PhantomData<Cell<()>>,
}

/// Consumer endpoint of a lock-free SPSC ring buffer.
pub struct RingConsumer<T: Copy + Default> {
    inner: Arc<RingInner<T>>,
    _not_sync: PhantomData<Cell<()>>,
}

/// Creates a connected lock-free SPSC `(producer, consumer)` pair.
///
/// `capacity` is rounded up to the next power of two (minimum `1`).
pub fn spsc_channel<T: Copy + Default>(capacity: usize) -> (RingProducer<T>, RingConsumer<T>) {
    let inner = Arc::new(RingInner::new(capacity));
    let producer = RingProducer {
        inner: Arc::clone(&inner),
        _not_sync: PhantomData,
    };
    let consumer = RingConsumer {
        inner,
        _not_sync: PhantomData,
    };
    (producer, consumer)
}

impl<T: Copy + Default> RingProducer<T> {
    /// Total number of elements the ring buffer can hold.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.inner.capacity()
    }

    /// Approximate number of elements currently queued for reading.
    #[inline]
    pub fn available_read(&self) -> usize {
        let head = self.inner.head.0.load(Ordering::Acquire);
        let tail = self.inner.tail.0.load(Ordering::Relaxed);
        tail.wrapping_sub(head)
    }

    /// Number of free slots available for writing.
    #[inline]
    pub fn available_write(&self) -> usize {
        self.capacity() - self.available_read()
    }

    /// Pushes a single item without allocating, returning `Err(value)` if full.
    #[inline]
    pub fn push(&mut self, value: T) -> Result<(), T> {
        let head = self.inner.head.0.load(Ordering::Acquire);
        let tail = self.inner.tail.0.load(Ordering::Relaxed);
        if tail.wrapping_sub(head) >= self.capacity() {
            return Err(value);
        }
        let slot = tail & self.inner.mask;
        // SAFETY: Exclusive producer access to slots in `[tail, head + capacity)`.
        unsafe {
            *self.inner.buf[slot].get() = value;
        }
        self.inner
            .tail
            .0
            .store(tail.wrapping_add(1), Ordering::Release);
        Ok(())
    }

    /// Pushes as many items from `items` as fit, returning the count written.
    pub fn push_slice(&mut self, items: &[T]) -> usize {
        if items.is_empty() {
            return 0;
        }
        let head = self.inner.head.0.load(Ordering::Acquire);
        let tail = self.inner.tail.0.load(Ordering::Relaxed);
        let free = self.capacity() - tail.wrapping_sub(head);
        let to_write = items.len().min(free);
        if to_write == 0 {
            return 0;
        }
        let mask = self.inner.mask;
        for (i, &item) in items[..to_write].iter().enumerate() {
            let slot = tail.wrapping_add(i) & mask;
            // SAFETY: Exclusive producer access to slots in `[tail, head + capacity)`.
            unsafe {
                *self.inner.buf[slot].get() = item;
            }
        }
        self.inner
            .tail
            .0
            .store(tail.wrapping_add(to_write), Ordering::Release);
        to_write
    }
}

impl<T: Copy + Default> RingConsumer<T> {
    /// Total number of elements the ring buffer can hold.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.inner.capacity()
    }

    /// Number of elements currently ready to read.
    #[inline]
    pub fn available_read(&self) -> usize {
        let tail = self.inner.tail.0.load(Ordering::Acquire);
        let head = self.inner.head.0.load(Ordering::Relaxed);
        tail.wrapping_sub(head)
    }

    /// Approximate number of free slots available for writing.
    #[inline]
    pub fn available_write(&self) -> usize {
        self.capacity() - self.available_read()
    }

    /// Pops a single item without allocating, returning `None` if empty.
    #[inline]
    pub fn pop(&mut self) -> Option<T> {
        let tail = self.inner.tail.0.load(Ordering::Acquire);
        let head = self.inner.head.0.load(Ordering::Relaxed);
        if tail == head {
            return None;
        }
        let slot = head & self.inner.mask;
        // SAFETY: Exclusive consumer access to slots in `[head, tail)`.
        let value = unsafe { *self.inner.buf[slot].get() };
        self.inner
            .head
            .0
            .store(head.wrapping_add(1), Ordering::Release);
        Some(value)
    }

    /// Pops as many items as available into `out`, returning the count read.
    pub fn pop_slice(&mut self, out: &mut [T]) -> usize {
        if out.is_empty() {
            return 0;
        }
        let tail = self.inner.tail.0.load(Ordering::Acquire);
        let head = self.inner.head.0.load(Ordering::Relaxed);
        let avail = tail.wrapping_sub(head);
        let to_read = out.len().min(avail);
        if to_read == 0 {
            return 0;
        }
        let mask = self.inner.mask;
        for (i, dst) in out[..to_read].iter_mut().enumerate() {
            let slot = head.wrapping_add(i) & mask;
            // SAFETY: Exclusive consumer access to slots in `[head, tail)`.
            *dst = unsafe { *self.inner.buf[slot].get() };
        }
        self.inner
            .head
            .0
            .store(head.wrapping_add(to_read), Ordering::Release);
        to_read
    }

    /// Discards all currently queued elements from the consumer side.
    #[inline]
    pub fn clear(&mut self) {
        let tail = self.inner.tail.0.load(Ordering::Acquire);
        self.inner.head.0.store(tail, Ordering::Release);
    }
}

/// Convenience owning wrapper around a lock-free SPSC ring buffer.
pub struct SpscRingBuffer<T: Copy + Default> {
    producer: RingProducer<T>,
    consumer: RingConsumer<T>,
}

impl<T: Copy + Default> SpscRingBuffer<T> {
    /// Creates a new ring buffer with capacity rounded up to a power of two.
    pub fn new(capacity: usize) -> Self {
        let (producer, consumer) = spsc_channel(capacity);
        Self { producer, consumer }
    }

    /// Splits this buffer into thread-transferable `(producer, consumer)` handles.
    pub fn split(self) -> (RingProducer<T>, RingConsumer<T>) {
        (self.producer, self.consumer)
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        self.producer.capacity()
    }

    #[inline]
    pub fn available_read(&self) -> usize {
        self.consumer.available_read()
    }

    #[inline]
    pub fn available_write(&self) -> usize {
        self.producer.available_write()
    }

    #[inline]
    pub fn push(&mut self, value: T) -> Result<(), T> {
        self.producer.push(value)
    }

    #[inline]
    pub fn pop(&mut self) -> Option<T> {
        self.consumer.pop()
    }

    #[inline]
    pub fn push_slice(&mut self, items: &[T]) -> usize {
        self.producer.push_slice(items)
    }

    #[inline]
    pub fn pop_slice(&mut self, out: &mut [T]) -> usize {
        self.consumer.pop_slice(out)
    }

    #[inline]
    pub fn clear(&mut self) {
        self.consumer.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn single_threaded_wraparound_and_slices() {
        let mut ring = SpscRingBuffer::<i32>::new(5);
        assert_eq!(ring.capacity(), 8);
        assert_eq!(ring.available_read(), 0);
        assert_eq!(ring.available_write(), 8);

        let pushed = ring.push_slice(&[1, 2, 3, 4, 5, 6]);
        assert_eq!(pushed, 6);
        assert_eq!(ring.available_read(), 6);
        assert_eq!(ring.available_write(), 2);

        let mut out = [0i32; 4];
        assert_eq!(ring.pop_slice(&mut out), 4);
        assert_eq!(out, [1, 2, 3, 4]);

        // Write wraps around end of underlying array.
        let pushed2 = ring.push_slice(&[7, 8, 9, 10, 11, 12, 13]);
        assert_eq!(pushed2, 6);
        assert_eq!(ring.push(99), Err(99));

        let mut all = [0i32; 8];
        assert_eq!(ring.pop_slice(&mut all), 8);
        assert_eq!(all, [5, 6, 7, 8, 9, 10, 11, 12]);
        assert_eq!(ring.pop(), None);

        assert_eq!(ring.push(42), Ok(()));
        ring.clear();
        assert_eq!(ring.available_read(), 0);
        assert_eq!(ring.pop(), None);
    }

    #[test]
    fn multi_threaded_lossless_transfer() {
        const TOTAL: usize = 50_000;
        let (mut tx, mut rx) = spsc_channel::<u32>(256);

        let producer = thread::spawn(move || {
            let mut next = 0u32;
            let mut batch = [0u32; 37];
            while (next as usize) < TOTAL {
                let remaining = TOTAL - next as usize;
                let count = batch.len().min(remaining);
                for (i, slot) in batch[..count].iter_mut().enumerate() {
                    *slot = next + i as u32;
                }
                let wrote = tx.push_slice(&batch[..count]);
                if wrote == 0 {
                    thread::yield_now();
                } else {
                    next += wrote as u32;
                }
            }
        });

        let consumer = thread::spawn(move || {
            let mut expected = 0u32;
            let mut buf = [0u32; 29];
            while (expected as usize) < TOTAL {
                let read = rx.pop_slice(&mut buf);
                if read == 0 {
                    thread::yield_now();
                } else {
                    for &v in &buf[..read] {
                        assert_eq!(v, expected);
                        expected += 1;
                    }
                }
            }
        });

        producer.join().expect("producer");
        consumer.join().expect("consumer");
    }
}
