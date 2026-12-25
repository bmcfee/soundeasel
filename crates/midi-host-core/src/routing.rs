//! Sound-design and stem-bouncing MIDI routing primitives:
//! - [`InputRouter`]: stuck-note-safe Follow-Active-Part channel remapper
//! - [`StemGate`]: per-channel Mute/Solo gate that blocks Note On while always passing Note Off
//! - [`emit_panic`]: immediate 16-channel All Notes Off (CC 123) + All Sound Off (CC 120)
//! - [`AuditionScheduler`]: allocation-free timed note/chord audition generator

use std::time::Duration;

use crate::{OutboundPacket, OutboundQueue, QueueLane};

/// Maximum concurrent audition notes tracked by [`AuditionScheduler`].
pub const MAX_AUDITION_VOICES: usize = 32;

/// Toolbar audition preset mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AuditionMode {
    /// Single middle-C (C4 = 60) note preview.
    #[default]
    Note,
    /// C major triad (C4-E4-G4 = 60, 64, 67) chord preview.
    Triad,
    /// General MIDI acoustic bass drum hit (note 36).
    DrumHit,
}

/// Fixed-size, allocation-free audition request (suitable for lock-free SPSC rings).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuditionTrigger {
    pub port: u8,
    pub channel: u8,
    pub notes: [u8; 4],
    pub count: u8,
    pub velocity: u8,
    pub duration_ms: u32,
}

impl AuditionTrigger {
    /// Creates a single-note audition request.
    #[inline]
    pub const fn single_note(
        port: u8,
        channel: u8,
        note: u8,
        velocity: u8,
        duration_ms: u32,
    ) -> Self {
        Self {
            port,
            channel: channel & 0x0F,
            notes: [note & 0x7F, 0, 0, 0],
            count: 1,
            velocity: velocity & 0x7F,
            duration_ms,
        }
    }

    /// Creates an audition request from an [`AuditionMode`] on `(port, channel)`.
    #[inline]
    pub const fn for_mode(port: u8, channel: u8, mode: AuditionMode) -> Self {
        let ch = channel & 0x0F;
        match mode {
            AuditionMode::Note => Self {
                port,
                channel: ch,
                notes: [60, 0, 0, 0],
                count: 1,
                velocity: 100,
                duration_ms: 400,
            },
            AuditionMode::Triad => Self {
                port,
                channel: ch,
                notes: [60, 64, 67, 0],
                count: 3,
                velocity: 96,
                duration_ms: 550,
            },
            AuditionMode::DrumHit => Self {
                port,
                channel: ch,
                notes: [36, 0, 0, 0],
                count: 1,
                velocity: 112,
                duration_ms: 250,
            },
        }
    }

    /// Returns the slice of MIDI notes to trigger (`1..=4`).
    #[inline]
    pub fn notes_slice(&self) -> &[u8] {
        &self.notes[..usize::from(self.count.min(4))]
    }
}

/// Stuck-note-safe Follow-Active-Part MIDI input router.
///
/// Tracks the exact destination channel used for every active `(src_ch, note)`
/// Note On so switching the active part mid-note sends the matching Note Off
/// to the original destination channel, preventing hung notes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputRouter {
    /// When `true`, rewrites matching controller notes and performance controllers
    /// onto the active part's MIDI channel.
    pub enabled: bool,
    /// `None` = remap all incoming MIDI channels; `Some(ch)` = remap only channel `ch` (`0..=15`).
    pub source_channel: Option<u8>,
    /// Maps `(src_ch, note)` -> destination channel where the currently held Note On was sent.
    active_note_dest: [[Option<u8>; 128]; 16],
    /// Tracks destination channel where Sustain (CC 64 >= 64) is currently held per `src_ch`.
    sustain_held_dest: [Option<u8>; 16],
}

impl Default for InputRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl InputRouter {
    /// Creates a disabled `InputRouter` with empty active-note tracking.
    pub const fn new() -> Self {
        Self {
            enabled: false,
            source_channel: None,
            active_note_dest: [[None; 128]; 16],
            sustain_held_dest: [None; 16],
        }
    }

    /// Packs `(enabled, source_channel)` into a single `u16` for lock-free atomic sync.
    #[inline]
    pub const fn config_to_atomic_bits(&self) -> u16 {
        let ch_bits = match self.source_channel {
            Some(ch) => (ch & 0x0F) as u16,
            None => 0x00FF,
        };
        let en_bit = if self.enabled { 0x0100 } else { 0 };
        en_bit | ch_bits
    }

