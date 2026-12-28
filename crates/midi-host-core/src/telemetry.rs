//! Allocation-free real-time DIN MIDI bandwidth telemetry and per-channel voice
//! activity tracking for standalone and CLAP audio hosts.

/// Theoretical maximum throughput of standard 31,250-baud DIN MIDI
/// (31,250 baud / 10 serial bits per byte = 3,125 bytes/sec).
pub const DIN_MIDI_MAX_BYTES_PER_SEC: u32 = 3125;

/// Number of sliding-window buckets (20 buckets × 50 ms = 1.0 s).
const TELEMETRY_BUCKETS: usize = 20;

/// Duration of each telemetry bucket in microseconds (50 ms).
const BUCKET_DURATION_US: u64 = 50_000;

/// Allocation-free sliding-window DIN MIDI bandwidth meter (20 × 50 ms = 1.0 s).
#[derive(Clone, Debug)]
pub struct WireTelemetry {
    buckets: [u32; TELEMETRY_BUCKETS],
    cursor: usize,
    remainder_us: u64,
    peak_bps: f32,
}

impl Default for WireTelemetry {
    fn default() -> Self {
        Self::new()
    }
}

impl WireTelemetry {
    /// Creates a zeroed bandwidth meter.
    pub const fn new() -> Self {
        Self {
            buckets: [0; TELEMETRY_BUCKETS],
            cursor: 0,
            remainder_us: 0,
            peak_bps: 0.0,
        }
    }

    /// Records `num_bytes` transmitted onto the MIDI wire in the current 50 ms bucket.
    #[inline]
    pub fn record_tx(&mut self, num_bytes: usize) {
        let add = num_bytes.min(u32::MAX as usize) as u32;
        self.buckets[self.cursor] = self.buckets[self.cursor].saturating_add(add);
        let cur = self.bytes_per_sec() as f32;
        if cur > self.peak_bps {
            self.peak_bps = cur;
        }
    }

    /// Advances the sliding window by `elapsed_us` microseconds, rotating buckets
    /// and decaying the held peak readout cleanly.
    pub fn advance_us(&mut self, elapsed_us: u64) {
        if elapsed_us == 0 {
            return;
        }
        let total = self.remainder_us.saturating_add(elapsed_us);
        let steps = total / BUCKET_DURATION_US;
        self.remainder_us = total % BUCKET_DURATION_US;

        if steps >= TELEMETRY_BUCKETS as u64 {
            self.buckets = [0; TELEMETRY_BUCKETS];
            self.cursor = 0;
        } else {
            for _ in 0..steps {
                self.cursor = (self.cursor + 1) % TELEMETRY_BUCKETS;
                self.buckets[self.cursor] = 0;
            }
        }

        let dt_s = (elapsed_us as f32) / 1_000_000.0;
        let cur = self.bytes_per_sec() as f32;
        self.peak_bps = (self.peak_bps * (-dt_s * 0.7).exp()).max(cur);
    }

    /// Returns total transmitted bytes across the trailing 1.0-second window.
    #[inline]
    pub fn bytes_per_sec(&self) -> u32 {
        self.buckets.iter().copied().fold(0u32, u32::saturating_add)
    }

    /// Returns DIN MIDI wire utilization (`bytes_per_sec / 3125.0`).
    #[inline]
    pub fn utilization(&self) -> f32 {
        (self.bytes_per_sec() as f32) / (DIN_MIDI_MAX_BYTES_PER_SEC as f32)
    }

    /// Returns the decayed peak bytes/sec readout.
    #[inline]
    pub fn peak_bytes_per_sec(&self) -> u32 {
        self.peak_bps.round() as u32
    }

    /// Resets all buckets and peak counters to zero.
    pub fn clear(&mut self) {
        self.buckets = [0; TELEMETRY_BUCKETS];
        self.cursor = 0;
        self.remainder_us = 0;
        self.peak_bps = 0.0;
    }

