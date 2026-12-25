//! Reusable Vital-style MIDI CC Learn, software soft takeover (pot pickup),
//! and 8-knob Context Bank engine.

use std::collections::HashMap;
use std::hash::Hash;

use serde::{Deserialize, Serialize};

use crate::{HostPersistedState, OutboundQueue, SynthDevice};

/// Default 8-knob Context Bank CC numbers (Launchkey Mini MK3 Custom Pot Mode).
pub const DEFAULT_CONTEXT_BANK_CCS: [u8; 8] = [21, 22, 23, 24, 25, 26, 27, 28];

/// Pickup tolerance in 7-bit MIDI steps (`±2` steps around target normalized value).
pub const SOFT_TAKEOVER_TOLERANCE_STEPS: i16 = 2;

/// MIDI CC binding key matching either a specific channel (`Some(0..=15)`) or omni (`None`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MidiBindingKey {
    /// `None` = omni (any MIDI channel); `Some(ch)` = 0-indexed channel `0..=15`.
    pub channel: Option<u8>,
    /// 7-bit MIDI Control Change number (`0..=127`).
    pub cc: u8,
}

impl MidiBindingKey {
    /// Creates a channel-specific CC binding key (`channel` masked to `0..=15`).
    #[inline]
    pub const fn channel_cc(channel: u8, cc: u8) -> Self {
        Self {
            channel: Some(channel & 0x0F),
            cc: cc & 0x7F,
        }
    }

    /// Creates an omni CC binding key (matches any channel).
    #[inline]
    pub const fn omni_cc(cc: u8) -> Self {
        Self {
            channel: None,
            cc: cc & 0x7F,
        }
    }
}

/// Single persisted MIDI CC -> Parameter binding entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MidiBindingEntry<P> {
    pub key: MidiBindingKey,
    pub param: P,
}

fn default_true() -> bool {
    true
}

fn default_context_bank_ccs() -> [u8; 8] {
    DEFAULT_CONTEXT_BANK_CCS
}

/// Serde-serializable MIDI Learn mapping table and Context Bank configuration.
///
/// Persisted inside [`crate::HostPersistedState`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(bound(serialize = "P: Serialize", deserialize = "P: Deserialize<'de>"))]
pub struct MidiMappingTable<P> {
    /// Explicit per-parameter learned bindings (take precedence over Context Bank).
    #[serde(default = "Vec::new")]
    pub bindings: Vec<MidiBindingEntry<P>>,
    /// Enables/disables the dynamic 8-knob Context Bank.
    #[serde(default = "default_true")]
    pub context_bank_enabled: bool,
    /// CC numbers assigned to Context Bank slots 1..=8 (defaults to 21..=28).
    #[serde(default = "default_context_bank_ccs")]
    pub context_bank_ccs: [u8; 8],
    /// Optional channel restriction for the Context Bank (`None` = omni).
    #[serde(default)]
    pub context_bank_channel: Option<u8>,
}

impl<P> Default for MidiMappingTable<P> {
    fn default() -> Self {
        Self {
            bindings: Vec::new(),
            context_bank_enabled: true,
            context_bank_ccs: DEFAULT_CONTEXT_BANK_CCS,
            context_bank_channel: None,
        }
    }
}

impl<P: Clone + Eq> MidiMappingTable<P> {
    /// Binds `key` to `param`, replacing any previous mapping for `key` or `param`.
    pub fn bind(&mut self, key: MidiBindingKey, param: P) {
        self.bindings
            .retain(|entry| entry.key != key && entry.param != param);
        self.bindings.push(MidiBindingEntry { key, param });
    }

    /// Removes any explicit binding for `param`. Returns `true` if a binding existed.
    pub fn clear_param(&mut self, param: &P) -> bool {
        let before = self.bindings.len();
        self.bindings.retain(|entry| &entry.param != param);
        self.bindings.len() != before
    }

    /// Removes any explicit binding for `key`. Returns `true` if a binding existed.
    pub fn clear_key(&mut self, key: MidiBindingKey) -> bool {
        let before = self.bindings.len();
        self.bindings.retain(|entry| entry.key != key);
        self.bindings.len() != before
    }