    /// Applies `(enabled, source_channel)` decoded from [`Self::config_to_atomic_bits`].
    #[inline]
    pub fn apply_config_atomic_bits(&mut self, bits: u16) {
        self.enabled = (bits & 0x0100) != 0;
        let low = (bits & 0x00FF) as u8;
        self.source_channel = if low < 16 { Some(low) } else { None };
    }

    /// Applies `(enabled, source_channel)` decoded from [`Self::config_to_atomic_bits`],
    /// releasing any held sustain pedals if Follow-Active-Part transitions from enabled to disabled.
    #[inline]
    pub fn apply_config_atomic_bits_releasing<F: FnMut(&[u8])>(&mut self, bits: u16, mut emit: F) {
        let was_enabled = self.enabled;
        self.apply_config_atomic_bits(bits);
        if was_enabled && !self.enabled {
            self.release_all_held_sustain(&mut emit);
        }
    }

    /// Toggles Follow-Active-Part and releases any held sustain pedals when disabling.
    pub fn set_enabled<F: FnMut(&[u8])>(&mut self, enabled: bool, mut emit: F) {
        let was_enabled = self.enabled;
        self.enabled = enabled;
        if was_enabled && !enabled {
            self.release_all_held_sustain(&mut emit);
        }
    }

    /// Releases CC 64 (Sustain = 0) on every channel where sustain is currently held.
    pub fn release_all_held_sustain<F: FnMut(&[u8])>(&mut self, mut emit: F) {
        for slot in &mut self.sustain_held_dest {
            if let Some(old_ch) = slot.take() {
                emit(&[0xB0 | old_ch, 64, 0]);
            }
        }
    }

    /// Clears active note and sustain tracking (call after Panic).
    pub fn reset_active_tracking(&mut self) {
        self.active_note_dest = [[None; 128]; 16];
        self.sustain_held_dest = [None; 16];
    }

    /// Releases held Sustain (CC 64 = 0) on any old channel when switching the
    /// active part while the sustain pedal is depressed.
    pub fn on_active_part_changed<F: FnMut(&[u8])>(
        &mut self,
        new_active_ch: Option<u8>,
        mut emit: F,
    ) {
        let new_ch = new_active_ch.map(|c| c & 0x0F);
        for slot in &mut self.sustain_held_dest {
            if let Some(old_ch) = *slot {
                if Some(old_ch) != new_ch {
                    let release = [0xB0 | old_ch, 64, 0];
                    emit(&release);
                    *slot = None;
                }
            }
        }
    }

