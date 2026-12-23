//! Scene/Snapshot slots, MIDI scene trigger matching, bounded Undo/Redo history,
//! and A/B comparison buffers for hardware synthesizer hosts.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Fixed number of scene/snapshot slots persisted per host state.
pub const NUM_SCENE_SLOTS: usize = 16;

/// Maximum number of undo snapshots retained by [`StateHistory`].
pub const MAX_UNDO_HISTORY: usize = 64;

/// Default gesture/drag coalescing window for [`StateHistory::push_undo_checkpoint`] (500 ms).
pub const DEFAULT_UNDO_COALESCE_MS: u64 = 500;

/// A named snapshot of device state stored in one of the 16 scene slots.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneSlot<S> {
    pub name: String,
    pub state: S,
}

/// Incoming MIDI message type that can recall a scene slot (`0..16`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SceneTriggerKind {
    /// MIDI Program Change `0..=15` recalls scene slot `0..=15`.
    ProgramChange,
    /// MIDI Control Change on the configured CC number with value `0..=15` recalls scene slot `0..=15`.
    ControlChange(u8),
}

fn default_scene_trigger_kind() -> SceneTriggerKind {
    SceneTriggerKind::ProgramChange
}

/// Configuration for recalling persisted scene slots via incoming MIDI messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SceneTriggerConfig {
    /// Master enable for MIDI-triggered scene recall.
    #[serde(default)]
    pub enabled: bool,
    /// Optional 0-indexed MIDI channel restriction (`None` = omni, `Some(0..=15)` = specific channel).
    #[serde(default)]
    pub channel: Option<u8>,
    /// Trigger message kind (`ProgramChange` or `ControlChange(cc)`).
    #[serde(default = "default_scene_trigger_kind")]
    pub trigger_kind: SceneTriggerKind,
}

impl Default for SceneTriggerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            channel: None,
            trigger_kind: SceneTriggerKind::ProgramChange,
        }
    }
}

impl SceneTriggerConfig {
    /// Clamps channel and CC numbers to valid MIDI ranges.
    pub fn sanitize(&mut self) {
        if let Some(ch) = &mut self.channel {
            *ch &= 0x0F;
        }
        if let SceneTriggerKind::ControlChange(cc) = &mut self.trigger_kind {
            *cc &= 0x7F;
        }
    }

    /// Evaluates a raw incoming MIDI message against this trigger configuration.
    ///
    /// Returns `Some(slot_idx)` (`0..16`) if enabled and the message matches the
    /// configured channel and trigger kind with a valid slot index `0..16`.
    pub fn match_incoming_midi(&self, raw_msg: &[u8]) -> Option<usize> {
        if !self.enabled || raw_msg.len() < 2 {
            return None;
        }
        let status = raw_msg[0];
        let kind = status & 0xF0;
        let ch = status & 0x0F;

        if let Some(req_ch) = self.channel {
            if (req_ch & 0x0F) != ch {
                return None;
            }
        }

        match self.trigger_kind {
            SceneTriggerKind::ProgramChange if kind == 0xC0 && raw_msg.len() >= 2 => {
                let slot = usize::from(raw_msg[1] & 0x7F);
                (slot < NUM_SCENE_SLOTS).then_some(slot)
            }
            SceneTriggerKind::ControlChange(cc) if kind == 0xB0 && raw_msg.len() >= 3 => {
                if (raw_msg[1] & 0x7F) != (cc & 0x7F) {
                    return None;
                }
                let slot = usize::from(raw_msg[2] & 0x7F);
                (slot < NUM_SCENE_SLOTS).then_some(slot)
            }
            _ => None,
        }
    }
}

/// Bounded undo/redo snapshot history with time- and gesture-based coalescing.
///
/// Designed so continuous slider/knob drags produce a single undo entry rather
/// than flooding the stack with per-frame edits, and undo/redo return `(old, new)`
/// state pairs so callers transmit only `device.diff_states(&old, &new, out)`.
#[derive(Clone, Debug)]
pub struct StateHistory<S> {
    undo_stack: VecDeque<S>,
    redo_stack: Vec<S>,
    max_len: usize,
    coalesce_window: Duration,
    last_checkpoint_at: Option<Instant>,
    gesture_active: bool,
}

impl<S> Default for StateHistory<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S> StateHistory<S> {
    /// Creates an empty history bounded to [`MAX_UNDO_HISTORY`] (64) entries with
    /// a [`DEFAULT_UNDO_COALESCE_MS`] (500 ms) coalescing window.
    pub fn new() -> Self {
        Self::with_limits(
            MAX_UNDO_HISTORY,
            Duration::from_millis(DEFAULT_UNDO_COALESCE_MS),
        )
    }