    /// Captures a lightweight, Copy-able [`TelemetrySnapshot`] for UI rendering.
    pub fn snapshot(
        &self,
        pending_sysex: usize,
        voices: &VoiceActivityTracker,
    ) -> TelemetrySnapshot {
        TelemetrySnapshot {
            bytes_per_sec: self.bytes_per_sec(),
            peak_bytes_per_sec: self.peak_bytes_per_sec(),
            utilization: self.utilization(),
            pending_sysex: pending_sysex.min(usize::from(u16::MAX)) as u16,
            total_held_voices: voices.total_held_voices,
            channel_led: voices.decay_intensity,
            last_note: voices.last_note,
            last_note_velocity: voices.last_note_velocity,
            last_note_channel: voices.last_note_channel,
            last_note_gate_open: voices.last_note_gate_open,
            note_on_seq: voices.note_on_seq,
            note_off_seq: voices.note_off_seq,
        }
    }
}

/// Allocation-free per-channel held voice counter and smooth LED decay tracker.
#[derive(Clone, Debug)]
pub struct VoiceActivityTracker {
    pub held_per_channel: [u16; 16],
    pub total_held_voices: u16,
    pub decay_intensity: [f32; 16],
    /// Most recently triggered MIDI note number (`0..=127`), if any.
    pub last_note: Option<u8>,
    /// Velocity (`0..=127`) of the most recently triggered MIDI note.
    pub last_note_velocity: u8,
    /// 0-indexed MIDI channel (`0..=15`) of the most recently triggered MIDI note.
    pub last_note_channel: u8,
    /// Whether the most recently triggered MIDI note's gate is currently open.
    pub last_note_gate_open: bool,
    /// Monotonic wrapping counter incremented on every Note On (`vel > 0`).
    pub note_on_seq: u32,
    /// Monotonic wrapping counter incremented when the tracked note's gate closes.
    pub note_off_seq: u32,
    /// Per-channel 128-key active note bitmap so duplicate Note Ons on the same
    /// pitch never inflate held-voice counts.
    active_notes: [[bool; 128]; 16],
}

impl Default for VoiceActivityTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl VoiceActivityTracker {
    /// Creates an idle voice activity tracker.
    pub const fn new() -> Self {
        Self {
            held_per_channel: [0; 16],
            total_held_voices: 0,
            decay_intensity: [0.0; 16],
            last_note: None,
            last_note_velocity: 100,
            last_note_channel: 0,
            last_note_gate_open: false,
            note_on_seq: 0,
            note_off_seq: 0,
            active_notes: [[false; 128]; 16],
        }
    }

    /// Records a Note On on 0-indexed MIDI `channel` (`0..=15`) and spikes its LED to `1.0`.
    #[inline]
    pub fn note_on(&mut self, channel: u8) {
        let ch = usize::from(channel & 0x0F);
        self.held_per_channel[ch] = self.held_per_channel[ch].saturating_add(1);
        self.total_held_voices = self.total_held_voices.saturating_add(1);
        self.decay_intensity[ch] = 1.0;
    }

    /// Records a Note On for a specific `(channel, note)` pair without double-counting
    /// overlapping legato triggers on the same pitch.
    #[inline]
    pub fn note_on_key(&mut self, channel: u8, note: u8) {
        self.note_on_key_vel(channel, note, 100);
    }

    /// Records a Note On with explicit `(channel, note, velocity)` telemetry without
    /// double-counting overlapping legato triggers on the same pitch.
    #[inline]
    pub fn note_on_key_vel(&mut self, channel: u8, note: u8, velocity: u8) {
        let ch_u8 = channel & 0x0F;
        let note_u8 = note & 0x7F;
        let ch = usize::from(ch_u8);
        let k = usize::from(note_u8);
        self.decay_intensity[ch] = 1.0;
        self.last_note = Some(note_u8);
        self.last_note_velocity = velocity.clamp(1, 127);
        self.last_note_channel = ch_u8;
        self.last_note_gate_open = true;
        self.note_on_seq = self.note_on_seq.wrapping_add(1);
        if !self.active_notes[ch][k] {
            self.active_notes[ch][k] = true;
            self.held_per_channel[ch] = self.held_per_channel[ch].saturating_add(1);
            self.total_held_voices = self.total_held_voices.saturating_add(1);
        }
    }

    /// Records a Note Off on 0-indexed MIDI `channel` (`0..=15`), clamping at `0`
    /// so unmatched Note Offs never underflow.
    #[inline]
    pub fn note_off(&mut self, channel: u8) {
        let ch = usize::from(channel & 0x0F);
        if self.held_per_channel[ch] > 0 {
            self.held_per_channel[ch] -= 1;
            self.total_held_voices = self.total_held_voices.saturating_sub(1);
        }
    }