    /// Looks up an explicit binding for `(channel, cc)`, preferring channel-specific
    /// matches over omni (`channel: None`) bindings.
    pub fn find_by_cc(&self, channel: u8, cc: u8) -> Option<(MidiBindingKey, &P)> {
        let ch = channel & 0x0F;
        let cc7 = cc & 0x7F;
        if let Some(entry) = self
            .bindings
            .iter()
            .find(|e| e.key.channel == Some(ch) && e.key.cc == cc7)
        {
            return Some((entry.key, &entry.param));
        }
        self.bindings
            .iter()
            .find(|e| e.key.channel.is_none() && e.key.cc == cc7)
            .map(|e| (e.key, &e.param))
    }

    /// Returns the explicit binding key for `param`, if any.
    pub fn find_by_param(&self, param: &P) -> Option<MidiBindingKey> {
        self.bindings
            .iter()
            .find(|e| &e.param == param)
            .map(|e| e.key)
    }

    /// Returns the 0-indexed Context Bank slot (`0..8`) matching `(channel, cc)`
    /// if the Context Bank is enabled.
    pub fn context_bank_slot_for_cc(&self, channel: u8, cc: u8) -> Option<usize> {
        if !self.context_bank_enabled {
            return None;
        }
        if let Some(req_ch) = self.context_bank_channel {
            if (req_ch & 0x0F) != (channel & 0x0F) {
                return None;
            }
        }
        let cc7 = cc & 0x7F;
        self.context_bank_ccs.iter().position(|&c| c == cc7)
    }
}

/// Runtime soft-takeover (pot pickup) state for a single CC binding or bank slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TakeoverState {
    pub latched: bool,
    pub last_cc_value: Option<u8>,
}

impl TakeoverState {
    /// Resets takeover to unlatched with unknown knob position.
    #[inline]
    pub fn unlatch(&mut self) {
        self.latched = false;
        self.last_cc_value = None;
    }

    /// Evaluates an incoming 7-bit CC value against `current_norm` (`0.0..=1.0`).
    ///
    /// Returns `true` if the value should be applied to the target parameter
    /// (already latched, within ±2 MIDI steps of `current_norm`, or crossed it).
    pub fn evaluate(&mut self, cc_val: u8, current_norm: f32) -> bool {
        if !current_norm.is_finite() {
            return false;
        }
        let target_step = (current_norm.clamp(0.0, 1.0) * 127.0).round() as i16;
        let cur_step = i16::from(cc_val & 0x7F);

        if self.latched {
            self.last_cc_value = Some(cc_val & 0x7F);
            return true;
        }

        let within_tolerance = (cur_step - target_step).abs() <= SOFT_TAKEOVER_TOLERANCE_STEPS;
        let crossed = self.last_cc_value.is_some_and(|prev| {
            let prev_step = i16::from(prev);
            (prev_step < target_step && cur_step >= target_step)
                || (prev_step > target_step && cur_step <= target_step)
        });

        self.last_cc_value = Some(cc_val & 0x7F);
        if within_tolerance || crossed {
            self.latched = true;
            true
        } else {
            false
        }
    }
}

/// Disposition returned by [`MidiLearnEngine::handle_incoming_midi`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MidiAction {
    /// Message was consumed by MIDI Learn or mapped control routing and must
    /// NOT be forwarded raw to the hardware synth.
    Consumed,
    /// Message was not mapped and should be passed through to hardware (notes,
    /// pitch bend, mod wheel, sustain CC#64, unmapped CCs, etc.).
    PassThrough,
}

/// UI display summary describing how a parameter is currently MIDI-bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingBadge {
    /// Currently armed for MIDI Learn.
    Learning,
    /// Explicitly learned CC binding.
    Explicit { cc: u8, latched: bool },
    /// Dynamically targeted by an enabled Context Bank slot (`slot` is 1..=8).
    ContextBank { slot: u8, cc: u8, latched: bool },
}

/// Runtime MIDI CC Learn, soft-takeover, and 8-knob Context Bank engine.
#[derive(Clone, Debug)]
pub struct MidiLearnEngine<P: Clone + Eq + Hash> {
    /// Persisted explicit mappings and Context Bank configuration.
    pub table: MidiMappingTable<P>,
    armed_param: Option<P>,
    explicit_takeover: HashMap<MidiBindingKey, TakeoverState>,
    bank_takeover: [TakeoverState; 8],
    rt_fixed_capacity: bool,
}

impl<P: Clone + Eq + Hash> Default for MidiLearnEngine<P> {
    fn default() -> Self {
        Self::new(MidiMappingTable::default())
    }
}