    /// Routes one raw incoming MIDI message through Follow-Active-Part, invoking
    /// `emit` zero or more times with the rewritten raw MIDI bytes.
    pub fn route_message<F: FnMut(&[u8])>(
        &mut self,
        msg: &[u8],
        active_part_ch: Option<u8>,
        mut emit: F,
    ) {
        if msg.len() < 2 {
            emit(msg);
            return;
        }
        let status = msg[0];
        if !(0x80..0xF0).contains(&status) {
            emit(msg);
            return;
        }
        let kind = status & 0xF0;
        let src_ch = usize::from(status & 0x0F);

        // Even if Follow-Active-Part was toggled off or source_channel changed while
        // keys or sustain were held, always release tracked active notes & sustain on their original channel!
        if !self.enabled
            || self
                .source_channel
                .is_some_and(|req| usize::from(req & 0x0F) != src_ch)
        {
            if kind == 0x80 && msg.len() >= 3 {
                let note = usize::from(msg[1] & 0x7F);
                if let Some(orig_ch) = self.active_note_dest[src_ch][note].take() {
                    emit(&[0x80 | orig_ch, msg[1] & 0x7F, msg[2] & 0x7F]);
                    return;
                }
            } else if kind == 0x90 && msg.len() >= 3 && (msg[2] & 0x7F) == 0 {
                let note = usize::from(msg[1] & 0x7F);
                if let Some(orig_ch) = self.active_note_dest[src_ch][note].take() {
                    emit(&[0x90 | orig_ch, msg[1] & 0x7F, 0]);
                    return;
                }
            } else if kind == 0xB0
                && msg.len() >= 3
                && (msg[1] & 0x7F) == 64
                && (msg[2] & 0x7F) < 64
            {
                if let Some(orig_ch) = self.sustain_held_dest[src_ch].take() {
                    emit(&[0xB0 | orig_ch, 64, msg[2] & 0x7F]);
                    if usize::from(orig_ch) != src_ch {
                        emit(msg);
                    }
                    return;
                }
            }
            emit(msg);
            return;
        }

        let dest_ch = match active_part_ch {
            Some(ch) if ch < 16 => ch,
            _ => src_ch as u8,
        };

        match kind {
            0x90 if msg.len() >= 3 => {
                let note_byte = msg[1] & 0x7F;
                let note = usize::from(note_byte);
                let vel = msg[2] & 0x7F;
                if vel > 0 {
                    // If this key was already held on a different channel, release old note first
                    if let Some(prev_ch) = self.active_note_dest[src_ch][note] {
                        if prev_ch != dest_ch {
                            emit(&[0x80 | prev_ch, note_byte, 0]);
                        }
                    }
                    self.active_note_dest[src_ch][note] = Some(dest_ch);
                    emit(&[0x90 | dest_ch, note_byte, vel]);
                } else {
                    let off_ch = self.active_note_dest[src_ch][note]
                        .take()
                        .unwrap_or(dest_ch);
                    emit(&[0x90 | off_ch, note_byte, 0]);
                }
            }
            0x80 if msg.len() >= 3 => {
                let note_byte = msg[1] & 0x7F;
                let note = usize::from(note_byte);
                let vel = msg[2] & 0x7F;
                let off_ch = self.active_note_dest[src_ch][note]
                    .take()
                    .unwrap_or(dest_ch);
                emit(&[0x80 | off_ch, note_byte, vel]);
            }
            0xA0 if msg.len() >= 3 => {
                let note_byte = msg[1] & 0x7F;
                let note = usize::from(note_byte);
                let target_ch = self.active_note_dest[src_ch][note].unwrap_or(dest_ch);
                emit(&[0xA0 | target_ch, note_byte, msg[2] & 0x7F]);
            }
            0xB0 if msg.len() >= 3 => {
                let cc = msg[1] & 0x7F;
                let val = msg[2] & 0x7F;
                match cc {
                    64 => {
                        if val >= 64 {
                            if let Some(old_ch) = self.sustain_held_dest[src_ch] {
                                if old_ch != dest_ch {
                                    emit(&[0xB0 | old_ch, 64, 0]);
                                }
                            }
                            self.sustain_held_dest[src_ch] = Some(dest_ch);
                            emit(&[0xB0 | dest_ch, 64, val]);
                        } else {
                            let rel_ch = self.sustain_held_dest[src_ch].take().unwrap_or(dest_ch);
                            emit(&[0xB0 | rel_ch, 64, val]);
                            if rel_ch != dest_ch {
                                emit(&[0xB0 | dest_ch, 64, val]);
                            }
                        }
                    }
                    1 | 11 => {
                        emit(&[0xB0 | dest_ch, cc, val]);
                    }
                    _ => emit(msg),
                }
            }
            0xD0 if msg.len() >= 2 => {
                emit(&[0xD0 | dest_ch, msg[1] & 0x7F]);
            }
            0xE0 if msg.len() >= 3 => {
                emit(&[0xE0 | dest_ch, msg[1] & 0x7F, msg[2] & 0x7F]);
            }
            _ => emit(msg),
        }
    }
}

/// Per-MIDI-channel Mute/Solo gate for clean stem bouncing without hanging notes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StemGate {
    pub muted: [bool; 16],
    pub soloed: [bool; 16],
}

impl StemGate {
    /// Creates an open gate (all 16 channels unmuted and unsoloed).
    pub const fn new() -> Self {
        Self {
            muted: [false; 16],
            soloed: [false; 16],
        }
    }

    /// Updates both mute and solo channel masks.
    #[inline]
    pub fn set_masks(&mut self, muted: [bool; 16], soloed: [bool; 16]) {
        self.muted = muted;
        self.soloed = soloed;
    }

    /// Packs all 16 mute flags (bits `0..16`) and 16 solo flags (bits `16..32`)
    /// into a single `u32` for lock-free atomic audio-thread synchronization.
    pub fn to_atomic_bits(&self) -> u32 {
        let mut bits = 0u32;
        for ch in 0..16 {
            if self.muted[ch] {
                bits |= 1u32 << ch;
            }
            if self.soloed[ch] {
                bits |= 1u32 << (ch + 16);
            }
        }
        bits
    }