    /// Records a Note Off for a specific `(channel, note)` pair, clamping safely at `0`.
    #[inline]
    pub fn note_off_key(&mut self, channel: u8, note: u8) {
        let ch_u8 = channel & 0x0F;
        let note_u8 = note & 0x7F;
        let ch = usize::from(ch_u8);
        let k = usize::from(note_u8);
        if self.active_notes[ch][k] {
            self.active_notes[ch][k] = false;
            if self.held_per_channel[ch] > 0 {
                self.held_per_channel[ch] -= 1;
                self.total_held_voices = self.total_held_voices.saturating_sub(1);
            }
        }
        if self.last_note_gate_open
            && self.last_note_channel == ch_u8
            && self.last_note == Some(note_u8)
        {
            self.last_note_gate_open = false;
            self.note_off_seq = self.note_off_seq.wrapping_add(1);
        }
    }

    /// Clears held voice count on a single MIDI channel (e.g. CC 120 / CC 123).
    #[inline]
    pub fn all_notes_off_channel(&mut self, channel: u8) {
        let ch_u8 = channel & 0x0F;
        let ch = usize::from(ch_u8);
        self.active_notes[ch] = [false; 128];
        let prev = self.held_per_channel[ch];
        self.held_per_channel[ch] = 0;
        self.total_held_voices = self.total_held_voices.saturating_sub(prev);
        if self.last_note_gate_open && self.last_note_channel == ch_u8 {
            self.last_note_gate_open = false;
            self.note_off_seq = self.note_off_seq.wrapping_add(1);
        }
    }

    /// Clears all held voice counts across all 16 channels (e.g. Panic).
    pub fn all_notes_off(&mut self) {
        self.active_notes = [[false; 128]; 16];
        self.held_per_channel = [0; 16];
        self.total_held_voices = 0;
        if self.last_note_gate_open {
            self.last_note_gate_open = false;
            self.note_off_seq = self.note_off_seq.wrapping_add(1);
        }
    }

    /// Inspects a raw outgoing MIDI message and updates held voice counts / LEDs.
    #[inline]
    pub fn observe_midi(&mut self, msg: &[u8]) {
        if msg.len() < 3 {
            return;
        }
        let status = msg[0];
        let kind = status & 0xF0;
        let ch = status & 0x0F;
        match kind {
            0x90 => {
                let note = msg[1] & 0x7F;
                let vel = msg[2] & 0x7F;
                if vel > 0 {
                    self.note_on_key_vel(ch, note, vel);
                } else {
                    self.note_off_key(ch, note);
                }
            }
            0x80 => self.note_off_key(ch, msg[1] & 0x7F),
            0xB0 => {
                let cc = msg[1] & 0x7F;
                if cc == 120 || cc == 123 {
                    self.all_notes_off_channel(ch);
                }
            }
            _ => {}
        }
    }

    /// Exponentially decays per-channel LED intensities over `elapsed_us` microseconds.
    pub fn decay_us(&mut self, elapsed_us: u64) {
        if elapsed_us == 0 {
            return;
        }
        let dt_s = (elapsed_us as f32) / 1_000_000.0;
        let factor = (-dt_s * 6.0).exp();
        for ch in 0..16 {
            let mut v = self.decay_intensity[ch] * factor;
            if self.held_per_channel[ch] > 0 {
                v = v.max(0.35);
            } else if v < 0.005 {
                v = 0.0;
            }
            self.decay_intensity[ch] = v;
        }
    }

    /// Returns `true` if any channel LED is currently illuminated.
    pub fn any_led_active(&self) -> bool {
        self.decay_intensity.iter().any(|&v| v > 0.005)
    }
}

/// Lightweight, allocation-free telemetry snapshot shared with the host UI.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TelemetrySnapshot {
    pub bytes_per_sec: u32,
    pub peak_bytes_per_sec: u32,
    pub utilization: f32,
    pub pending_sysex: u16,
    pub total_held_voices: u16,
    pub channel_led: [f32; 16],
    /// Most recently triggered MIDI note number (`0..=127`), if any.
    pub last_note: Option<u8>,
    /// Velocity (`0..=127`) of the most recently triggered note.
    pub last_note_velocity: u8,
    /// 0-indexed MIDI channel (`0..=15`) of the most recently triggered note.
    pub last_note_channel: u8,
    /// Whether the most recently triggered note's gate is currently open.
    pub last_note_gate_open: bool,
    /// Monotonic wrapping Note On sequence counter.
    pub note_on_seq: u32,
    /// Monotonic wrapping Note Off sequence counter.
    pub note_off_seq: u32,
}