impl<P: Clone + Eq + Hash> MidiLearnEngine<P> {
    /// Creates a new learn engine initialized with `table`.
    pub fn new(table: MidiMappingTable<P>) -> Self {
        Self {
            table,
            armed_param: None,
            explicit_takeover: HashMap::new(),
            bank_takeover: [TakeoverState::default(); 8],
            rt_fixed_capacity: false,
        }
    }

    /// Enables fixed-capacity non-allocating mode for RT audio callbacks after preallocating.
    pub fn enable_rt_fixed_capacity(&mut self, capacity: usize) {
        self.preallocate(capacity);
        self.rt_fixed_capacity = true;
    }

    /// Pre-allocates binding and takeover storage so real-time audio callbacks
    /// can look up, update, or learn CC bindings without heap allocation.
    pub fn preallocate(&mut self, capacity: usize) {
        if self.table.bindings.capacity() < capacity {
            self.table
                .bindings
                .reserve(capacity - self.table.bindings.len());
        }
        if self.explicit_takeover.capacity() < capacity {
            self.explicit_takeover
                .reserve(capacity - self.explicit_takeover.len());
        }
        for entry in &self.table.bindings {
            self.explicit_takeover.entry(entry.key).or_default();
        }
    }

    /// Resolves which parameter `(channel, cc)` currently controls (explicit
    /// binding first, then enabled Context Bank slot) without mutating state.
    pub fn resolve_cc_target<D>(
        &self,
        device: &D,
        state: &D::State,
        active_tab_id: u8,
        channel: u8,
        cc: u8,
    ) -> Option<P>
    where
        D: SynthDevice<ParamId = P>,
    {
        if let Some((_, param)) = self.table.find_by_cc(channel, cc) {
            return Some(param.clone());
        }
        if let Some(slot_idx) = self.table.context_bank_slot_for_cc(channel, cc) {
            let bank = device.context_bank(state, active_tab_id);
            return bank[slot_idx].clone();
        }
        None
    }

    /// Replaces the mapping table (e.g. after loading a saved patch) and unlatches all bindings.
    pub fn replace_table(&mut self, table: MidiMappingTable<P>) {
        self.table = table;
        self.armed_param = None;
        self.explicit_takeover
            .retain(|k, _| self.table.bindings.iter().any(|e| &e.key == k));
        self.unlatch_all();
    }

    /// Arms MIDI Learn for `param`. The next incoming CC message will bind to `param`.
    pub fn arm_learn(&mut self, param: P) {
        self.armed_param = Some(param);
    }

    /// Cancels any active MIDI Learn arming.
    pub fn cancel_learn(&mut self) {
        self.armed_param = None;
    }

    /// Returns the parameter currently armed for MIDI Learn, if any.
    #[inline]
    pub fn armed_param(&self) -> Option<&P> {
        self.armed_param.as_ref()
    }

    /// Returns `true` if MIDI Learn is currently armed.
    #[inline]
    pub fn is_armed(&self) -> bool {
        self.armed_param.is_some()
    }

    /// Removes any explicit mapping for `param` and clears its takeover state.
    pub fn clear_param(&mut self, param: &P) -> bool {
        if let Some(key) = self.table.find_by_param(param) {
            self.explicit_takeover.remove(&key);
        }
        self.table.clear_param(param)
    }

    /// Unlatches all explicit bindings and all 8 Context Bank slots.
    pub fn unlatch_all(&mut self) {
        for ts in self.explicit_takeover.values_mut() {
            ts.unlatch();
        }
        self.unlatch_context_bank();
    }

    /// Unlatches all 8 Context Bank slots (call on part, EFX algorithm, or UI tab switch).
    pub fn unlatch_context_bank(&mut self) {
        for ts in &mut self.bank_takeover {
            ts.unlatch();
        }
    }

    /// Unlatches any explicit binding for `param` (e.g. after a mouse drag in the UI).
    pub fn unlatch_param(&mut self, param: &P) {
        if let Some(key) = self.table.find_by_param(param) {
            if let Some(ts) = self.explicit_takeover.get_mut(&key) {
                ts.unlatch();
            }
        }
    }

