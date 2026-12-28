//! Reusable multi-slot GPU staging buffer ring and row-alignment helpers.

/// WebGPU / Vulkan row pitch alignment requirement in bytes for buffer-texture copies.
pub const COPY_BYTES_PER_ROW_ALIGNMENT: u32 = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;

/// Rounds `width * bytes_per_pixel` up to a multiple of [`COPY_BYTES_PER_ROW_ALIGNMENT`] (256 bytes).
#[must_use]
pub const fn padded_bytes_per_row(width: u32, bytes_per_pixel: u32) -> u32 {
    let unpadded = width.saturating_mul(bytes_per_pixel);
    if unpadded == 0 {
        return 0;
    }
    let align = COPY_BYTES_PER_ROW_ALIGNMENT;
    let rem = unpadded % align;
    if rem == 0 {
        unpadded
    } else {
        unpadded.saturating_add(align - rem)
    }
}

/// Rounds a buffer byte size up to the next power of two, enforcing a minimum 256-byte alignment.
#[must_use]
pub const fn aligned_staging_capacity(required_size: u64) -> u64 {
    let min_size = COPY_BYTES_PER_ROW_ALIGNMENT as u64;
    let clamped = if required_size < min_size {
        min_size
    } else {
        required_size
    };
    clamped.next_power_of_two()
}

#[derive(Debug)]
struct StagingSlot {
    buffer: Option<wgpu::Buffer>,
    capacity: u64,
}

/// Multi-slot ring of reusable [`wgpu::Buffer`] staging buffers for frame upload/readback.
#[derive(Debug)]
pub struct StagingRing {
    slots: Vec<StagingSlot>,
    current: usize,
    usage: wgpu::BufferUsages,
    alloc_count: u64,
    reuse_count: u64,
}

impl StagingRing {
    /// Creates a staging ring with `slot_count` slots (clamped to at least 1)
    /// configured for `COPY_SRC | COPY_DST`.
    #[must_use]
    pub fn new(slot_count: usize) -> Self {
        Self::with_usage(
            slot_count,
            wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        )
    }

    /// Creates a staging ring with explicit buffer usage flags.
    #[must_use]
    pub fn with_usage(slot_count: usize, usage: wgpu::BufferUsages) -> Self {
        let count = slot_count.max(1);
        let slots = (0..count)
            .map(|_| StagingSlot {
                buffer: None,
                capacity: 0,
            })
            .collect();
        Self {
            slots,
            current: 0,
            usage,
            alloc_count: 0,
            reuse_count: 0,
        }
    }

    /// Acquires the current slot's staging buffer, growing it to a power-of-two capacity
    /// if it is smaller than `required_size`.
    pub fn acquire(&mut self, device: &wgpu::Device, required_size: u64) -> &wgpu::Buffer {
        let slot = &mut self.slots[self.current];
        let needs_alloc = slot.capacity < required_size || slot.buffer.is_none();
        if needs_alloc {
            slot.buffer = None;
            slot.capacity = aligned_staging_capacity(required_size);
            self.alloc_count += 1;
        } else {
            self.reuse_count += 1;
        }
        let capacity = slot.capacity;
        let usage = self.usage;
        slot.buffer.get_or_insert_with(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vpaint-video staging slot"),
                size: capacity,
                usage,
                mapped_at_creation: false,
            })
        })
    }

    /// Advances the active ring index to the next slot modulo [`Self::slot_count`].
    pub fn advance_slot(&mut self) {
        self.current = (self.current + 1) % self.slots.len();
    }

    /// Total number of slots in the ring.
    #[must_use]
    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    /// Index of the currently active slot.
    #[must_use]
    pub fn current_slot_index(&self) -> usize {
        self.current
    }

    /// Allocated capacity in bytes of the currently active slot (`0` if unallocated).
    #[must_use]
    pub fn current_capacity(&self) -> u64 {
        self.slots[self.current].capacity
    }

    /// Total buffer allocations performed by this ring.
    #[must_use]
    pub fn alloc_count(&self) -> u64 {
        self.alloc_count
    }

    /// Total buffer reuses performed by this ring.
    #[must_use]
    pub fn reuse_count(&self) -> u64 {
        self.reuse_count
    }

    /// Releases all allocated staging buffers.
    pub fn clear(&mut self) {
        for slot in &mut self.slots {
            slot.buffer = None;
            slot.capacity = 0;
        }
    }
}
