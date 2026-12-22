//! Dual-path outbound MIDI queue with unthrottled channel FIFO and paced,
//! coalescing SysEx transmission.

use std::collections::VecDeque;

use crate::OutboundPacket;

/// Default cooldown between consecutive SysEx transmissions (30 ms).
pub const DEFAULT_SYSEX_COOLDOWN_MS: u32 = 30;

/// Outbound MIDI queue supporting:
/// - An unthrottled FIFO fast path for channel MIDI (`is_sysex == false`).
/// - A paced SysEx queue with configurable cooldown (`cooldown_ms`).
///   - Packets with `coalesce_key == Some(key)` overwrite any already-queued
///     SysEx entry with the same key in place.
///   - Packets with `coalesce_key == None` are appended FIFO without collapsing.
#[derive(Clone, Debug)]
pub struct OutboundQueue {
    channel_fifo: VecDeque<OutboundPacket>,
    sysex_queue: VecDeque<OutboundPacket>,
    cooldown_ms: u32,
    cooldown_remaining_us: u64,
}

impl Default for OutboundQueue {
    fn default() -> Self {
        Self::new(DEFAULT_SYSEX_COOLDOWN_MS)
    }
}

impl OutboundQueue {
    /// Creates an empty queue with the given SysEx pacing cooldown in milliseconds.
    pub fn new(cooldown_ms: u32) -> Self {
        Self {
            channel_fifo: VecDeque::new(),
            sysex_queue: VecDeque::new(),
            cooldown_ms,
            cooldown_remaining_us: 0,
        }
    }

    /// Creates an empty queue with pre-allocated ring capacities so real-time
    /// audio callbacks (`process()`) can enqueue and drain without heap growth.
    pub fn with_capacity(cooldown_ms: u32, channel_cap: usize, sysex_cap: usize) -> Self {
        Self {
            channel_fifo: VecDeque::with_capacity(channel_cap),
            sysex_queue: VecDeque::with_capacity(sysex_cap),
            cooldown_ms,
            cooldown_remaining_us: 0,
        }
    }

    /// Returns the configured SysEx pacing cooldown in milliseconds.
    #[inline]
    pub fn cooldown_ms(&self) -> u32 {
        self.cooldown_ms
    }

    /// Updates the SysEx pacing cooldown in milliseconds.
    ///
    /// Clamps any currently remaining cooldown to the new value.
    pub fn set_cooldown_ms(&mut self, cooldown_ms: u32) {
        self.cooldown_ms = cooldown_ms;
        let max_us = u64::from(cooldown_ms) * 1_000;
        if self.cooldown_remaining_us > max_us {
            self.cooldown_remaining_us = max_us;
        }
    }

    /// Enqueues an outbound packet onto either the unthrottled channel FIFO or
    /// the paced SysEx queue.
    pub fn push(&mut self, packet: OutboundPacket) {
        if !packet.is_sysex {
            self.channel_fifo.push_back(packet);
            return;
        }

        if let Some(key) = packet.coalesce_key {
            if let Some(existing) = self
                .sysex_queue
                .iter_mut()
                .find(|queued| queued.coalesce_key == Some(key))
            {
                *existing = packet;
                return;
            }
        }
        self.sysex_queue.push_back(packet);
    }

    /// Advances internal pacing time by `elapsed_us` microseconds.
    #[inline]
    pub fn advance_us(&mut self, elapsed_us: u64) {
        self.cooldown_remaining_us = self.cooldown_remaining_us.saturating_sub(elapsed_us);
    }

    /// Advances internal pacing time by `elapsed_ms` milliseconds.
    #[inline]
    pub fn advance_ms(&mut self, elapsed_ms: u32) {
        self.advance_us(u64::from(elapsed_ms) * 1_000);
    }

    /// Advances internal pacing time by `num_samples` at `sample_rate_hz`.
    #[inline]
    pub fn advance_samples(&mut self, num_samples: u32, sample_rate_hz: f64) {
        if num_samples == 0 || sample_rate_hz <= 0.0 {
            return;
        }
        let elapsed_us = ((f64::from(num_samples) * 1_000_000.0) / sample_rate_hz).round() as u64;
        self.advance_us(elapsed_us);
    }

    /// Pops the next packet that is immediately ready for transmission.
    ///
    /// Channel MIDI packets are always drained first with zero throttling.
    /// Once channel FIFO is empty, a SysEx packet is popped only when the
    /// cooldown timer has reached zero, re-arming the cooldown afterward.
    pub fn pop_ready(&mut self) -> Option<OutboundPacket> {
        if let Some(pkt) = self.channel_fifo.pop_front() {
            return Some(pkt);
        }
        if self.cooldown_remaining_us == 0 {
            if let Some(pkt) = self.sysex_queue.pop_front() {
                self.cooldown_remaining_us = u64::from(self.cooldown_ms) * 1_000;
                return Some(pkt);
            }
        }
        None
    }