const NOTE_SEQ_MASK: u32 = (1 << 22) - 1;

/// Packs all note telemetry fields into a single `u64` for tear-free atomic transfer
/// from the real-time audio thread (`0xFF` note = none).
#[inline]
pub fn pack_note_telemetry_u64(snap: &TelemetrySnapshot) -> u64 {
    let note = u64::from(snap.last_note.filter(|&n| n < 128).unwrap_or(0xFF));
    let vel = u64::from(snap.last_note_velocity & 0x7F);
    let gate = u64::from(u8::from(snap.last_note_gate_open));
    let ch = u64::from(snap.last_note_channel & 0x0F);
    let on_seq = u64::from(snap.note_on_seq & NOTE_SEQ_MASK);
    let off_seq = u64::from(snap.note_off_seq & NOTE_SEQ_MASK);
    note | (vel << 8) | (gate << 15) | (ch << 16) | (on_seq << 20) | (off_seq << 42)
}

/// Unpacks `(last_note, last_note_velocity, last_note_channel, last_note_gate_open, note_on_seq, note_off_seq)`
/// from a `u64` packed by [`pack_note_telemetry_u64`].
#[inline]
pub fn unpack_note_telemetry_u64(packed: u64) -> (Option<u8>, u8, u8, bool, u32, u32) {
    let note_raw = (packed & 0xFF) as u8;
    let last_note = if note_raw < 128 { Some(note_raw) } else { None };
    let vel = ((packed >> 8) & 0x7F) as u8;
    let gate = ((packed >> 15) & 1) != 0;
    let ch = ((packed >> 16) & 0x0F) as u8;
    let on_seq = ((packed >> 20) & u64::from(NOTE_SEQ_MASK)) as u32;
    let off_seq = ((packed >> 42) & u64::from(NOTE_SEQ_MASK)) as u32;
    (last_note, vel, ch, gate, on_seq, off_seq)
}

/// Timestamped live Note On/Off telemetry exposed on `HostUiContext` (updated on the GUI thread).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveNoteTelemetry {
    pub note: u8,
    pub velocity: u8,
    pub channel: u8,
    pub gate_open: bool,
    pub note_on_instant: std::time::Instant,
    pub note_off_instant: Option<std::time::Instant>,
    pub note_on_seq: u32,
}

/// GUI-thread helper that turns lock-free [`TelemetrySnapshot`] sequence transitions
/// into wall-clock timestamped [`LiveNoteTelemetry`] values.
#[derive(Clone, Debug, Default)]
pub struct LiveNoteTracker {
    last_on_seq: u32,
    last_off_seq: u32,
    current: Option<LiveNoteTelemetry>,
}

impl LiveNoteTracker {
    /// Creates an empty tracker with no note history.
    pub fn new() -> Self {
        Self::default()
    }

    /// Updates tracked live note state from `snap` at `std::time::Instant::now()`,
    /// filtering to `active_channel` when `Some(ch)`.
    pub fn update(
        &mut self,
        snap: &TelemetrySnapshot,
        active_channel: Option<u8>,
    ) -> Option<LiveNoteTelemetry> {
        self.update_at(snap, active_channel, std::time::Instant::now())
    }

