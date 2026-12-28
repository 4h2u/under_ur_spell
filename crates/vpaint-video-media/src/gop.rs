//! GOP packet cache and decoded-frame ring buffer for smooth forward scrubbing.

use std::collections::VecDeque;

use crate::format::DecodedFrame;

/// A compressed media packet with presentation and decode timestamps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodedPacket {
    pub pts_ticks: i64,
    pub dts_ticks: i64,
    pub duration_ticks: i64,
    pub keyframe: bool,
    pub data: Vec<u8>,
}

/// Bounded byte-budget ring buffer of encoded packets with keyframe lookup.
#[derive(Clone, Debug)]
pub struct PacketCache {
    byte_budget: usize,
    current_bytes: usize,
    packets: VecDeque<EncodedPacket>,
}

impl PacketCache {
    /// Creates a new packet cache retaining up to `byte_budget` bytes of packet data.
    #[must_use]
    pub fn new(byte_budget: usize) -> Self {
        Self {
            byte_budget,
            current_bytes: 0,
            packets: VecDeque::new(),
        }
    }

    /// Configured maximum packet payload byte budget.
    #[must_use]
    pub fn byte_budget(&self) -> usize {
        self.byte_budget
    }

    /// Total payload bytes currently retained.
    #[must_use]
    pub fn current_bytes(&self) -> usize {
        self.current_bytes
    }

    /// Number of packets currently cached.
    #[must_use]
    pub fn len(&self) -> usize {
        self.packets.len()
    }

    /// Returns `true` if no packets are cached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.packets.is_empty()
    }

    /// Removes all cached packets.
    pub fn clear(&mut self) {
        self.packets.clear();
        self.current_bytes = 0;
    }

    /// Inserts a packet into the ring buffer, evicting oldest packets to stay within budget.
    ///
    /// If a single packet exceeds `byte_budget`, it is ignored so the budget invariant holds.
    pub fn push(&mut self, packet: EncodedPacket) {
        let size = packet.data.len();
        if size > self.byte_budget {
            return;
        }
        while self.current_bytes + size > self.byte_budget {
            if let Some(evicted) = self.packets.pop_front() {
                self.current_bytes = self.current_bytes.saturating_sub(evicted.data.len());
            } else {
                break;
            }
        }
        self.current_bytes += size;
        self.packets.push_back(packet);
    }

    /// Returns the nearest keyframe packet with `pts_ticks <= target_pts_ticks`.
    #[must_use]
    pub fn nearest_keyframe_before(&self, pts_ticks: i64) -> Option<&EncodedPacket> {
        self.packets
            .iter()
            .filter(|pkt| pkt.keyframe && pkt.pts_ticks <= pts_ticks)
            .max_by_key(|pkt| pkt.pts_ticks)
    }

    /// Returns an exact packet match by presentation timestamp.
    #[must_use]
    pub fn get_by_pts(&self, pts_ticks: i64) -> Option<&EncodedPacket> {
        self.packets.iter().find(|pkt| pkt.pts_ticks == pts_ticks)
    }

    /// Iterates over cached packets with `pts_ticks >= start_pts_ticks`.
    pub fn packets_from(&self, start_pts_ticks: i64) -> impl Iterator<Item = &EncodedPacket> {
        self.packets
            .iter()
            .filter(move |pkt| pkt.pts_ticks >= start_pts_ticks)
    }
}

/// Fixed-capacity ring buffer of decoded frames supporting sequential forward playback
/// and scrubbing without repeated keyframe seeks.
#[derive(Clone, Debug)]
pub struct GopRingBuffer {
    capacity: usize,
    frames: VecDeque<DecodedFrame>,
    hits: u64,
    misses: u64,
}

impl GopRingBuffer {
    /// Creates a new ring buffer holding at most `capacity` decoded frames.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            frames: VecDeque::with_capacity(capacity),
            hits: 0,
            misses: 0,
        }
    }

    /// Pushes a decoded frame into the ring buffer, maintaining PTS order and capacity.
    ///
    /// If a frame with the same `pts_ticks` already exists, it is replaced. When full,
    /// the oldest frame (lowest PTS) is evicted.
    pub fn push(&mut self, frame: DecodedFrame) {
        if self.capacity == 0 {
            return;
        }
        let pts = frame.meta.pts_ticks;
        if let Some(existing) = self.frames.iter_mut().find(|f| f.meta.pts_ticks == pts) {
            *existing = frame;
            return;
        }
        if self.frames.len() == self.capacity {
            self.frames.pop_front();
        }
        if self
            .frames
            .back()
            .is_none_or(|back| back.meta.pts_ticks <= pts)
        {
            self.frames.push_back(frame);
        } else {
            let insert_idx = self
                .frames
                .iter()
                .position(|f| f.meta.pts_ticks > pts)
                .unwrap_or(self.frames.len());
            self.frames.insert(insert_idx, frame);
        }
    }

    /// Looks up a frame with the exact `pts_ticks` and records hit/miss statistics.
    pub fn get_by_pts(&mut self, pts_ticks: i64) -> Option<&DecodedFrame> {
        let idx = self
            .frames
            .iter()
            .position(|frame| frame.meta.pts_ticks == pts_ticks);
        match idx {
            Some(i) => {
                self.hits += 1;
                self.frames.get(i)
            }
            None => {
                self.misses += 1;
                None
            }
        }
    }

    /// Looks up the latest frame with `frame.meta.pts_ticks <= pts_ticks` and records stats.
    pub fn nearest_at_or_before(&mut self, pts_ticks: i64) -> Option<&DecodedFrame> {
        let idx = self
            .frames
            .iter()
            .enumerate()
            .rev()
            .find(|(_, frame)| frame.meta.pts_ticks <= pts_ticks)
            .map(|(i, _)| i);
        match idx {
            Some(i) => {
                self.hits += 1;
                self.frames.get(i)
            }
            None => {
                self.misses += 1;
                None
            }
        }
    }

    /// Evicts all frames with `pts_ticks < cutoff_pts_ticks`, returning the count removed.
    pub fn evict_before(&mut self, pts_ticks: i64) -> usize {
        let mut removed = 0;
        while self
            .frames
            .front()
            .is_some_and(|frame| frame.meta.pts_ticks < pts_ticks)
        {
            self.frames.pop_front();
            removed += 1;
        }
        removed
    }

    /// Number of decoded frames currently buffered.
    #[must_use]
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// Returns `true` when the ring buffer holds no frames.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Maximum number of frames this buffer retains.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Cache hit ratio in `[0.0, 1.0]`, returning `0.0` before any lookup.
    #[must_use]
    pub fn hit_rate(&self) -> f64 {
        let total = self.hits + self.misses;
        if total == 0 {
            0.0
        } else {
            self.hits as f64 / total as f64
        }
    }

    /// Raw `(hits, misses)` counters.
    #[must_use]
    pub fn stats(&self) -> (u64, u64) {
        (self.hits, self.misses)
    }

    /// Approximate CPU-resident bytes held by all buffered frames.
    #[must_use]
    pub fn total_bytes(&self) -> usize {
        self.frames.iter().map(DecodedFrame::approx_bytes).sum()
    }

    /// Clears all buffered frames while keeping historical hit/miss counters intact.
    pub fn clear(&mut self) {
        self.frames.clear();
    }
}