    /// Drains all packets currently ready to send (all channel MIDI packets
    /// plus any SysEx packet(s) permitted by the current cooldown state).
    pub fn drain_ready<F: FnMut(OutboundPacket)>(&mut self, mut emit: F) {
        while let Some(pkt) = self.pop_ready() {
            emit(pkt);
        }
    }

    /// Wall-clock step helper: advances pacing by `elapsed_ms` and drains all
    /// ready packets.
    ///
    /// If `elapsed_ms` spans multiple cooldown periods and `cooldown_ms > 0`,
    /// emits at most one SysEx packet per cooldown window.
    pub fn step_ms<F: FnMut(OutboundPacket)>(&mut self, elapsed_ms: u32, mut emit: F) {
        // Channel MIDI is always unthrottled.
        while let Some(pkt) = self.channel_fifo.pop_front() {
            emit(pkt);
        }

        if self.sysex_queue.is_empty() {
            self.advance_ms(elapsed_ms);
            return;
        }

        if self.cooldown_ms == 0 {
            self.cooldown_remaining_us = 0;
            while let Some(pkt) = self.sysex_queue.pop_front() {
                emit(pkt);
            }
            return;
        }

        let mut remaining_us = u64::from(elapsed_ms) * 1_000;
        let cooldown_us = u64::from(self.cooldown_ms) * 1_000;

        loop {
            if self.cooldown_remaining_us > remaining_us {
                self.cooldown_remaining_us -= remaining_us;
                break;
            }
            remaining_us -= self.cooldown_remaining_us;
            self.cooldown_remaining_us = 0;

            if let Some(pkt) = self.sysex_queue.pop_front() {
                emit(pkt);
                self.cooldown_remaining_us = cooldown_us;
            } else {
                break;
            }
        }
    }

    /// Audio-buffer step helper for CLAP `process()` callbacks.
    ///
    /// Emits all channel MIDI packets at sample offset `0`, then steps through
    /// `[0, num_samples)` emitting paced SysEx packets at the exact sample
    /// offset where their cooldown expires.
    pub fn step_audio_block<F: FnMut(u32, OutboundPacket)>(
        &mut self,
        num_samples: u32,
        sample_rate_hz: f64,
        mut emit: F,
    ) {
        while let Some(pkt) = self.channel_fifo.pop_front() {
            emit(0, pkt);
        }

        if num_samples == 0 || sample_rate_hz <= 0.0 {
            return;
        }

        let block_us = ((f64::from(num_samples) * 1_000_000.0) / sample_rate_hz).round() as u64;
        if self.sysex_queue.is_empty() {
            self.advance_us(block_us);
            return;
        }

        if self.cooldown_ms == 0 {
            self.cooldown_remaining_us = 0;
            while let Some(pkt) = self.sysex_queue.pop_front() {
                emit(0, pkt);
            }
            return;
        }

        let cooldown_us = u64::from(self.cooldown_ms) * 1_000;
        let mut cursor_us: u64 = 0;

        while cursor_us <= block_us {
            let remaining_in_block = block_us - cursor_us;
            if self.cooldown_remaining_us > remaining_in_block {
                self.cooldown_remaining_us -= remaining_in_block;
                break;
            }
            cursor_us += self.cooldown_remaining_us;
            self.cooldown_remaining_us = 0;

            if let Some(pkt) = self.sysex_queue.pop_front() {
                let sample_offset = (((cursor_us as f64) * sample_rate_hz) / 1_000_000.0).floor()
                    as u32;
                let clamped_offset = sample_offset.min(num_samples.saturating_sub(1));
                emit(clamped_offset, pkt);
                self.cooldown_remaining_us = cooldown_us;
            } else {
                break;
            }
        }
    }

    /// Returns milliseconds remaining until the next queued packet is ready,
    /// or `None` if the queue is completely empty.
    pub fn next_ready_in_ms(&self) -> Option<u32> {
        if !self.channel_fifo.is_empty() {
            return Some(0);
        }
        if self.sysex_queue.is_empty() {
            return None;
        }
        Some(self.cooldown_remaining_us.div_ceil(1_000) as u32)
    }

