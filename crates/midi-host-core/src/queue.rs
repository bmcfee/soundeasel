//! Dual-path outbound MIDI queue with unthrottled channel FIFO and paced,
//! barrier-safe coalescing SysEx transmission.

use std::collections::VecDeque;

use crate::OutboundPacket;

/// Priority/ordering lane for [`OutboundQueue::push_lane`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueLane {
    /// Immediate unthrottled fast path (live notes, Panic, Audition, performance CCs).
    Immediate,
    /// Ordered strictly after all previously queued SysEx packets.
    OrderedAfterSysEx,
}

/// Default cooldown between consecutive SysEx transmissions (30 ms).
pub const DEFAULT_SYSEX_COOLDOWN_MS: u32 = 30;

#[derive(Clone, Copy, Debug)]
struct QueuedChannel {
    packet: OutboundPacket,
    /// Minimum `sysex_emitted_seq` required before this channel packet may emit.
    /// `0` means unthrottled immediate fast path (live notes/CCs).
    wait_sysex_seq: u64,
}

#[derive(Clone, Copy, Debug)]
struct QueuedSysEx {
    packet: OutboundPacket,
    /// Optional minimum post-send cooldown in ms (e.g. 50 ms after GS Reset).
    min_post_cooldown_ms: u32,
}