    /// Creates an empty history with explicit capacity and coalesce window.
    pub fn with_limits(max_len: usize, coalesce_window: Duration) -> Self {
        let cap = max_len.max(1);
        Self {
            undo_stack: VecDeque::with_capacity(cap),
            redo_stack: Vec::new(),
            max_len: cap,
            coalesce_window,
            last_checkpoint_at: None,
            gesture_active: false,
        }
    }

    /// Records a pre-edit snapshot, coalescing consecutive calls that arrive
    /// within the coalesce window (or during an active drag gesture) into the
    /// initial pre-gesture snapshot.
    pub fn push_undo_checkpoint(&mut self, state_before_edit: S) {
        self.push_undo_checkpoint_at(state_before_edit, Instant::now());
    }

    /// Deterministic timestamp variant of [`Self::push_undo_checkpoint`].
    pub fn push_undo_checkpoint_at(&mut self, state_before_edit: S, now: Instant) {
        self.redo_stack.clear();
        let within_window = self
            .last_checkpoint_at
            .is_some_and(|prev| now.saturating_duration_since(prev) < self.coalesce_window);
        if (self.gesture_active || within_window) && !self.undo_stack.is_empty() {
            self.last_checkpoint_at = Some(now);
            return;
        }
        if self.undo_stack.len() >= self.max_len {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(state_before_edit);
        self.last_checkpoint_at = Some(now);
    }

    /// Unconditionally records a distinct pre-edit snapshot (e.g. before Reset,
    /// Load Patch, or Scene Recall), bypassing the coalesce window.
    pub fn push_undo_checkpoint_forced(&mut self, state_before_edit: S) {
        self.redo_stack.clear();
        if self.undo_stack.len() >= self.max_len {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(state_before_edit);
        self.last_checkpoint_at = None;
        self.gesture_active = false;
    }

    /// Marks the start of a continuous drag gesture, recording the pre-drag snapshot.
    pub fn begin_gesture(&mut self, state_before_gesture: S) {
        if !self.gesture_active {
            self.push_undo_checkpoint_forced(state_before_gesture);
            self.gesture_active = true;
            self.last_checkpoint_at = Some(Instant::now());
        }
    }

    /// Marks the end of a continuous drag gesture so the next edit starts a fresh checkpoint.
    pub fn end_gesture(&mut self) {
        self.gesture_active = false;
        self.last_checkpoint_at = None;
    }

    /// Pops the previous state from the undo stack and pushes `current` onto the redo stack.
    ///
    /// Returns `Some((old_state, new_state))` so callers can transmit
    /// `device.diff_states(&old, &new, out)` and adopt `new`.
    pub fn undo(&mut self, current: &S) -> Option<(S, S)>
    where
        S: Clone,
    {
        let prev = self.undo_stack.pop_back()?;
        if self.redo_stack.len() >= self.max_len {
            self.redo_stack.remove(0);
        }
        self.redo_stack.push(current.clone());
        self.last_checkpoint_at = None;
        self.gesture_active = false;
        Some((current.clone(), prev))
    }

    /// Pops the next state from the redo stack and pushes `current` onto the undo stack.
    ///
    /// Returns `Some((old_state, new_state))` so callers can transmit
    /// `device.diff_states(&old, &new, out)` and adopt `new`.
    pub fn redo(&mut self, current: &S) -> Option<(S, S)>
    where
        S: Clone,
    {
        let next = self.redo_stack.pop()?;
        if self.undo_stack.len() >= self.max_len {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(current.clone());
        self.last_checkpoint_at = None;
        self.gesture_active = false;
        Some((current.clone(), next))
    }

    /// Returns `true` if at least one undo step is available.
    #[inline]
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    /// Returns `true` if at least one redo step is available.
    #[inline]
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Number of stored undo checkpoints.
    #[inline]
    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    /// Number of stored redo checkpoints.
    #[inline]
    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }

    /// Clears both undo and redo stacks.
    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.last_checkpoint_at = None;
        self.gesture_active = false;
    }
}

/// Two-slot A/B state comparison buffer.
///
/// The host's live `device_state` always holds the currently active slot (A when
/// `active_is_b == false`, B when `active_is_b == true`), while `slot_b` stores
/// the inactive partner slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AbBuffer<S> {
    /// Stored inactive partner state (`None` until first `copy_a_to_b` or `toggle_ab`).
    pub slot_b: Option<S>,
    /// `false` when editing slot A, `true` when editing slot B.
    pub active_is_b: bool,
}

impl<S> Default for AbBuffer<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S> AbBuffer<S> {
    /// Creates an empty A/B buffer starting on slot A.
    pub const fn new() -> Self {
        Self {
            slot_b: None,
            active_is_b: false,
        }
    }