    /// Unlatches both any explicit binding AND any active Context Bank slot
    /// currently targeting `param` (use on mouse drags and DAW macro edits).
    pub fn unlatch_param_in_context<D>(
        &mut self,
        device: &D,
        state: &D::State,
        active_tab_id: u8,
        param: &P,
    ) where
        D: SynthDevice<ParamId = P>,
    {
        self.unlatch_param(param);
        let bank = device.context_bank(state, active_tab_id);
        for (slot_idx, slot) in bank.iter().enumerate() {
            if slot.as_ref() == Some(param) {
                self.bank_takeover[slot_idx].unlatch();
            }
        }
    }

    /// Returns the latched flags for all 8 Context Bank slots.
    pub fn bank_latched_flags(&self) -> [bool; 8] {
        std::array::from_fn(|i| self.bank_takeover[i].latched)
    }

    /// Mirrors Context Bank latch flags from another thread (e.g. CLAP RT -> GUI badges).
    pub fn set_bank_latched_flags(&mut self, flags: [bool; 8]) {
        for (slot, latched) in self.bank_takeover.iter_mut().zip(flags) {
            slot.latched = latched;
        }
    }

    /// Mirrors the latched flag of an explicit binding from another thread (CLAP RT -> GUI).
    pub fn set_explicit_latched(&mut self, param: &P, latched: bool) {
        if let Some(key) = self.table.find_by_param(param) {
            self.explicit_takeover.entry(key).or_default().latched = latched;
        }
    }

    /// Returns the runtime takeover state for an explicit binding key.
    pub fn explicit_takeover_state(&self, key: &MidiBindingKey) -> TakeoverState {
        self.explicit_takeover.get(key).copied().unwrap_or_default()
    }

    /// Returns the runtime takeover state for a 0-indexed Context Bank slot (`0..8`).
    pub fn context_bank_takeover_state(&self, slot: usize) -> TakeoverState {
        self.bank_takeover.get(slot).copied().unwrap_or_default()
    }

    /// Computes the UI badge (Learning, Explicit CC, or Context Bank slot + latch state)
    /// for `param` given the current device state and active tab.
    pub fn badge_for_param<D>(
        &self,
        device: &D,
        state: &D::State,
        active_tab_id: u8,
        param: &P,
    ) -> Option<BindingBadge>
    where
        D: SynthDevice<ParamId = P>,
    {
        if self.armed_param.as_ref() == Some(param) {
            return Some(BindingBadge::Learning);
        }

        if let Some(key) = self.table.find_by_param(param) {
            let latched = self.explicit_takeover_state(&key).latched;
            return Some(BindingBadge::Explicit {
                cc: key.cc,
                latched,
            });
        }

        if self.table.context_bank_enabled {
            let bank = device.context_bank(state, active_tab_id);
            if let Some(slot_idx) = bank.iter().position(|slot| slot.as_ref() == Some(param)) {
                let cc = self.table.context_bank_ccs[slot_idx];
                // Hide Context Bank badge if an explicit mapping shadows this CC
                let bank_ch = self.table.context_bank_channel;
                let shadowed = self.table.bindings.iter().any(|e| {
                    e.key.cc == cc
                        && (e.key.channel.is_none()
                            || bank_ch.is_none()
                            || e.key.channel == bank_ch)
                });
                if shadowed {
                    return None;
                }
                let latched = self.bank_takeover[slot_idx].latched;
                return Some(BindingBadge::ContextBank {
                    slot: (slot_idx as u8) + 1,
                    cc,
                    latched,
                });
            }
        }

        None
    }

    /// Variant of [`Self::handle_incoming_midi_with_scenes`] that also returns
    /// `Some(recalled_slot)` whenever a MIDI scene trigger recalled a scene slot
    /// (even if that slot was already the active scene).
    pub fn handle_incoming_midi_with_scenes_ex<D>(
        &mut self,
        device: &D,
        persisted: &mut HostPersistedState<D>,
        active_tab_id: u8,
        raw_msg: &[u8],
        out: &mut OutboundQueue,
    ) -> (MidiAction, Option<u8>)
    where
        D: SynthDevice<ParamId = P>,
    {
        if !self.is_armed() {
            if let Some(slot) = persisted.scene_trigger.match_incoming_midi(raw_msg) {
                if persisted.recall_scene(device, slot as u8, out).is_some() {
                    self.unlatch_all();
                    return (MidiAction::Consumed, Some(slot as u8));
                }
            }
        }
        let action = self.handle_incoming_midi(
            device,
            &mut persisted.device_state,
            active_tab_id,
            raw_msg,
            out,
        );
        (action, None)
    }