    /// Decodes a `StemGate` from [`Self::to_atomic_bits`].
    pub fn from_atomic_bits(bits: u32) -> Self {
        let mut gate = Self::new();
        for ch in 0..16 {
            gate.muted[ch] = (bits & (1u32 << ch)) != 0;
            gate.soloed[ch] = (bits & (1u32 << (ch + 16))) != 0;
        }
        gate
    }

    /// Returns `true` iff `channel` (`0..=15`) is audible:
    /// `!muted[ch] && (no channel is soloed || soloed[ch])`.
    #[inline]
    pub fn is_channel_audible(&self, channel: u8) -> bool {
        let ch = usize::from(channel & 0x0F);
        let any_solo = self.soloed.iter().any(|&s| s);
        !self.muted[ch] && (!any_solo || self.soloed[ch])
    }

    /// Returns `true` if `msg` should be forwarded to hardware.
    ///
    /// Blocks Note On (`vel > 0`) on non-audible channels; ALWAYS passes Note Off
    /// (`0x80` and `0x90` with `vel == 0`) and all non-note messages through so
    /// toggling Mute/Solo mid-phrase never leaves stuck notes.
    #[inline]
    pub fn allows_message(&self, msg: &[u8]) -> bool {
        if msg.len() >= 3 && (msg[0] & 0xF0) == 0x90 {
            let vel = msg[2] & 0x7F;
            if vel > 0 {
                return self.is_channel_audible(msg[0] & 0x0F);
            }
        }
        true
    }
}