    /// Deterministic timestamp variant of [`Self::update`].
    pub fn update_at(
        &mut self,
        snap: &TelemetrySnapshot,
        active_channel: Option<u8>,
        now: std::time::Instant,
    ) -> Option<LiveNoteTelemetry> {
        let on_seq = snap.note_on_seq & NOTE_SEQ_MASK;
        let off_seq = snap.note_off_seq & NOTE_SEQ_MASK;
        let ch_matches =
            active_channel.is_none_or(|ch| (ch & 0x0F) == (snap.last_note_channel & 0x0F));

        if on_seq != self.last_on_seq {
            self.last_on_seq = on_seq;
            self.last_off_seq = off_seq;
            if ch_matches {
                if let Some(note) = snap.last_note.filter(|&n| n < 128) {
                    self.current = Some(LiveNoteTelemetry {
                        note,
                        velocity: snap.last_note_velocity.clamp(1, 127),
                        channel: snap.last_note_channel & 0x0F,
                        gate_open: snap.last_note_gate_open,
                        note_on_instant: now,
                        note_off_instant: (!snap.last_note_gate_open).then_some(now),
                        note_on_seq: on_seq,
                    });
                }
            }
        } else if off_seq != self.last_off_seq {
            self.last_off_seq = off_seq;
            if let Some(cur) = &mut self.current {
                if cur.gate_open && !snap.last_note_gate_open {
                    cur.gate_open = false;
                    cur.note_off_instant = Some(now);
                }
            }
        } else if let Some(cur) = &mut self.current {
            if cur.gate_open && !snap.last_note_gate_open {
                cur.gate_open = false;
                cur.note_off_instant = Some(now);
            }
        }

        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_telemetry_sliding_window_rolls_over_after_one_second() {
        let mut t = WireTelemetry::new();
        t.record_tx(1000);
        assert_eq!(t.bytes_per_sec(), 1000);
        assert!((t.utilization() - (1000.0 / 3125.0)).abs() < 1e-5);
        assert_eq!(t.peak_bytes_per_sec(), 1000);

        // Advance 500 ms (10 buckets) and add 500 more bytes -> total 1500 B/s
        t.advance_us(500_000);
        t.record_tx(500);
        assert_eq!(t.bytes_per_sec(), 1500);
        assert_eq!(t.peak_bytes_per_sec(), 1500);

        // Advance another 500 ms (total 1.0 s since first tx) -> first 1000 bytes roll off!
        t.advance_us(500_000);
        assert_eq!(t.bytes_per_sec(), 500);
        // Peak decays gently but stays >= current
        assert!(t.peak_bytes_per_sec() >= 500);
        assert!(t.peak_bytes_per_sec() < 1500);

        // Advance another 1.0 s -> window completely empty
        t.advance_us(1_000_000);
        assert_eq!(t.bytes_per_sec(), 0);
        assert_eq!(t.utilization(), 0.0);
    }

    #[test]
    fn voice_activity_tracker_clamps_unmatched_note_offs_and_decays_leds() {
        let mut v = VoiceActivityTracker::new();
        // Unmatched Note Offs must not underflow
        v.note_off(0);
        v.note_off(5);
        assert_eq!(v.held_per_channel[0], 0);
        assert_eq!(v.total_held_voices, 0);

        // Two notes on Ch 2, one on Ch 9
        v.observe_midi(&[0x92, 60, 100]);
        v.observe_midi(&[0x92, 64, 90]);
        v.observe_midi(&[0x99, 36, 110]);
        assert_eq!(v.held_per_channel[2], 2);
        assert_eq!(v.held_per_channel[9], 1);
        assert_eq!(v.total_held_voices, 3);
        assert_eq!(v.decay_intensity[2], 1.0);
        assert_eq!(v.decay_intensity[9], 1.0);

        // Release all on Ch 9 + extra unmatched Note Off
        v.observe_midi(&[0x89, 36, 0]);
        v.observe_midi(&[0x99, 36, 0]);
        assert_eq!(v.held_per_channel[9], 0);
        assert_eq!(v.total_held_voices, 2);

        // Decay 1 second: Ch 9 fades to 0, Ch 2 stays softly lit (>= 0.35) while held
        v.decay_us(1_000_000);
        assert_eq!(v.decay_intensity[9], 0.0);
        assert!(v.decay_intensity[2] >= 0.34);

        // CC 123 (All Notes Off) clears Ch 2
        v.observe_midi(&[0xB2, 123, 0]);
        assert_eq!(v.held_per_channel[2], 0);
        assert_eq!(v.total_held_voices, 0);

        // Duplicate Note Ons on the same (ch, note) must not inflate held count
        v.observe_midi(&[0x90, 60, 100]);
        v.observe_midi(&[0x90, 60, 110]);
        assert_eq!(v.held_per_channel[0], 1);
        assert_eq!(v.total_held_voices, 1);
        v.observe_midi(&[0x80, 60, 0]);
        assert_eq!(v.held_per_channel[0], 0);
        assert_eq!(v.total_held_voices, 0);
    }

    #[test]
    fn note_telemetry_pack_unpack_and_live_tracker_transitions() {
        let wt = WireTelemetry::new();
        let mut v = VoiceActivityTracker::new();
        let mut tracker = LiveNoteTracker::new();
        let t0 = std::time::Instant::now();

        v.observe_midi(&[0x92, 64, 93]); // Ch 2 (0-indexed), E4, vel 93
        let snap1 = wt.snapshot(0, &v);
        let packed = pack_note_telemetry_u64(&snap1);
        assert_eq!(
            unpack_note_telemetry_u64(packed),
            (Some(64), 93, 2, true, 1, 0)
        );

        // Channel mismatch is ignored when filtering to Ch 0
        let mut tracker_other = LiveNoteTracker::new();
        assert_eq!(tracker_other.update_at(&snap1, Some(0), t0), None);
        // Channel match (Ch 2) captures note, velocity, and open gate
        let ev1 = tracker.update_at(&snap1, Some(2), t0).unwrap();
        assert_eq!(ev1.note, 64);
        assert_eq!(ev1.velocity, 93);
        assert!(ev1.gate_open);
        assert_eq!(ev1.note_off_instant, None);

        // Matching Note Off closes gate and stamps note_off_instant
        let t1 = t0 + std::time::Duration::from_millis(120);
        v.observe_midi(&[0x82, 64, 0]);
        let snap2 = wt.snapshot(0, &v);
        let ev2 = tracker.update_at(&snap2, Some(2), t1).unwrap();
        assert!(!ev2.gate_open);
        assert_eq!(ev2.note_off_instant, Some(t1));

        // Uninitialized sentinel unpacks cleanly
        assert_eq!(unpack_note_telemetry_u64(0xFF), (None, 0, 0, false, 0, 0));

        // Note On vel=0 closes gate; CC 123 (All Notes Off) closes gate; None matches omni
        let t2 = t1 + std::time::Duration::from_millis(50);
        v.observe_midi(&[0x92, 67, 80]);
        let snap3 = wt.snapshot(0, &v);
        let ev3 = tracker.update_at(&snap3, None, t2).unwrap();
        assert!(ev3.gate_open);
        assert_eq!(ev3.note, 67);

        let t3 = t2 + std::time::Duration::from_millis(40);
        v.observe_midi(&[0x92, 67, 0]);
        let snap4 = wt.snapshot(0, &v);
        let ev4 = tracker.update_at(&snap4, None, t3).unwrap();
        assert!(!ev4.gate_open);
        assert_eq!(ev4.note_off_instant, Some(t3));

        v.observe_midi(&[0x95, 72, 120]);
        let snap5 = wt.snapshot(0, &v);
        assert!(tracker.update_at(&snap5, None, t3).unwrap().gate_open);
        v.observe_midi(&[0xB5, 123, 0]);
        let snap6 = wt.snapshot(0, &v);
        let t4 = t3 + std::time::Duration::from_millis(20);
        assert!(!tracker.update_at(&snap6, None, t4).unwrap().gate_open);

        // Cover LiveNoteTracker::update() wrapper, note_off(ch), CC 120, all_notes_off(),
        // single-frame Note On+Off collapse, and fallback gate close without off_seq change
        v.observe_midi(&[0x91, 60, 100]);
        let snap_on = wt.snapshot(0, &v);
        assert!(tracker.update(&snap_on, None).unwrap().gate_open);
        let mut snap_dropped = snap_on;
        snap_dropped.last_note_gate_open = false;
        assert!(
            !tracker
                .update_at(&snap_dropped, None, t4)
                .unwrap()
                .gate_open
        );

        // Collapsed single-frame tap (on_seq jumped while gate_open == false)
        v.observe_midi(&[0x91, 62, 90]);
        v.observe_midi(&[0x81, 62, 0]);
        let snap_tap = wt.snapshot(0, &v);
        let ev_tap = tracker.update_at(&snap_tap, None, t4).unwrap();
        assert_eq!(ev_tap.note, 62);
        assert!(!ev_tap.gate_open);
        assert_eq!(ev_tap.note_off_instant, Some(t4));

        // CC 120 All Sound Off + note_off(ch) + all_notes_off()
        v.observe_midi(&[0x93, 65, 100]);
        v.note_off(3);
        v.observe_midi(&[0xB3, 120, 0]);
        v.observe_midi(&[0x94, 70, 100]);
        v.all_notes_off();
        assert_eq!(v.total_held_voices, 0);
        assert!(!v.last_note_gate_open);
        let empty_packed = pack_note_telemetry_u64(&TelemetrySnapshot::default());
        assert_eq!(unpack_note_telemetry_u64(empty_packed).0, None);
    }
}