    /// Processes a raw incoming MIDI message with optional scene-trigger recall
    /// via `persisted.scene_trigger` before delegating to [`Self::handle_incoming_midi`].
    ///
    /// When `persisted.scene_trigger` is enabled, MIDI Learn is not armed, and
    /// `raw_msg` matches a populated scene slot (`0..16`), recalls that scene via
    /// [`SynthDevice::diff_states`], unlatches soft takeover, and returns
    /// [`MidiAction::Consumed`].
    pub fn handle_incoming_midi_with_scenes<D>(
        &mut self,
        device: &D,
        persisted: &mut HostPersistedState<D>,
        active_tab_id: u8,
        raw_msg: &[u8],
        out: &mut OutboundQueue,
    ) -> MidiAction
    where
        D: SynthDevice<ParamId = P>,
    {
        self.handle_incoming_midi_with_scenes_ex(device, persisted, active_tab_id, raw_msg, out)
            .0
    }

    /// Processes a raw incoming MIDI message:
    /// - If MIDI Learn is armed and `raw_msg` is a 3-byte CC (`0xB0..=0xBF`),
    ///   binds `(Some(channel), cc)` to the armed parameter, clears armed state,
    ///   and returns [`MidiAction::Consumed`].
    /// - If `raw_msg` is a CC matching an explicit mapping, applies soft takeover,
    ///   calls `device.set_param_norm(...)`, and returns [`MidiAction::Consumed`].
    /// - Otherwise if `raw_msg` matches an enabled Context Bank CC whose active
    ///   slot resolves to `Some(param_id)`, applies soft takeover, calls
    ///   `device.set_param_norm(...)`, and returns [`MidiAction::Consumed`].
    /// - Otherwise returns [`MidiAction::PassThrough`].
    pub fn handle_incoming_midi<D>(
        &mut self,
        device: &D,
        state: &mut D::State,
        active_tab_id: u8,
        raw_msg: &[u8],
        out: &mut OutboundQueue,
    ) -> MidiAction
    where
        D: SynthDevice<ParamId = P>,
    {
        // Only 3-byte Control Change messages (0xB0..=0xBF) participate in CC Learn / Context Bank.
        if raw_msg.len() != 3 || (raw_msg[0] & 0xF0) != 0xB0 {
            return MidiAction::PassThrough;
        }

        let channel = raw_msg[0] & 0x0F;
        let cc = raw_msg[1] & 0x7F;
        let cc_val = raw_msg[2] & 0x7F;

        // Never capture or swallow MIDI Channel Mode Messages (CC#120 All Sound Off,
        // CC#121 Reset All Controllers, CC#122 Local Control, CC#123..127 All Notes Off).
        if cc >= 120 {
            return MidiAction::PassThrough;
        }

        // 1. Armed MIDI Learn captures the next incoming CC.
        if let Some(target_param) = self.armed_param.take() {
            let key = MidiBindingKey::channel_cc(channel, cc);
            let replaces_existing = self
                .table
                .bindings
                .iter()
                .any(|e| e.key == key || e.param == target_param);
            if self.rt_fixed_capacity && !replaces_existing {
                let has_vec_room = self.table.bindings.len() < self.table.bindings.capacity();
                let has_map_room = self.explicit_takeover.contains_key(&key)
                    || self.explicit_takeover.len() < self.explicit_takeover.capacity();
                if !has_vec_room || !has_map_room {
                    return MidiAction::Consumed;
                }
            }
            if let Some(old_key) = self.table.find_by_param(&target_param) {
                if old_key != key {
                    self.explicit_takeover.remove(&old_key);
                }
            }
            self.table.bind(key, target_param);
            // Start unlatched with current knob position recorded so learning never jumps.
            if let Some(ts) = self.explicit_takeover.get_mut(&key) {
                *ts = TakeoverState {
                    latched: false,
                    last_cc_value: Some(cc_val),
                };
            } else if !self.rt_fixed_capacity
                || self.explicit_takeover.len() < self.explicit_takeover.capacity()
            {
                self.explicit_takeover.insert(
                    key,
                    TakeoverState {
                        latched: false,
                        last_cc_value: Some(cc_val),
                    },
                );
            }
            return MidiAction::Consumed;
        }

        // 2. Explicit per-parameter learned bindings take precedence over Context Bank.
        if let Some((key, param)) = self.table.find_by_cc(channel, cc) {
            let param = param.clone();
            let current_norm = device.get_param_norm(state, &param).unwrap_or(0.0);
            if let Some(ts) = self.explicit_takeover.get_mut(&key) {
                if ts.evaluate(cc_val, current_norm) {
                    device.set_param_norm(state, &param, f32::from(cc_val) / 127.0, out);
                }
            } else if !self.rt_fixed_capacity
                || self.explicit_takeover.len() < self.explicit_takeover.capacity()
            {
                let ts = self.explicit_takeover.entry(key).or_default();
                if ts.evaluate(cc_val, current_norm) {
                    device.set_param_norm(state, &param, f32::from(cc_val) / 127.0, out);
                }
            } else {
                let mut fallback = TakeoverState::default();
                if fallback.evaluate(cc_val, current_norm) {
                    device.set_param_norm(state, &param, f32::from(cc_val) / 127.0, out);
                }
            }
            return MidiAction::Consumed;
        }

        // 3. Dynamic 8-knob Context Bank.
        if let Some(slot_idx) = self.table.context_bank_slot_for_cc(channel, cc) {
            let bank = device.context_bank(state, active_tab_id);
            if let Some(param) = bank[slot_idx].clone() {
                let current_norm = device.get_param_norm(state, &param).unwrap_or(0.0);
                if self.bank_takeover[slot_idx].evaluate(cc_val, current_norm) {
                    device.set_param_norm(state, &param, f32::from(cc_val) / 127.0, out);
                }
                return MidiAction::Consumed;
            }
        }

        MidiAction::PassThrough
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OutboundPacket;

    #[derive(Clone, Debug)]
    struct TestSynth;

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct TestState {
        cutoff: u8,
        reso: u8,
        efx_p1: u8,
    }

    impl Default for TestState {
        fn default() -> Self {
            Self {
                cutoff: 64,
                reso: 64,
                efx_p1: 64,
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
    enum TestParam {
        Cutoff,
        Reso,
        EfxP1,
    }

    #[derive(Clone, Debug)]
    enum TestCmd {}

    impl SynthDevice for TestSynth {
        type State = TestState;
        type ParamId = TestParam;
        type EditCmd = TestCmd;

        fn name(&self) -> &'static str {
            "TestSynth"
        }
        fn clap_id(&self) -> &'static str {
            "com.example.testsynth"
        }
        fn vendor(&self) -> &'static str {
            "Example"
        }
        fn apply_edit(&self, _: &mut Self::State, _: Self::EditCmd, _: &mut OutboundQueue) {}

        fn get_param_norm(&self, state: &Self::State, id: &Self::ParamId) -> Option<f32> {
            let v = match id {
                TestParam::Cutoff => state.cutoff,
                TestParam::Reso => state.reso,
                TestParam::EfxP1 => state.efx_p1,
            };
            Some(f32::from(v) / 127.0)
        }

        fn set_param_norm(
            &self,
            state: &mut Self::State,
            id: &Self::ParamId,
            norm: f32,
            out: &mut OutboundQueue,
        ) {
            let raw = (norm.clamp(0.0, 1.0) * 127.0).round() as u8;
            let lsb = match id {
                TestParam::Cutoff => {
                    state.cutoff = raw;
                    0x32
                }
                TestParam::Reso => {
                    state.reso = raw;
                    0x33
                }
                TestParam::EfxP1 => {
                    state.efx_p1 = raw;
                    0x03
                }
            };
            out.push(OutboundPacket::sysex(
                0,
                &[
                    0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x11, lsb, raw, 0x00, 0xF7,
                ],
                Some([0, 0x40, 0x11, lsb]),
            ));
        }

        fn context_bank(&self, _state: &Self::State, tab_id: u8) -> [Option<Self::ParamId>; 8] {
            match tab_id {
                0 => [
                    Some(TestParam::Cutoff),
                    Some(TestParam::Reso),
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                ],
                1 => [
                    Some(TestParam::EfxP1),
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                ],
                _ => [None; 8],
            }
        }

        fn reset_messages(&self, _: &Self::State, _: &mut OutboundQueue) {}
        fn sync_diff(&self, _: &Self::State, _: &mut OutboundQueue) {}
    }

    #[test]
    fn learn_arm_cancel_and_bind() {
        let mut engine = MidiLearnEngine::<TestParam>::default();
        let mut state = TestState::default();
        let mut out = OutboundQueue::default();

        // Arm and cancel before any CC arrives
        engine.arm_learn(TestParam::Cutoff);
        assert_eq!(engine.armed_param(), Some(&TestParam::Cutoff));
        engine.cancel_learn();
        assert!(!engine.is_armed());
        assert_eq!(
            engine.handle_incoming_midi(&TestSynth, &mut state, 0, &[0xB0, 74, 100], &mut out),
            MidiAction::PassThrough
        );

        // Arm and bind CC 74 on ch 0 to Cutoff
        engine.arm_learn(TestParam::Cutoff);
        assert_eq!(
            engine.handle_incoming_midi(&TestSynth, &mut state, 0, &[0xB0, 74, 10], &mut out),
            MidiAction::Consumed
        );
        assert!(!engine.is_armed());
        assert_eq!(
            engine.table.find_by_param(&TestParam::Cutoff),
            Some(MidiBindingKey::channel_cc(0, 74))
        );
        // Learning itself must not jump Cutoff from 64 to 10
        assert_eq!(state.cutoff, 64);
        assert!(out.is_empty());
    }

    #[test]
    fn explicit_mapping_takes_precedence_over_context_bank() {
        let mut engine = MidiLearnEngine::<TestParam>::default();
        let mut state = TestState {
            cutoff: 64,
            reso: 64,
            efx_p1: 64,
        };
        let mut out = OutboundQueue::default();

        // Explicitly bind CC 21 (Context Bank slot 1) to EfxP1
        engine
            .table
            .bind(MidiBindingKey::channel_cc(0, 21), TestParam::EfxP1);

        // On tab 0, Context Bank slot 0 would normally target Cutoff, but explicit binding wins!
        // Send CC 21 = 64 (within ±2 of EfxP1=64 -> latches immediately)
        assert_eq!(
            engine.handle_incoming_midi(&TestSynth, &mut state, 0, &[0xB0, 21, 65], &mut out),
            MidiAction::Consumed
        );
        assert_eq!(state.efx_p1, 65);
        assert_eq!(state.cutoff, 64);
    }

    #[test]
    fn soft_takeover_pickup_crossing_and_unlatch() {
        let mut engine = MidiLearnEngine::<TestParam>::default();
        let mut state = TestState {
            cutoff: 64,
            reso: 100,
            efx_p1: 20,
        };
        let mut out = OutboundQueue::default();

        // Tab 0 slot 0 (CC 21) -> Cutoff (64). Knob starts far away at 10 -> ignored, still Consumed
        assert_eq!(
            engine.handle_incoming_midi(&TestSynth, &mut state, 0, &[0xB0, 21, 10], &mut out),
            MidiAction::Consumed
        );
        assert_eq!(state.cutoff, 64);
        assert!(!engine.context_bank_takeover_state(0).latched);
        assert!(out.is_empty());

        // Move closer to 50 -> still > 2 steps away and hasn't crossed -> ignored
        assert_eq!(
            engine.handle_incoming_midi(&TestSynth, &mut state, 0, &[0xB0, 21, 50], &mut out),
            MidiAction::Consumed
        );
        assert_eq!(state.cutoff, 64);
        assert!(!engine.context_bank_takeover_state(0).latched);

        // Cross target 64 (50 -> 70) -> latches and updates parameter!
        assert_eq!(
            engine.handle_incoming_midi(&TestSynth, &mut state, 0, &[0xB0, 21, 70], &mut out),
            MidiAction::Consumed
        );
        assert_eq!(state.cutoff, 70);
        assert!(engine.context_bank_takeover_state(0).latched);
        assert_eq!(out.sysex_len(), 1);

        // Switch to Tab 1 (slot 0 -> EfxP1 = 20) and unlatch Context Bank
        engine.unlatch_context_bank();
        assert!(!engine.context_bank_takeover_state(0).latched);

        // Knob is physically at 70 -> sending 68 must NOT jump EfxP1 from 20 to 68
        assert_eq!(
            engine.handle_incoming_midi(&TestSynth, &mut state, 1, &[0xB0, 21, 68], &mut out),
            MidiAction::Consumed
        );
        assert_eq!(state.efx_p1, 20);

        // Landing within ±2 steps of 20 (CC=22) latches immediately!
        assert_eq!(
            engine.handle_incoming_midi(&TestSynth, &mut state, 1, &[0xB0, 21, 22], &mut out),
            MidiAction::Consumed
        );
        assert_eq!(state.efx_p1, 22);
        assert!(engine.context_bank_takeover_state(0).latched);
    }

    #[test]
    fn cc_consumption_vs_note_and_unmapped_cc_passthrough() {
        let mut engine = MidiLearnEngine::<TestParam>::default();
        let mut state = TestState::default();
        let mut out = OutboundQueue::default();

        // Note On / Off -> PassThrough
        assert_eq!(
            engine.handle_incoming_midi(&TestSynth, &mut state, 0, &[0x90, 60, 100], &mut out),
            MidiAction::PassThrough
        );
        assert_eq!(
            engine.handle_incoming_midi(&TestSynth, &mut state, 0, &[0x80, 60, 0], &mut out),
            MidiAction::PassThrough
        );
        // Pitch Bend -> PassThrough
        assert_eq!(
            engine.handle_incoming_midi(&TestSynth, &mut state, 0, &[0xE0, 0x00, 0x40], &mut out),
            MidiAction::PassThrough
        );
        // Mod Wheel (CC 1) & Sustain (CC 64) -> PassThrough
        assert_eq!(
            engine.handle_incoming_midi(&TestSynth, &mut state, 0, &[0xB0, 1, 80], &mut out),
            MidiAction::PassThrough
        );
        assert_eq!(
            engine.handle_incoming_midi(&TestSynth, &mut state, 0, &[0xB0, 64, 127], &mut out),
            MidiAction::PassThrough
        );
        // Context Bank CC 21 (mapped on Tab 0) -> Consumed
        assert_eq!(
            engine.handle_incoming_midi(&TestSynth, &mut state, 0, &[0xB0, 21, 64], &mut out),
            MidiAction::Consumed
        );
        // Context Bank CC 23 (slot 2 is None on Tab 0) -> PassThrough
        assert_eq!(
            engine.handle_incoming_midi(&TestSynth, &mut state, 0, &[0xB0, 23, 64], &mut out),
            MidiAction::PassThrough
        );
    }

    #[test]
    fn rapid_cc_sweeps_coalesce_in_outbound_queue() {
        let mut engine = MidiLearnEngine::<TestParam>::default();
        let mut state = TestState {
            cutoff: 0,
            ..TestState::default()
        };
        let mut out = OutboundQueue::new(30);

        // Rapid sweep of CC 21 from 0..=127 (128 updates in a single burst)
        for v in 0u8..=127u8 {
            assert_eq!(
                engine.handle_incoming_midi(&TestSynth, &mut state, 0, &[0xB0, 21, v], &mut out),
                MidiAction::Consumed
            );
        }

        // All 128 SysEx writes targeted the same DT1 address -> coalesced into a single packet!
        assert_eq!(state.cutoff, 127);
        assert_eq!(out.sysex_len(), 1);
        let pkt = out.pop_ready().unwrap();
        assert_eq!(pkt.as_slice()[8], 127);
    }

    #[test]
    fn rt_fixed_capacity_does_not_reallocate_bindings_or_takeover_map() {
        let mut engine = MidiLearnEngine::<TestParam>::default();
        engine.enable_rt_fixed_capacity(4);
        let bindings_cap = engine.table.bindings.capacity();
        let map_cap = engine.explicit_takeover.capacity();
        assert!(bindings_cap >= 4);
        assert!(map_cap >= 4);

        let mut state = TestState::default();
        let mut out = OutboundQueue::with_fixed_capacity(30, 16, 16);

        // Learn up to bindings_cap entries, then try learning one more -> must not grow Vec
        for i in 0..bindings_cap {
            let param = match i % 3 {
                0 => TestParam::Cutoff,
                1 => TestParam::Reso,
                _ => TestParam::EfxP1,
            };
            engine.arm_learn(param);
            engine.handle_incoming_midi(
                &TestSynth,
                &mut state,
                0,
                &[0xB0, (10 + i) as u8, 64],
                &mut out,
            );
        }
        assert_eq!(engine.table.bindings.capacity(), bindings_cap);
        assert_eq!(engine.explicit_takeover.capacity(), map_cap);

        // Further explicit learning past capacity must not grow Vec capacity
        engine.arm_learn(TestParam::Cutoff);
        engine.handle_incoming_midi(&TestSynth, &mut state, 0, &[0xB1, 99, 64], &mut out);
        assert_eq!(engine.table.bindings.capacity(), bindings_cap);
        assert_eq!(engine.explicit_takeover.capacity(), map_cap);
    }
}