    /// Copies slot A's state into slot B.
    ///
    /// - When currently on A (`!active_is_b`), snapshots `current` into `slot_b`
    ///   and returns `None` (no hardware change needed).
    /// - When currently on B (`active_is_b`), copies the stored A state over active B
    ///   and returns `Some((old_b, new_b_from_a))` so callers can transmit `diff_states`.
    pub fn copy_a_to_b(&mut self, current: &S) -> Option<(S, S)>
    where
        S: Clone,
    {
        if !self.active_is_b {
            self.slot_b = Some(current.clone());
            None
        } else {
            let saved_a = self.slot_b.clone()?;
            Some((current.clone(), saved_a))
        }
    }

    /// Toggles between slot A and slot B, swapping `current` with the inactive slot.
    ///
    /// If `slot_b` was not yet populated, seeds it from `current` so the user can
    /// immediately tweak slot B without losing A. Returns `(old_state, new_state)`
    /// for `device.diff_states(&old, &new, out)`.
    pub fn toggle_ab(&mut self, current: &S) -> (S, S)
    where
        S: Clone,
    {
        let next = self
            .slot_b
            .replace(current.clone())
            .unwrap_or_else(|| current.clone());
        self.active_is_b = !self.active_is_b;
        (current.clone(), next)
    }