/// Outbound MIDI queue supporting:
/// - An unthrottled FIFO fast path for live channel MIDI (`push` with `is_sysex == false`).
/// - Barrier-ordered channel MIDI (`push_ordered`) that waits for previously queued
///   SysEx packets (e.g. GS Reset or Rhythm Map changes) before emitting.
/// - A paced SysEx queue with configurable cooldown (`cooldown_ms`):
///   - Packets with `coalesce_key == Some(key)` overwrite any already-queued
///     SysEx entry with the same key in place, stopping at any barrier
///     (`coalesce_key == None`) so edits never jump backwards across resets or mode switches.
///   - Packets with `coalesce_key == None` are appended FIFO as ordering barriers.
#[derive(Clone, Debug)]
pub struct OutboundQueue {
    immediate_channel: VecDeque<OutboundPacket>,
    ordered_channel: VecDeque<QueuedChannel>,
    sysex_queue: VecDeque<QueuedSysEx>,
    cooldown_ms: u32,
    cooldown_remaining_us: u64,
    mandatory_recovery: bool,
    sysex_pushed_seq: u64,
    sysex_emitted_seq: u64,
    fixed_capacity: Option<(usize, usize)>,
    dropped_packets: u64,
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
            immediate_channel: VecDeque::new(),
            ordered_channel: VecDeque::new(),
            sysex_queue: VecDeque::new(),
            cooldown_ms,
            cooldown_remaining_us: 0,
            mandatory_recovery: false,
            sysex_pushed_seq: 0,
            sysex_emitted_seq: 0,
            fixed_capacity: None,
            dropped_packets: 0,
        }
    }

    /// Creates an empty queue with pre-allocated ring capacities so callers
    /// can enqueue and drain up to those capacities without heap growth.
    pub fn with_capacity(cooldown_ms: u32, channel_cap: usize, sysex_cap: usize) -> Self {
        Self {
            immediate_channel: VecDeque::with_capacity(channel_cap),
            ordered_channel: VecDeque::with_capacity(channel_cap),
            sysex_queue: VecDeque::with_capacity(sysex_cap),
            cooldown_ms,
            cooldown_remaining_us: 0,
            mandatory_recovery: false,
            sysex_pushed_seq: 0,
            sysex_emitted_seq: 0,
            fixed_capacity: None,
            dropped_packets: 0,
        }
    }

    /// Creates an empty RT-safe fixed-capacity queue that NEVER reallocates
    /// its internal `VecDeque` buffers on overflow. Critical Note Off / All
    /// Notes Off messages evict stale non-critical packets when saturated.
    pub fn with_fixed_capacity(cooldown_ms: u32, channel_cap: usize, sysex_cap: usize) -> Self {
        let ch = channel_cap.max(1);
        let sx = sysex_cap.max(1);
        Self {
            immediate_channel: VecDeque::with_capacity(ch),
            ordered_channel: VecDeque::with_capacity(ch),
            sysex_queue: VecDeque::with_capacity(sx),
            cooldown_ms,
            cooldown_remaining_us: 0,
            mandatory_recovery: false,
            sysex_pushed_seq: 0,
            sysex_emitted_seq: 0,
            fixed_capacity: Some((ch, sx)),
            dropped_packets: 0,
        }
    }

    /// Returns `true` if this queue enforces strict non-allocating fixed capacity.
    #[inline]
    pub fn is_fixed_capacity(&self) -> bool {
        self.fixed_capacity.is_some()
    }

    /// Total number of packets dropped or evicted due to fixed-capacity overflow.
    #[inline]
    pub fn dropped_count(&self) -> u64 {
        self.dropped_packets
    }

    /// Returns the configured SysEx pacing cooldown in milliseconds.
    #[inline]
    pub fn cooldown_ms(&self) -> u32 {
        self.cooldown_ms
    }

    /// Updates the SysEx pacing cooldown in milliseconds.
    ///
    /// Clamps any currently remaining cooldown to the new value (preserving active
    /// hardware recovery delays unless `cooldown_ms == 0`).
    pub fn set_cooldown_ms(&mut self, cooldown_ms: u32) {
        self.cooldown_ms = cooldown_ms;
        if cooldown_ms == 0 {
            self.cooldown_remaining_us = 0;
            self.mandatory_recovery = false;
        } else if !self.mandatory_recovery {
            let max_us = u64::from(cooldown_ms) * 1_000;
            if self.cooldown_remaining_us > max_us {
                self.cooldown_remaining_us = max_us;
            }
        }
    }

    /// Enqueues an outbound packet onto either the unthrottled channel FIFO or
    /// the paced SysEx queue.
    pub fn push(&mut self, packet: OutboundPacket) {
        self.push_internal(packet, false, 0);
    }

    /// Enqueues an outbound packet on the specified [`QueueLane`].
    #[inline]
    pub fn push_lane(&mut self, lane: QueueLane, packet: OutboundPacket) {
        match lane {
            QueueLane::Immediate => self.push(packet),
            QueueLane::OrderedAfterSysEx => self.push_ordered(packet),
        }
    }

    /// Enqueues a packet strictly ordered after all previously queued SysEx packets.
    ///
    /// For SysEx packets this behaves identically to [`Self::push`]. For channel
    /// MIDI packets (e.g. Portamento or Bank/Program setup during `sync_diff`),
    /// the packet waits until all earlier SysEx packets have been emitted.
    pub fn push_ordered(&mut self, packet: OutboundPacket) {
        self.push_internal(packet, true, 0);
    }

    /// Enqueues a SysEx packet with a minimum post-send recovery delay in milliseconds
    /// (e.g. `50 ms` after Roland GS Reset).
    pub fn push_sysex_with_min_cooldown(
        &mut self,
        mut packet: OutboundPacket,
        min_post_cooldown_ms: u32,
    ) {
        let min_us = min_post_cooldown_ms.saturating_mul(1_000);
        if packet.post_delay_us < min_us {
            packet.post_delay_us = min_us;
        }
        self.push_internal(packet, false, min_post_cooldown_ms);
    }

    #[inline]
    fn is_critical_note_release(pkt: &OutboundPacket) -> bool {
        if pkt.is_sysex || pkt.len == 0 {
            return false;
        }
        let d = pkt.as_slice();
        let kind = d[0] & 0xF0;
        if kind == 0x80 {
            return true;
        }
        if kind == 0x90 && d.len() >= 3 && (d[2] & 0x7F) == 0 {
            return true;
        }
        kind == 0xB0 && d.len() >= 3 && matches!(d[1] & 0x7F, 120 | 123)
    }

    fn push_internal(
        &mut self,
        mut packet: OutboundPacket,
        order_after_sysex: bool,
        min_post_cooldown_ms: u32,
    ) {
        if !packet.is_sysex {
            if order_after_sysex {
                if let Some((ch_cap, _)) = self.fixed_capacity {
                    if self.ordered_channel.len() >= ch_cap {
                        self.dropped_packets = self.dropped_packets.saturating_add(1);
                        return;
                    }
                }
                self.ordered_channel.push_back(QueuedChannel {
                    packet,
                    wait_sysex_seq: self.sysex_pushed_seq,
                });
            } else {
                if let Some(key) = packet.coalesce_key {
                    for queued in self.immediate_channel.iter_mut().rev() {
                        if queued.coalesce_key == Some(key) {
                            *queued = packet;
                            return;
                        }
                    }
                }
                if let Some((ch_cap, _)) = self.fixed_capacity {
                    if self.immediate_channel.len() >= ch_cap {
                        if Self::is_critical_note_release(&packet) {
                            let evict_idx = self
                                .immediate_channel
                                .iter()
                                .position(|p| {
                                    p.coalesce_key.is_some() && !Self::is_critical_note_release(p)
                                })
                                .or_else(|| {
                                    self.immediate_channel
                                        .iter()
                                        .position(|p| !Self::is_critical_note_release(p))
                                });
                            if let Some(idx) = evict_idx {
                                self.immediate_channel.remove(idx);
                                self.dropped_packets = self.dropped_packets.saturating_add(1);
                            } else {
                                self.dropped_packets = self.dropped_packets.saturating_add(1);
                                return;
                            }
                        } else {
                            self.dropped_packets = self.dropped_packets.saturating_add(1);
                            return;
                        }
                    }
                }
                self.immediate_channel.push_back(packet);
            }
            return;
        }

        let eff_min_ms = min_post_cooldown_ms.max(packet.post_delay_us.div_ceil(1_000));
        if eff_min_ms > 0 {
            packet.post_delay_us = packet.post_delay_us.max(eff_min_ms.saturating_mul(1_000));
        }

        if let Some(key) = packet.coalesce_key {
            // Search backwards from tail and stop at any ordering barrier (`coalesce_key == None`)
            // or larger multi-byte write at the same base address so a single-byte edit never
            // truncates a queued multi-byte DT1 block (such as 12-byte Scale Tuning `40 1x 40`).
            for queued in self.sysex_queue.iter_mut().rev() {
                if queued.packet.coalesce_key.is_none() {
                    break;
                }
                if queued.packet.coalesce_key == Some(key) {
                    if packet.len < queued.packet.len {
                        break;
                    }
                    let merged_min = queued.min_post_cooldown_ms.max(eff_min_ms);
                    packet.post_delay_us = packet
                        .post_delay_us
                        .max(queued.packet.post_delay_us)
                        .max(merged_min.saturating_mul(1_000));
                    queued.packet = packet;
                    queued.min_post_cooldown_ms = merged_min;
                    return;
                }
            }
        }
        if let Some((_, sysex_cap)) = self.fixed_capacity {
            if self.sysex_queue.len() >= sysex_cap {
                let evicted = if packet.coalesce_key.is_none() && self.ordered_channel.is_empty() {
                    self.sysex_queue
                        .iter()
                        .position(|q| q.packet.coalesce_key.is_some())
                        .and_then(|idx| self.sysex_queue.remove(idx))
                        .is_some()
                } else {
                    false
                };
                self.dropped_packets = self.dropped_packets.saturating_add(1);
                if !evicted {
                    return;
                }
            }
        }
        self.sysex_pushed_seq += 1;
        self.sysex_queue.push_back(QueuedSysEx {
            packet,
            min_post_cooldown_ms: eff_min_ms,
        });
    }

    /// Advances internal pacing time by `elapsed_us` microseconds.
    #[inline]
    pub fn advance_us(&mut self, elapsed_us: u64) {
        self.cooldown_remaining_us = self.cooldown_remaining_us.saturating_sub(elapsed_us);
        if self.cooldown_remaining_us == 0 {
            self.mandatory_recovery = false;
        }
    }

    /// Advances internal pacing time by `elapsed_ms` milliseconds.
    #[inline]
    pub fn advance_ms(&mut self, elapsed_ms: u32) {
        self.advance_us(u64::from(elapsed_ms) * 1_000);
    }

    /// Advances internal pacing time by `num_samples` at `sample_rate_hz`.
    #[inline]
    pub fn advance_samples(&mut self, num_samples: u32, sample_rate_hz: f64) {
        if num_samples == 0 || !sample_rate_hz.is_finite() || sample_rate_hz <= 0.0 {
            return;
        }
        let elapsed_us = ((f64::from(num_samples) * 1_000_000.0) / sample_rate_hz).round() as u64;
        self.advance_us(elapsed_us);
    }

    /// Pops the next unblocked channel MIDI packet (ignoring SysEx pacing for
    /// [`QueueLane::Immediate`], and honoring SysEx barriers + mandatory hardware
    /// recovery delays for [`QueueLane::OrderedAfterSysEx`]).
    #[inline]
    pub fn pop_ready_channel(&mut self) -> Option<OutboundPacket> {
        if let Some(pkt) = self.immediate_channel.pop_front() {
            return Some(pkt);
        }
        if self.mandatory_recovery && self.cooldown_remaining_us > 0 {
            return None;
        }
        if let Some(front) = self.ordered_channel.front() {
            if front.wait_sysex_seq <= self.sysex_emitted_seq {
                return self.ordered_channel.pop_front().map(|q| q.packet);
            }
        }
        None
    }

    #[inline]
    fn pop_sysex_now(&mut self) -> Option<OutboundPacket> {
        let q = self.sysex_queue.pop_front()?;
        self.sysex_emitted_seq += 1;
        let post_ms = if self.cooldown_ms == 0 {
            0
        } else {
            self.cooldown_ms.max(q.min_post_cooldown_ms)
        };
        self.cooldown_remaining_us = u64::from(post_ms) * 1_000;
        self.mandatory_recovery = self.cooldown_ms > 0 && q.min_post_cooldown_ms > 0;
        Some(q.packet)
    }

    /// Pops the next packet that is immediately ready for transmission.
    ///
    /// Unblocked channel MIDI packets are drained first with zero throttling.
    /// Once no unblocked channel MIDI remains, a SysEx packet is popped only
    /// when the cooldown timer has reached zero, re-arming the cooldown afterward.
    pub fn pop_ready(&mut self) -> Option<OutboundPacket> {
        if let Some(pkt) = self.pop_ready_channel() {
            return Some(pkt);
        }
        if self.cooldown_remaining_us == 0 {
            if let Some(pkt) = self.pop_sysex_now() {
                return Some(pkt);
            }
        }
        None
    }

    /// Drains all packets currently ready to send (all unblocked channel MIDI
    /// packets plus any SysEx packet(s) permitted by the current cooldown state).
    pub fn drain_ready<F: FnMut(OutboundPacket)>(&mut self, mut emit: F) {
        while let Some(pkt) = self.pop_ready() {
            emit(pkt);
        }
    }

    /// Wall-clock step helper: advances pacing by `elapsed_ms` and drains all
    /// ready packets.
    ///
    /// If `elapsed_ms` spans multiple cooldown periods and `cooldown_ms > 0`,
    /// emits at most one SysEx packet per cooldown window, immediately releasing
    /// any ordered channel MIDI packets unblocked by each SysEx packet (once any
    /// mandatory hardware recovery delay such as GS Reset 50 ms has elapsed).
    pub fn step_ms<F: FnMut(OutboundPacket)>(&mut self, elapsed_ms: u32, mut emit: F) {
        while let Some(pkt) = self.pop_ready_channel() {
            emit(pkt);
        }

        if self.sysex_queue.is_empty() && self.ordered_channel.is_empty() {
            self.advance_ms(elapsed_ms);
            return;
        }

        if self.cooldown_ms == 0 {
            self.cooldown_remaining_us = 0;
            self.mandatory_recovery = false;
            while let Some(ch_pkt) = self.pop_ready_channel() {
                emit(ch_pkt);
            }
            while let Some(pkt) = self.pop_sysex_now() {
                emit(pkt);
                while let Some(ch_pkt) = self.pop_ready_channel() {
                    emit(ch_pkt);
                }
            }
            return;
        }

        let mut remaining_us = u64::from(elapsed_ms) * 1_000;

        loop {
            if self.cooldown_remaining_us > remaining_us {
                self.cooldown_remaining_us -= remaining_us;
                break;
            }
            remaining_us -= self.cooldown_remaining_us;
            self.cooldown_remaining_us = 0;
            self.mandatory_recovery = false;

            while let Some(ch_pkt) = self.pop_ready_channel() {
                emit(ch_pkt);
            }

            if let Some(pkt) = self.pop_sysex_now() {
                emit(pkt);
                while let Some(ch_pkt) = self.pop_ready_channel() {
                    emit(ch_pkt);
                }
            } else {
                break;
            }
        }
    }

    /// Audio-buffer step helper for CLAP `process()` callbacks.
    ///
    /// Emits unblocked channel MIDI at sample offset `0`, then steps through
    /// `[0, num_samples)` emitting paced SysEx packets (and any channel MIDI
    /// unblocked by them) at the exact sample offset where their cooldown/recovery expires.
    pub fn step_audio_block<F: FnMut(u32, OutboundPacket)>(
        &mut self,
        num_samples: u32,
        sample_rate_hz: f64,
        mut emit: F,
    ) {
        if num_samples == 0 || !sample_rate_hz.is_finite() || sample_rate_hz <= 0.0 {
            return;
        }

        while let Some(pkt) = self.pop_ready_channel() {
            emit(0, pkt);
        }

        let block_us = ((f64::from(num_samples) * 1_000_000.0) / sample_rate_hz).round() as u64;
        if self.sysex_queue.is_empty() && self.ordered_channel.is_empty() {
            self.advance_us(block_us);
            return;
        }

        if self.cooldown_ms == 0 {
            self.cooldown_remaining_us = 0;
            self.mandatory_recovery = false;
            while let Some(ch_pkt) = self.pop_ready_channel() {
                emit(0, ch_pkt);
            }
            while let Some(pkt) = self.pop_sysex_now() {
                emit(0, pkt);
                while let Some(ch_pkt) = self.pop_ready_channel() {
                    emit(0, ch_pkt);
                }
            }
            return;
        }

        let mut cursor_us: u64 = 0;

        while cursor_us <= block_us {
            let remaining_in_block = block_us - cursor_us;
            if self.cooldown_remaining_us > remaining_in_block {
                self.cooldown_remaining_us -= remaining_in_block;
                break;
            }
            cursor_us += self.cooldown_remaining_us;
            self.cooldown_remaining_us = 0;
            self.mandatory_recovery = false;

            let sample_offset =
                (((cursor_us as f64) * sample_rate_hz) / 1_000_000.0).floor() as u32;
            let clamped_offset = sample_offset.min(num_samples.saturating_sub(1));

            while let Some(ch_pkt) = self.pop_ready_channel() {
                emit(clamped_offset, ch_pkt);
            }

            if let Some(pkt) = self.pop_sysex_now() {
                emit(clamped_offset, pkt);
                while let Some(ch_pkt) = self.pop_ready_channel() {
                    emit(clamped_offset, ch_pkt);
                }
            } else {
                break;
            }
        }
    }

    /// Returns milliseconds remaining until the next queued packet is ready,
    /// or `None` if the queue is completely empty.
    pub fn next_ready_in_ms(&self) -> Option<u32> {
        if !self.immediate_channel.is_empty() {
            return Some(0);
        }
        if let Some(front) = self.ordered_channel.front() {
            if front.wait_sysex_seq <= self.sysex_emitted_seq {
                if self.mandatory_recovery && self.cooldown_remaining_us > 0 {
                    return Some(self.cooldown_remaining_us.div_ceil(1_000) as u32);
                }
                return Some(0);
            }
        }
        if self.sysex_queue.is_empty() {
            return None;
        }
        Some(self.cooldown_remaining_us.div_ceil(1_000) as u32)
    }

    /// Drains all queued SysEx packets unconditionally (ignoring cooldown),
    /// leaving channel MIDI untouched. Used by `.syx` export helpers.
    pub fn drain_all_sysex(&mut self) -> impl Iterator<Item = OutboundPacket> + '_ {
        self.sysex_emitted_seq = self.sysex_pushed_seq;
        self.mandatory_recovery = false;
        self.sysex_queue.drain(..).map(|q| q.packet)
    }

    /// Drains all queued packets (channel MIDI and SysEx) in exact barrier-ordered
    /// transmission order, preserving each packet's `post_delay_us`.
    ///
    /// Used by paced Standard MIDI File (`.mid`) setup-bar export.
    pub fn drain_all_ordered(&mut self) -> Vec<OutboundPacket> {
        self.mandatory_recovery = false;
        self.cooldown_remaining_us = 0;
        let mut out = Vec::with_capacity(
            self.immediate_channel.len() + self.ordered_channel.len() + self.sysex_queue.len(),
        );
        while let Some(pkt) = self.pop_ready_channel() {
            out.push(pkt);
        }
        while let Some(q) = self.sysex_queue.pop_front() {
            self.sysex_emitted_seq += 1;
            let mut pkt = q.packet;
            if q.min_post_cooldown_ms > 0 {
                let effective_ms = q.min_post_cooldown_ms.max(self.cooldown_ms);
                pkt.post_delay_us = pkt.post_delay_us.max(effective_ms.saturating_mul(1_000));
            }
            out.push(pkt);
            while let Some(ch_pkt) = self.pop_ready_channel() {
                out.push(ch_pkt);
            }
        }
        while let Some(q) = self.ordered_channel.pop_front() {
            out.push(q.packet);
        }
        out
    }

    /// Number of queued channel MIDI packets (immediate + ordered).
    #[inline]
    pub fn channel_len(&self) -> usize {
        self.immediate_channel.len() + self.ordered_channel.len()
    }

    /// Number of queued SysEx packets.
    #[inline]
    pub fn sysex_len(&self) -> usize {
        self.sysex_queue.len()
    }

    /// Returns `true` if both channel and SysEx queues are empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.immediate_channel.is_empty()
            && self.ordered_channel.is_empty()
            && self.sysex_queue.is_empty()
    }

    /// Clears all queued packets and resets cooldown state.
    pub fn clear(&mut self) {
        self.immediate_channel.clear();
        self.ordered_channel.clear();
        self.sysex_queue.clear();
        self.cooldown_remaining_us = 0;
        self.mandatory_recovery = false;
        self.sysex_emitted_seq = self.sysex_pushed_seq;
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
        q.push(sysex(30, key_a));
        q.push(sysex(40, key_a));

        assert_eq!(q.sysex_len(), 2);

        let first = q.pop_ready().unwrap();
        assert_eq!(first.as_slice()[5], 40);

        q.advance_ms(30);
        let second = q.pop_ready().unwrap();
        assert_eq!(second.as_slice()[5], 20);
        assert!(q.is_empty());
    }

    #[test]
    fn sysex_coalescing_does_not_cross_barriers() {
        let mut q = OutboundQueue::new(30);
        let key_a = Some([0, 0x40, 0x03, 0x03]);

        q.push(sysex(10, key_a));
        q.push(sysex(99, None)); // Barrier (e.g. GS Reset or EFX Type)
        q.push(sysex(40, key_a)); // Must NOT overwrite slot 0 before the barrier!

        assert_eq!(q.sysex_len(), 3);
        let mut vals = Vec::new();
        q.step_ms(0, |p| vals.push(p.as_slice()[5]));
        q.step_ms(30, |p| vals.push(p.as_slice()[5]));
        q.step_ms(30, |p| vals.push(p.as_slice()[5]));
        assert_eq!(vals, vec![10, 99, 40]);
    }

    #[test]
    fn ordered_channel_midi_waits_for_preceding_sysex() {
        let mut q = OutboundQueue::new(30);
        q.push_sysex_with_min_cooldown(sysex(0x7F, None), 50); // GS Reset (50 ms recovery)
        q.push_ordered(OutboundPacket::channel_3(0, 0xB0, 65, 127)); // Portamento On

        // At t = 0: GS Reset emits, while ordered CC waits for the 50 ms mandatory recovery window
        let mut emitted = Vec::new();
        q.step_ms(0, |p| emitted.push(p));
        assert_eq!(emitted.len(), 1);
        assert!(emitted[0].is_sysex);
        assert_eq!(q.next_ready_in_ms(), Some(50));

        // Next SysEx also waits at least 50 ms after GS Reset; at 40 ms neither emits
        q.push(sysex(1, None));
        let mut after_40 = Vec::new();
        q.step_ms(40, |p| after_40.push(p));
        assert!(after_40.is_empty());

        // At 50 ms total: ordered Portamento CC unblocks BEFORE the subsequent SysEx
        let mut after_50 = Vec::new();
        q.step_ms(10, |p| after_50.push(p));
        assert_eq!(after_50.len(), 2);
        assert_eq!(after_50[0].as_slice(), &[0xB0, 65, 127]);
        assert!(after_50[1].is_sysex);
        assert_eq!(after_50[1].as_slice()[5], 1);
    }

    #[test]
    fn immediate_lane_never_blocks_behind_ordered_channel_or_recovery() {
        let mut q = OutboundQueue::new(30);
        // Queue 2 SysEx packets followed by an OrderedAfterSysEx CC
        q.push_sysex_with_min_cooldown(sysex(0x7F, None), 50);
        q.push(sysex(0x02, None));
        q.push_ordered(OutboundPacket::channel_3(0, 0xB0, 65, 127));

        // Emit first SysEx (GS Reset); ordered CC is now blocked behind SysEx #2 + 50 ms recovery
        let first = q.pop_ready().unwrap();
        assert!(first.is_sysex);
        assert!(q.pop_ready().is_none());

        // Push Immediate live Note On + Panic CC while ordered CC is blocked!
        q.push_lane(
            QueueLane::Immediate,
            OutboundPacket::channel_3(0, 0x90, 60, 100),
        );
        q.push_lane(
            QueueLane::Immediate,
            OutboundPacket::channel_3(0, 0xB0, 123, 0),
        );
        assert_eq!(q.next_ready_in_ms(), Some(0));

        // Immediate lane MUST drain immediately with zero head-of-line blocking
        let mut immediate_out = Vec::new();
        q.drain_ready(|p| immediate_out.push(p.as_slice().to_vec()));
        assert_eq!(
            immediate_out,
            vec![vec![0x90, 60, 100], vec![0xB0, 123, 0]]
        );
        // Ordered CC is still queued waiting for SysEx #2
        assert_eq!(q.channel_len(), 1);
        assert_eq!(q.sysex_len(), 1);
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

        let mut out = Vec::new();
        q.step_ms(0, |p| out.push(p.as_slice()[5]));
        assert_eq!(out, vec![1]);
        assert_eq!(q.next_ready_in_ms(), Some(30));

        q.step_ms(29, |p| out.push(p.as_slice()[5]));
        assert_eq!(out, vec![1]);
        assert_eq!(q.next_ready_in_ms(), Some(1));

        q.step_ms(1, |p| out.push(p.as_slice()[5]));
        assert_eq!(out, vec![1, 2]);
        assert_eq!(q.next_ready_in_ms(), Some(30));

        // 0-sample or NaN-rate blocks must emit nothing
        let mut bad = Vec::new();
        q.step_audio_block(0, 48_000.0, |off, p| bad.push((off, p.as_slice()[5])));
        q.step_audio_block(512, f64::NAN, |off, p| bad.push((off, p.as_slice()[5])));
        assert!(bad.is_empty());

        let mut offsets = Vec::new();
        q.step_audio_block(1440, 48_000.0, |off, p| {
            offsets.push((off, p.as_slice()[5]));
        });
        assert_eq!(offsets, vec![(1439, 3)]);
        assert!(q.is_empty());
    }

    #[test]
    fn fixed_capacity_preserves_note_offs_and_never_reallocates() {
        let mut q = OutboundQueue::with_fixed_capacity(30, 8, 8);
        assert!(q.is_fixed_capacity());
        let init_ch_cap = q.immediate_channel.capacity();
        let init_sx_cap = q.sysex_queue.capacity();

        // Fill immediate_channel to capacity with CCs (half coalescable, half non-coalescable)
        for i in 0..4u8 {
            q.push(OutboundPacket::from_slice(
                0,
                &[0xB0, 74, i],
                false,
                Some([0, 0xB0, 74, i]),
            ));
        }
        for i in 0..4u8 {
            q.push(OutboundPacket::channel_3(0, 0xB0, 1, 20 + i));
        }
        assert_eq!(q.channel_len(), 8);

        // Enqueue 4 Note Offs under full saturation: must evict stale CCs & never drop/realloc
        for note in 60u8..64u8 {
            q.push(OutboundPacket::channel_3(0, 0x80, note, 0));
        }
        assert_eq!(q.immediate_channel.capacity(), init_ch_cap);
        assert_eq!(q.dropped_count(), 4);
        assert_eq!(q.channel_len(), 8);

        let mut drained_note_offs = Vec::new();
        while let Some(pkt) = q.pop_ready_channel() {
            let d = pkt.as_slice();
            if d.len() == 3 && (d[0] & 0xF0) == 0x80 {
                drained_note_offs.push(d[1]);
            }
        }
        assert_eq!(drained_note_offs, vec![60, 61, 62, 63]);

        // Overflow SysEx queue (barriers + coalescable) must never reallocate
        for i in 0..16u8 {
            q.push(sysex(i, Some([0, 1, 2, i])));
        }
        assert_eq!(q.sysex_queue.capacity(), init_sx_cap);
        assert_eq!(q.sysex_len(), 8);
        assert_eq!(q.dropped_count(), 12);

        // A barrier pushes out an older coalescable SysEx when empty ordered_channel
        q.push(sysex(0x7F, None));
        assert_eq!(q.sysex_queue.capacity(), init_sx_cap);
        assert_eq!(q.sysex_len(), 8);
    }
}