    /// Drains all queued SysEx packets unconditionally (ignoring cooldown),
    /// leaving channel MIDI untouched. Used by `.syx` export helpers.
    pub fn drain_all_sysex(&mut self) -> impl Iterator<Item = OutboundPacket> + '_ {
        self.sysex_queue.drain(..)
    }

    /// Number of queued channel MIDI packets.
    #[inline]
    pub fn channel_len(&self) -> usize {
        self.channel_fifo.len()
    }

    /// Number of queued SysEx packets.
    #[inline]
    pub fn sysex_len(&self) -> usize {
        self.sysex_queue.len()
    }

    /// Returns `true` if both channel and SysEx queues are empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.channel_fifo.is_empty() && self.sysex_queue.is_empty()
    }

    /// Clears all queued packets and resets cooldown state.
    pub fn clear(&mut self) {
        self.channel_fifo.clear();
        self.sysex_queue.clear();
        self.cooldown_remaining_us = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sysex(val: u8, key: Option<[u8; 4]>) -> OutboundPacket {
        OutboundPacket::sysex(0, &[0xF0, 0x41, 0x10, 0x42, 0x12, val, 0xF7], key)
    }

    #[test]
    fn channel_midi_is_unthrottled_fifo() {
        let mut q = OutboundQueue::new(30);
        q.push(sysex(0x01, Some([0, 0x40, 0x03, 0x03])));
        q.push(OutboundPacket::channel_3(0, 0xB0, 0x07, 100));
        q.push(OutboundPacket::channel_3(0, 0xB0, 0x07, 110));
        q.push(OutboundPacket::channel_3(0, 0xB0, 0x07, 120));

        let mut emitted = Vec::new();
        q.drain_ready(|p| emitted.push(p));

        // All 3 channel packets arrive first in exact FIFO order, plus the 1st SysEx packet.
        assert_eq!(emitted.len(), 4);
        assert_eq!(emitted[0].as_slice(), &[0xB0, 0x07, 100]);
        assert_eq!(emitted[1].as_slice(), &[0xB0, 0x07, 110]);
        assert_eq!(emitted[2].as_slice(), &[0xB0, 0x07, 120]);
        assert!(emitted[3].is_sysex);
    }

    #[test]
    fn sysex_coalescing_overwrites_in_place() {
        let mut q = OutboundQueue::new(30);
        let key_a = Some([0, 0x40, 0x03, 0x03]);
        let key_b = Some([0, 0x40, 0x03, 0x04]);

        q.push(sysex(10, key_a));
        q.push(sysex(20, key_b));
        q.push(sysex(30, key_a)); // Must overwrite key_a in place (keeping slot 0)
        q.push(sysex(40, key_a)); // Overwrites slot 0 again

        assert_eq!(q.sysex_len(), 2);

        let first = q.pop_ready().unwrap();
        assert_eq!(first.as_slice()[5], 40);

        q.advance_ms(30);
        let second = q.pop_ready().unwrap();
        assert_eq!(second.as_slice()[5], 20);
        assert!(q.is_empty());
    }

    #[test]
    fn sysex_none_key_preserves_fifo_without_collapsing() {
        let mut q = OutboundQueue::new(30);
        q.push(sysex(1, None));
        q.push(sysex(2, None));
        q.push(sysex(3, None));

        assert_eq!(q.sysex_len(), 3);

        let mut vals = Vec::new();
        vals.push(q.pop_ready().unwrap().as_slice()[5]);
        q.advance_ms(30);
        vals.push(q.pop_ready().unwrap().as_slice()[5]);
        q.advance_ms(30);
        vals.push(q.pop_ready().unwrap().as_slice()[5]);
        assert_eq!(vals, vec![1, 2, 3]);
    }

    #[test]
    fn pacing_cooldown_gates_wall_clock_and_audio_blocks() {
        let mut q = OutboundQueue::new(30);
        q.push(sysex(1, None));
        q.push(sysex(2, None));
        q.push(sysex(3, None));

        // Immediate drain emits only packet 1 and arms 30 ms cooldown.
        let mut out = Vec::new();
        q.step_ms(0, |p| out.push(p.as_slice()[5]));
        assert_eq!(out, vec![1]);
        assert_eq!(q.next_ready_in_ms(), Some(30));

        // 29 ms is not enough to fire packet 2.
        q.step_ms(29, |p| out.push(p.as_slice()[5]));
        assert_eq!(out, vec![1]);
        assert_eq!(q.next_ready_in_ms(), Some(1));

        // 1 more ms fires packet 2.
        q.step_ms(1, |p| out.push(p.as_slice()[5]));
        assert_eq!(out, vec![1, 2]);
        assert_eq!(q.next_ready_in_ms(), Some(30));

        // Audio block of 1440 samples at 48 kHz == exactly 30 ms -> fires packet 3.
        let mut offsets = Vec::new();
        q.step_audio_block(1440, 48_000.0, |off, p| {
            offsets.push((off, p.as_slice()[5]));
        });
        assert_eq!(offsets, vec![(1439, 3)]);
        assert!(q.is_empty());
    }
}