/// Immediately queues CC 123 (All Notes Off) and CC 120 (All Sound Off) across
/// all 16 MIDI channels (`0..=15`) via [`QueueLane::Immediate`].
pub fn emit_panic(port: u8, out: &mut OutboundQueue) {
    for ch in 0u8..16u8 {
        out.push_lane(
            QueueLane::Immediate,
            OutboundPacket::channel_3(port, 0xB0 | ch, 123, 0),
        );
        out.push_lane(
            QueueLane::Immediate,
            OutboundPacket::channel_3(port, 0xB0 | ch, 120, 0),
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ActiveAuditionNote {
    port: u8,
    channel: u8,
    note: u8,
    remaining_us: u64,
}

/// Allocation-free audition note/chord scheduler steppable by wall-clock
/// [`Duration`] or audio sample count.
#[derive(Clone, Debug)]
pub struct AuditionScheduler {
    slots: [Option<ActiveAuditionNote>; MAX_AUDITION_VOICES],
}

impl Default for AuditionScheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl AuditionScheduler {
    /// Creates an empty scheduler with zero active voices.
    pub const fn new() -> Self {
        Self {
            slots: [None; MAX_AUDITION_VOICES],
        }
    }

    /// Immediately pushes a Note On via [`QueueLane::Immediate`] and schedules
    /// the matching Note Off after `duration_ms`.
    pub fn trigger_note(
        &mut self,
        port: u8,
        ch: u8,
        note: u8,
        vel: u8,
        duration_ms: u32,
        out: &mut OutboundQueue,
    ) {
        let ch = ch & 0x0F;
        let note = note & 0x7F;
        let vel = (vel & 0x7F).max(1);
        let dur_us = u64::from(duration_ms.max(1)) * 1_000;

        // Retrigger existing matching voice cleanly
        let mut target_idx = None;
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if let Some(active) = slot {
                if active.port == port && active.channel == ch && active.note == note {
                    out.push_lane(
                        QueueLane::Immediate,
                        OutboundPacket::channel_3(port, 0x80 | ch, note, 0),
                    );
                    target_idx = Some(i);
                    break;
                }
            }
        }

        let idx = target_idx
            .or_else(|| self.slots.iter().position(Option::is_none))
            .unwrap_or_else(|| {
                // Evict voice closest to finishing and release it cleanly
                let evict = self
                    .slots
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, s)| s.map_or(0, |a| a.remaining_us))
                    .map_or(0, |(i, _)| i);
                if let Some(old) = self.slots[evict].take() {
                    out.push_lane(
                        QueueLane::Immediate,
                        OutboundPacket::channel_3(old.port, 0x80 | old.channel, old.note, 0),
                    );
                }
                evict
            });

        out.push_lane(
            QueueLane::Immediate,
            OutboundPacket::channel_3(port, 0x90 | ch, note, vel),
        );
        self.slots[idx] = Some(ActiveAuditionNote {
            port,
            channel: ch,
            note,
            remaining_us: dur_us,
        });
    }

    /// Triggers a slice of notes simultaneously as a chord via [`Self::trigger_note`].
    pub fn trigger_chord(
        &mut self,
        port: u8,
        ch: u8,
        notes: &[u8],
        vel: u8,
        duration_ms: u32,
        out: &mut OutboundQueue,
    ) {
        for &note in notes {
            self.trigger_note(port, ch, note, vel, duration_ms, out);
        }
    }

    /// Triggers an [`AuditionTrigger`] request.
    pub fn trigger_request(&mut self, req: AuditionTrigger, out: &mut OutboundQueue) {
        self.trigger_chord(
            req.port,
            req.channel,
            req.notes_slice(),
            req.velocity,
            req.duration_ms,
            out,
        );
    }

    /// Advances scheduled audition durations by wall-clock [`Duration`] and emits
    /// Note Offs for any expired voices via [`QueueLane::Immediate`].
    pub fn step_duration(&mut self, elapsed: Duration, out: &mut OutboundQueue) {
        let elapsed_us = elapsed.as_micros().min(u128::from(u64::MAX)) as u64;
        self.step_us(elapsed_us, out);
    }

    /// Advances scheduled audition durations by `num_samples` at `sample_rate_hz`
    /// and emits Note Offs for any expired voices via [`QueueLane::Immediate`].
    pub fn step_samples(&mut self, num_samples: u32, sample_rate_hz: f64, out: &mut OutboundQueue) {
        if num_samples == 0 || !sample_rate_hz.is_finite() || sample_rate_hz <= 0.0 {
            return;
        }
        let elapsed_us = ((f64::from(num_samples) * 1_000_000.0) / sample_rate_hz).round() as u64;
        self.step_us(elapsed_us, out);
    }

    /// Advances scheduled audition durations by `elapsed_us` microseconds.
    pub fn step_us(&mut self, elapsed_us: u64, out: &mut OutboundQueue) {
        if elapsed_us == 0 {
            return;
        }
        for slot in &mut self.slots {
            if let Some(active) = slot {
                active.remaining_us = active.remaining_us.saturating_sub(elapsed_us);
                if active.remaining_us == 0 {
                    out.push_lane(
                        QueueLane::Immediate,
                        OutboundPacket::channel_3(
                            active.port,
                            0x80 | active.channel,
                            active.note,
                            0,
                        ),
                    );
                    *slot = None;
                }
            }
        }
    }

    /// Returns `true` if any audition notes are currently sounding.
    pub fn has_active(&self) -> bool {
        self.slots.iter().any(Option::is_some)
    }

    /// Returns milliseconds until the earliest scheduled Note Off, if any.
    pub fn next_due_in_ms(&self) -> Option<u32> {
        self.slots
            .iter()
            .filter_map(|s| s.as_ref().map(|a| a.remaining_us))
            .min()
            .map(|us| us.div_ceil(1_000) as u32)
    }

    /// Clears all pending audition Note Offs without emitting packets (e.g. after Panic).
    pub fn clear(&mut self) {
        self.slots = [None; MAX_AUDITION_VOICES];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follow_active_part_sends_note_off_to_original_channel_and_releases_sustain() {
        let mut router = InputRouter::new();
        router.enabled = true;

        // Play C4 on Ch 0 while Active Part is Ch 2 (Part 3) and hold Sustain
        let mut out = Vec::new();
        router.route_message(&[0x90, 60, 100], Some(2), |m| out.push(m.to_vec()));
        router.route_message(&[0xB0, 64, 127], Some(2), |m| out.push(m.to_vec()));
        router.route_message(&[0xE0, 0x00, 0x60], Some(2), |m| out.push(m.to_vec()));
        router.route_message(&[0xB0, 1, 80], Some(2), |m| out.push(m.to_vec()));
        assert_eq!(
            out,
            vec![
                vec![0x92, 60, 100],
                vec![0xB2, 64, 127],
                vec![0xE2, 0x00, 0x60],
                vec![0xB2, 1, 80],
            ]
        );

        // Switch Active Part to Ch 5 while key C4 and sustain are held!
        out.clear();
        router.on_active_part_changed(Some(5), |m| out.push(m.to_vec()));
        assert_eq!(out, vec![vec![0xB2, 64, 0]]);

        // Release C4 (Note Off) on Ch 0 -> MUST go to original Ch 2, NOT new Ch 5!
        out.clear();
        router.route_message(&[0x80, 60, 0], Some(5), |m| out.push(m.to_vec()));
        assert_eq!(out, vec![vec![0x82, 60, 0]]);

        // Next Note On goes to new Active Part Ch 5, and Note On vel=0 goes to Ch 5
        out.clear();
        router.route_message(&[0x90, 64, 90], Some(5), |m| out.push(m.to_vec()));
        router.route_message(&[0x90, 64, 0], Some(7), |m| out.push(m.to_vec()));
        assert_eq!(out, vec![vec![0x95, 64, 90], vec![0x95, 64, 0]]);

        // Hold sustain on Ch 5 then disable Follow Part -> releases sustain on Ch 5 cleanly
        out.clear();
        router.route_message(&[0xB0, 64, 127], Some(5), |m| out.push(m.to_vec()));
        assert_eq!(out, vec![vec![0xB5, 64, 127]]);
        out.clear();
        router.set_enabled(false, |m| out.push(m.to_vec()));
        assert_eq!(out, vec![vec![0xB5, 64, 0]]);
    }

    #[test]
    fn stem_gate_blocks_note_on_on_muted_or_unsoloed_channels_but_passes_note_off() {
        let mut gate = StemGate::new();
        assert!(gate.is_channel_audible(0));
        assert!(gate.allows_message(&[0x90, 60, 100]));

        // Mute Ch 0: Note On blocked, Note Off and vel==0 allowed
        gate.muted[0] = true;
        assert!(!gate.is_channel_audible(0));
        assert!(!gate.allows_message(&[0x90, 60, 100]));
        assert!(gate.allows_message(&[0x80, 60, 0]));
        assert!(gate.allows_message(&[0x90, 60, 0]));
        assert!(gate.allows_message(&[0x91, 60, 100]));

        // Solo Ch 2: only Ch 2 Note On passes; Ch 1 Note On blocked; Ch 1 Note Off passes
        gate.muted[0] = false;
        gate.soloed[2] = true;
        assert!(!gate.is_channel_audible(1));
        assert!(gate.is_channel_audible(2));
        assert!(!gate.allows_message(&[0x91, 60, 100]));
        assert!(gate.allows_message(&[0x81, 60, 0]));
        assert!(gate.allows_message(&[0x92, 60, 100]));

        // Atomic u32 round-trip preserves exact masks
        let roundtrip = StemGate::from_atomic_bits(gate.to_atomic_bits());
        assert_eq!(roundtrip, gate);
    }

    #[test]
    fn emit_panic_queues_32_immediate_channel_messages() {
        let mut q = OutboundQueue::default();
        emit_panic(0, &mut q);
        assert_eq!(q.channel_len(), 32);
        assert_eq!(q.sysex_len(), 0);

        let mut drained = Vec::new();
        q.drain_ready(|p| drained.push(p));
        assert_eq!(drained.len(), 32);
        for ch in 0u8..16u8 {
            assert_eq!(
                drained[usize::from(ch) * 2].as_slice(),
                &[0xB0 | ch, 123, 0]
            );
            assert_eq!(
                drained[usize::from(ch) * 2 + 1].as_slice(),
                &[0xB0 | ch, 120, 0]
            );
        }
    }

    #[test]
    fn audition_scheduler_fires_matching_note_offs_by_duration_and_samples() {
        let mut sched = AuditionScheduler::new();
        let mut q = OutboundQueue::default();

        // Trigger C-E-G triad for 200 ms on Ch 3
        sched.trigger_chord(0, 3, &[60, 64, 67], 100, 200, &mut q);
        let mut on_pkts = Vec::new();
        q.drain_ready(|p| on_pkts.push(p.as_slice().to_vec()));
        assert_eq!(
            on_pkts,
            vec![
                vec![0x93, 60, 100],
                vec![0x93, 64, 100],
                vec![0x93, 67, 100],
            ]
        );
        assert!(sched.has_active());

        // Advance 100 ms -> no Note Offs yet
        sched.step_duration(Duration::from_millis(100), &mut q);
        assert!(q.is_empty());

        // Advance remaining 100 ms via audio samples (4800 samples @ 48 kHz = 100 ms)
        sched.step_samples(4800, 48_000.0, &mut q);
        assert!(!sched.has_active());
        let mut off_pkts = Vec::new();
        q.drain_ready(|p| off_pkts.push(p.as_slice().to_vec()));
        assert_eq!(
            off_pkts,
            vec![vec![0x83, 60, 0], vec![0x83, 64, 0], vec![0x83, 67, 0]]
        );
    }
}