    /// Resets the A/B buffer back to slot A with an empty partner slot.
    pub fn clear(&mut self) {
        self.slot_b = None;
        self.active_is_b = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HostPersistedState, MidiAction, MidiLearnEngine, OutboundPacket, OutboundQueue, SynthDevice};

    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    struct TestState {
        vals: [u8; 4],
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
    enum TestParam {
        P(usize),
    }

    struct TestDevice;

    impl SynthDevice for TestDevice {
        type State = TestState;
        type ParamId = TestParam;
        type EditCmd = ();

        fn name(&self) -> &'static str {
            "TestSynth"
        }
        fn clap_id(&self) -> &'static str {
            "com.example.testsynth"
        }
        fn vendor(&self) -> &'static str {
            "Example"
        }
        fn apply_edit(&self, _: &mut Self::State, _: (), _: &mut OutboundQueue) {}
        fn get_param_norm(&self, state: &Self::State, id: &Self::ParamId) -> Option<f32> {
            let TestParam::P(idx) = *id;
            Some(f32::from(state.vals[idx]) / 127.0)
        }
        fn set_param_norm(
            &self,
            state: &mut Self::State,
            id: &Self::ParamId,
            norm: f32,
            out: &mut OutboundQueue,
        ) {
            let TestParam::P(idx) = *id;
            let v = (norm.clamp(0.0, 1.0) * 127.0).round() as u8;
            state.vals[idx] = v;
            out.push(OutboundPacket::sysex(
                0,
                &[0xF0, 0x41, 0x10, idx as u8, v, 0xF7],
                Some([0, 0, 0, idx as u8]),
            ));
        }
        fn context_bank(&self, _: &Self::State, _: u8) -> [Option<Self::ParamId>; 8] {
            [const { None }; 8]
        }
        fn reset_messages(&self, _: &Self::State, _: &mut OutboundQueue) {}
        fn sync_diff(&self, state: &Self::State, out: &mut OutboundQueue) {
            self.diff_states(&TestState::default(), state, out);
        }
        fn diff_states(&self, from: &Self::State, to: &Self::State, out: &mut OutboundQueue) {
            for i in 0..4 {
                if to.vals[i] != from.vals[i] {
                    out.push(OutboundPacket::sysex(
                        0,
                        &[0xF0, 0x41, 0x10, i as u8, to.vals[i], 0xF7],
                        Some([0, 0, 0, i as u8]),
                    ));
                }
            }
        }
    }

    #[test]
    fn state_history_bounds_and_coalescing_window() {
        let mut hist = StateHistory::with_limits(64, Duration::from_millis(500));
        let t0 = Instant::now();

        // Rapid slider drags within 500 ms coalesce into ONE undo entry (holding pre-drag state 0)
        for i in 0u8..25 {
            hist.push_undo_checkpoint_at(
                TestState { vals: [i, 0, 0, 0] },
                t0 + Duration::from_millis(u64::from(i) * 15),
            );
        }
        assert_eq!(hist.undo_len(), 1);

        let cur = TestState {
            vals: [25, 0, 0, 0],
        };
        let (old, new) = hist.undo(&cur).unwrap();
        assert_eq!(old.vals[0], 25);
        assert_eq!(new.vals[0], 0);
        assert!(!hist.can_undo());
        assert!(hist.can_redo());

        let (old_r, new_r) = hist.redo(&new).unwrap();
        assert_eq!(old_r.vals[0], 0);
        assert_eq!(new_r.vals[0], 25);

        // Enforce 64-entry upper bound
        hist.clear();
        for i in 0u8..100 {
            hist.push_undo_checkpoint_forced(TestState { vals: [i, 0, 0, 0] });
        }
        assert_eq!(hist.undo_len(), MAX_UNDO_HISTORY);
        // Oldest retained entry should be 100 - 64 = 36
        let mut s = TestState {
            vals: [100, 0, 0, 0],
        };
        while let Some((_, prev)) = hist.undo(&s) {
            s = prev;
        }
        assert_eq!(s.vals[0], 36);
    }

    #[test]
    fn ab_buffer_toggle_emits_only_delta_packets() {
        let dev = TestDevice;
        let mut ab = AbBuffer::new();
        let mut state = TestState {
            vals: [10, 20, 30, 40],
        };

        // Copy A -> B while on A
        assert!(ab.copy_a_to_b(&state).is_none());
        // Edit A: change only param 2 from 30 to 99
        state.vals[2] = 99;

        // Toggle A -> B: should emit ONLY param 2 returning to 30
        let (old, new) = ab.toggle_ab(&state);
        assert!(ab.active_is_b);
        let mut q = OutboundQueue::new(0);
        dev.diff_states(&old, &new, &mut q);
        let pkts = q.drain_all_ordered();
        assert_eq!(pkts.len(), 1);
        assert_eq!(pkts[0].as_slice(), &[0xF0, 0x41, 0x10, 2, 30, 0xF7]);
        state = new;
        assert_eq!(state.vals, [10, 20, 30, 40]);

        // Toggle B -> A: should emit ONLY param 2 returning to 99
        let (old2, new2) = ab.toggle_ab(&state);
        assert!(!ab.active_is_b);
        dev.diff_states(&old2, &new2, &mut q);
        let pkts2 = q.drain_all_ordered();
        assert_eq!(pkts2.len(), 1);
        assert_eq!(pkts2[0].as_slice(), &[0xF0, 0x41, 0x10, 2, 99, 0xF7]);
    }

    #[test]
    fn diffed_scene_recall_and_midi_program_change_trigger() {
        let dev = TestDevice;
        let mut persisted = HostPersistedState::for_device(
            &dev,
            TestState {
                vals: [10, 20, 30, 40],
            },
        );
        // Capture Scene 0 with [10, 20, 30, 40]
        persisted.capture_scene(0, Some("Verse".to_string()));
        // Modify only param 1 and capture Scene 1 with [10, 88, 30, 40]
        persisted.device_state.vals[1] = 88;
        persisted.capture_scene(1, Some("Chorus".to_string()));

        // Direct diffed scene recall back to Scene 0 emits only param 1 -> 20
        let mut q = OutboundQueue::new(0);
        let old = persisted.recall_scene(&dev, 0, &mut q).unwrap();
        assert_eq!(old.vals[1], 88);
        assert_eq!(persisted.device_state.vals, [10, 20, 30, 40]);
        assert_eq!(persisted.active_scene, Some(0));
        let pkts = q.drain_all_ordered();
        assert_eq!(pkts.len(), 1);
        assert_eq!(pkts[0].as_slice(), &[0xF0, 0x41, 0x10, 1, 20, 0xF7]);

        // Enable MIDI Program Change scene triggering on Channel 2 (0-indexed 1)
        persisted.scene_trigger = SceneTriggerConfig {
            enabled: true,
            channel: Some(1),
            trigger_kind: SceneTriggerKind::ProgramChange,
        };
        let mut learn = MidiLearnEngine::<TestParam>::default();

        // Wrong channel (Ch 1 = 0xC0) passes through
        let act_wrong_ch = learn.handle_incoming_midi_with_scenes(
            &dev,
            &mut persisted,
            0,
            &[0xC0, 1],
            &mut q,
        );
        assert_eq!(act_wrong_ch, MidiAction::PassThrough);
        assert_eq!(persisted.active_scene, Some(0));

        // Matching channel (Ch 2 = 0xC1) PC 1 recalls Scene 1 via diff_states and consumes
        let act_ok = learn.handle_incoming_midi_with_scenes(
            &dev,
            &mut persisted,
            0,
            &[0xC1, 1],
            &mut q,
        );
        assert_eq!(act_ok, MidiAction::Consumed);
        assert_eq!(persisted.active_scene, Some(1));
        assert_eq!(persisted.device_state.vals, [10, 88, 30, 40]);
        let trig_pkts = q.drain_all_ordered();
        assert_eq!(trig_pkts.len(), 1);
        assert_eq!(trig_pkts[0].as_slice(), &[0xF0, 0x41, 0x10, 1, 88, 0xF7]);

        // Dirty parameter check on TestDevice
        assert!(dev.is_param_dirty(&persisted.device_state, &TestParam::P(1)));
        assert!(!dev.is_param_dirty(&TestState::default(), &TestParam::P(1)));
    }
}
