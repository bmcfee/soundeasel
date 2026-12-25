//! Reusable, zero-allocation tempo-synced Software LFO & 16-Step Sequencer modulator
//! engine for hardware MIDI synthesizers.
//!
//! Features:
//! - 4 independent CC modulation lanes persisted in `HostPersistedState`.
//! - Allocation-free stepping via either wall-clock `Duration` (standalone) or sample block
//!   `(num_samples, sample_rate_hz, bpm, transport_playing, transport_pos_beats)` (CLAP `process()`).
//! - Deterministic waveform & slewed step-sequencer evaluation.
//! - Consecutive identical 7-bit CC deduplication (`0..=127`).
//! - DIN MIDI wire-saturation backpressure: halves rate above 70% utilization and pauses above 85%
//!   so notes and SysEx never drop.

use std::f64::consts::TAU;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{NoteSubdivision, OutboundPacket, OutboundQueue};

/// Number of reusable software modulator lanes per host instance.
pub const NUM_MOD_LANES: usize = 4;

/// Maximum number of programmable steps per step-sequencer lane.
pub const MAX_STEP_SEQ_LEN: usize = 16;

/// Default maximum CC transmission rate per lane (Hz).
pub const DEFAULT_MOD_MAX_TX_HZ: f32 = 35.0;
pub const MIN_MOD_MAX_TX_HZ: f32 = 5.0;
pub const MAX_MOD_MAX_TX_HZ: f32 = 50.0;

/// DIN MIDI wire utilization above which modulator CC rate is halved.
pub const WIRE_BACKPRESSURE_HALF_THRESHOLD: f32 = 0.70;
/// DIN MIDI wire utilization above which modulator CC emission pauses until congestion clears.
pub const WIRE_BACKPRESSURE_PAUSE_THRESHOLD: f32 = 0.85;

/// LFO waveform shapes for software CC modulation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LfoWave {
    #[default]
    Sine,
    Triangle,
    SawUp,
    SawDown,
    Square,
    SampleHold,
}

impl LfoWave {
    pub const ALL: [Self; 6] = [
        Self::Sine,
        Self::Triangle,
        Self::SawUp,
        Self::SawDown,
        Self::Square,
        Self::SampleHold,
    ];

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Sine => "Sine",
            Self::Triangle => "Triangle",
            Self::SawUp => "Saw Up",
            Self::SawDown => "Saw Down",
            Self::Square => "Square",
            Self::SampleHold => "Sample & Hold",
        }
    }
}

/// Modulation generator mode for a single lane.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum ModMode {
    Lfo(LfoWave),
    StepSeq {
        steps: [u8; MAX_STEP_SEQ_LEN],
        length: u8,
        /// Fractional per-step smoothing factor (`0.0` = hard steps, `1.0` = full cosine glide).
        slew: f32,
    },
}

impl Default for ModMode {
    fn default() -> Self {
        Self::Lfo(LfoWave::Sine)
    }
}

/// Free-running (Hz) or BPM-synced musical rate for a modulator lane.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum ModRate {
    FreeHz(f32),
    Synced(NoteSubdivision),
}

impl Default for ModRate {
    fn default() -> Self {
        Self::Synced(NoteSubdivision::Whole)
    }
}

/// Serializable configuration for one software CC modulator lane.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModLaneConfig {
    pub enabled: bool,
    pub channel: u8,
    pub cc: u8,
    pub mode: ModMode,
    pub sync_rate: ModRate,
    pub depth: f32,
    pub offset: f32,
    pub phase_offset: f32,
    pub retrigger_on_note: bool,
    pub max_tx_hz: f32,
}

impl Default for ModLaneConfig {
    fn default() -> Self {
        Self::default_for_lane(0)
    }
}

impl ModLaneConfig {
    /// Creates factory defaults for lane index `idx` (`0..4`).
    pub const fn default_for_lane(idx: usize) -> Self {
        let default_ccs = [16u8, 17, 74, 71];
        let cc = if idx < 4 { default_ccs[idx] } else { 16 };
        Self {
            enabled: false,
            channel: 0,
            cc,
            mode: ModMode::Lfo(LfoWave::Sine),
            sync_rate: ModRate::Synced(NoteSubdivision::Whole),
            depth: 0.5,
            offset: 0.5,
            phase_offset: 0.0,
            retrigger_on_note: false,
            max_tx_hz: DEFAULT_MOD_MAX_TX_HZ,
        }
    }

    /// Default 16-step pattern used when switching a lane to `StepSeq`.
    pub const fn default_step_seq() -> ModMode {
        ModMode::StepSeq {
            steps: [
                24, 48, 72, 96, 112, 96, 72, 48, 32, 64, 96, 120, 88, 60, 40, 20,
            ],
            length: 8,
            slew: 0.15,
        }
    }

    /// Clamps deserialized or UI-edited fields to safe runtime ranges.
    pub fn sanitize(&mut self) {
        self.channel &= 0x0F;
        self.cc = self.cc.min(119);
        self.depth = if self.depth.is_finite() {
            self.depth.clamp(0.0, 1.0)
        } else {
            0.5
        };
        self.offset = if self.offset.is_finite() {
            self.offset.clamp(0.0, 1.0)
        } else {
            0.5
        };
        self.phase_offset = if self.phase_offset.is_finite() {
            self.phase_offset.rem_euclid(1.0)
        } else {
            0.0
        };
        self.max_tx_hz = if self.max_tx_hz.is_finite() {
            self.max_tx_hz.clamp(MIN_MOD_MAX_TX_HZ, MAX_MOD_MAX_TX_HZ)
        } else {
            DEFAULT_MOD_MAX_TX_HZ
        };
        match &mut self.sync_rate {
            ModRate::FreeHz(hz) => {
                *hz = if hz.is_finite() {
                    hz.clamp(0.02, 20.0)
                } else {
                    1.0
                };
            }
            ModRate::Synced(_) => {}
        }
        if let ModMode::StepSeq {
            steps,
            length,
            slew,
        } = &mut self.mode
        {
            *length = (*length).clamp(1, MAX_STEP_SEQ_LEN as u8);
            *slew = if slew.is_finite() {
                slew.clamp(0.0, 1.0)
            } else {
                0.0
            };
            for s in steps.iter_mut() {
                *s &= 0x7F;
            }
        }
    }

    /// Evaluates normalized unipolar `[0.0, 1.0]` output at wrapped cycle phase `[0.0, 1.0)`
    /// for UI curve previews (LFO applies `depth`/`offset`; StepSeq plots exact step curve
    /// or modulated curve identically via [`evaluate_lane_value`]).
    #[inline]
    pub fn evaluate_preview(&self, phase_0_to_1: f32) -> f32 {
        evaluate_lane_value(0, self, f64::from(phase_0_to_1), 0) as f32
    }
}

/// DIN MIDI congestion backpressure state reported in telemetry snapshots.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModBackpressure {
    #[default]
    Normal = 0,
    Halved = 1,
    Paused = 2,
}

impl ModBackpressure {
    #[inline]
    pub const fn from_utilization(util: f32) -> Self {
        if !util.is_finite() {
            Self::Normal
        } else if util > WIRE_BACKPRESSURE_PAUSE_THRESHOLD {
            Self::Paused
        } else if util > WIRE_BACKPRESSURE_HALF_THRESHOLD {
            Self::Halved
        } else {
            Self::Normal
        }
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Halved,
            2 => Self::Paused,
            _ => Self::Normal,
        }
    }
}

/// Lightweight allocation-free snapshot of one modulator lane for GUI curve/dot rendering.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ModLaneSnapshot {
    pub phase: f32,
    pub value_norm: f32,
    pub last_cc_val: u8,
    pub backpressure: ModBackpressure,
}

impl ModLaneSnapshot {
    /// Packs phase (`u16`), norm (`u16`), last CC (`u8`), and backpressure (`u8`) into a lock-free `u64`.
    #[inline]
    pub fn pack_u64(self) -> u64 {
        let p16 = (self.phase.clamp(0.0, 1.0) * 65535.0).round() as u64;
        let v16 = (self.value_norm.clamp(0.0, 1.0) * 65535.0).round() as u64;
        let cc8 = u64::from(self.last_cc_val & 0x7F);
        let bp8 = u64::from(self.backpressure as u8);
        p16 | (v16 << 16) | (cc8 << 32) | (bp8 << 40)
    }

    /// Unpacks a lock-free `u64` previously created with [`Self::pack_u64`].
    #[inline]
    pub fn unpack_u64(bits: u64) -> Self {
        let p16 = (bits & 0xFFFF) as f32 / 65535.0;
        let v16 = ((bits >> 16) & 0xFFFF) as f32 / 65535.0;
        let cc8 = ((bits >> 32) & 0x7F) as u8;
        let bp8 = ((bits >> 40) & 0x03) as u8;
        Self {
            phase: p16,
            value_norm: v16,
            last_cc_val: cc8,
            backpressure: ModBackpressure::from_u8(bp8),
        }
    }
}

/// Snapshot across all 4 software modulator lanes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ModulatorSnapshot {
    pub lanes: [ModLaneSnapshot; NUM_MOD_LANES],
}

/// Device-provided quick-bind preset target (e.g., SC-88Pro CC1, CC2, EFX Ctrl).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModQuickBind {
    pub label: String,
    pub channel: u8,
    pub cc: u8,
}

#[derive(Clone, Copy, Debug)]
struct ModLaneRuntime {
    phase: f64,
    cycle_count: u64,
    tx_accum_s: f64,
    last_sent_cc: Option<u8>,
    last_value_norm: f32,
    backpressure: ModBackpressure,
}

impl Default for ModLaneRuntime {
    fn default() -> Self {
        Self {
            phase: 0.0,
            cycle_count: 0,
            tx_accum_s: 1.0, // Emit initial value immediately when enabled
            last_sent_cc: None,
            last_value_norm: 0.5,
            backpressure: ModBackpressure::Normal,
        }
    }
}

/// Allocation-free 4-lane software CC LFO & Step-Sequencer engine.
#[derive(Clone, Debug)]
pub struct SoftwareModulatorEngine {
    configs: [ModLaneConfig; NUM_MOD_LANES],
    runtime: [ModLaneRuntime; NUM_MOD_LANES],
}

impl Default for SoftwareModulatorEngine {
    fn default() -> Self {
        Self::new(std::array::from_fn(ModLaneConfig::default_for_lane))
    }
}

impl SoftwareModulatorEngine {
    /// Creates an engine initialized with `configs`.
    pub fn new(mut configs: [ModLaneConfig; NUM_MOD_LANES]) -> Self {
        for c in &mut configs {
            c.sanitize();
        }
        Self {
            configs,
            runtime: [ModLaneRuntime::default(); NUM_MOD_LANES],
        }
    }

    /// Returns a copy of current lane configurations.
    #[inline]
    pub const fn configs(&self) -> &[ModLaneConfig; NUM_MOD_LANES] {
        &self.configs
    }

    /// Updates lane configurations in place without resetting phases unless disabled or reconfigured.
    pub fn set_configs(&mut self, mut next: [ModLaneConfig; NUM_MOD_LANES]) {
        for (i, cfg) in next.iter_mut().enumerate() {
            cfg.sanitize();
            let prev = &self.configs[i];
            if !cfg.enabled || !prev.enabled || prev.channel != cfg.channel || prev.cc != cfg.cc {
                self.runtime[i].last_sent_cc = None;
                self.runtime[i].tx_accum_s = 1.0;
            }
            self.configs[i] = *cfg;
        }
    }

    /// Returns `true` if at least one lane is currently enabled.
    #[inline]
    pub fn has_enabled_lanes(&self) -> bool {
        self.configs.iter().any(|c| c.enabled)
    }

    /// Resets phase on lanes configured with `retrigger_on_note` whose channel matches `channel`
    /// (zero allocations).
    #[inline]
    pub fn notify_note_on(&mut self, channel: u8) {
        let ch = channel & 0x0F;
        for (cfg, rt) in self.configs.iter().zip(self.runtime.iter_mut()) {
            if cfg.enabled && cfg.retrigger_on_note && cfg.channel == ch {
                rt.phase = 0.0;
                rt.cycle_count = rt.cycle_count.wrapping_add(1);
                rt.tx_accum_s = 1.0; // Allow immediate retriggered output on next step
            }
        }
    }

    /// Steps all enabled lanes by wall-clock `elapsed` duration (standalone host),
    /// returning the number of CC packets enqueued.
    pub fn step_duration(
        &mut self,
        elapsed: Duration,
        bpm: f64,
        port: u8,
        wire_utilization: f32,
        out: &mut OutboundQueue,
    ) -> usize {
        self.step_internal(
            elapsed.as_secs_f64(),
            bpm,
            true,
            None,
            port,
            wire_utilization,
            out,
        )
    }

    /// Steps all enabled lanes across a DAW audio block (CLAP `process()`),
    /// locking synced lanes to `transport_pos_beats` when `transport_playing` and `Some(pos_beats)`
    /// are provided. Zero heap allocations.
    #[allow(clippy::too_many_arguments)]
    pub fn step_audio_block(
        &mut self,
        num_samples: u32,
        sample_rate_hz: f64,
        bpm: f64,
        transport_playing: bool,
        transport_pos_beats: Option<f64>,
        port: u8,
        wire_utilization: f32,
        out: &mut OutboundQueue,
    ) -> usize {
        if num_samples == 0 || !sample_rate_hz.is_finite() || sample_rate_hz <= 0.0 {
            return 0;
        }
        let dt_s = f64::from(num_samples) / sample_rate_hz;
        self.step_internal(
            dt_s,
            bpm,
            transport_playing,
            transport_pos_beats,
            port,
            wire_utilization,
            out,
        )
    }

    /// Returns a Copy-able snapshot of all 4 lanes for GUI meters & animated phase dot.
    pub fn snapshot(&self) -> ModulatorSnapshot {
        let lanes = std::array::from_fn(|i| {
            let cfg = &self.configs[i];
            let rt = &self.runtime[i];
            let wrapped_phase = (rt.phase + f64::from(cfg.phase_offset)).rem_euclid(1.0);
            ModLaneSnapshot {
                phase: wrapped_phase as f32,
                value_norm: rt.last_value_norm,
                last_cc_val: rt.last_sent_cc.unwrap_or_else(|| {
                    ((f64::from(rt.last_value_norm) * 127.0).round() as i32).clamp(0, 127) as u8
                }),
                backpressure: rt.backpressure,
            }
        });
        ModulatorSnapshot { lanes }
    }

    #[allow(clippy::too_many_arguments)]
    fn step_internal(
        &mut self,
        dt_s: f64,
        bpm: f64,
        transport_playing: bool,
        transport_pos_beats: Option<f64>,
        port: u8,
        wire_utilization: f32,
        out: &mut OutboundQueue,
    ) -> usize {
        if !dt_s.is_finite() || dt_s < 0.0 {
            return 0;
        }
        let safe_bpm = if bpm.is_finite() && bpm > 0.0 {
            bpm
        } else {
            120.0
        };
        let bp = ModBackpressure::from_utilization(wire_utilization);
        let mut emitted = 0usize;

        for idx in 0..NUM_MOD_LANES {
            let cfg = &self.configs[idx];
            let rt = &mut self.runtime[idx];
            rt.backpressure = bp;
            if !cfg.enabled {
                continue;
            }

            let cycles_per_sec = lane_freq_hz(cfg, safe_bpm);
            // Advance phase strictly deterministically.
            if let (ModRate::Synced(sub), true, Some(pos_beats)) =
                (cfg.sync_rate, transport_playing, transport_pos_beats)
            {
                if pos_beats.is_finite() && !cfg.retrigger_on_note {
                    let beats_per_cycle = synced_beats_per_cycle(cfg, sub);
                    let abs_cycles = pos_beats / beats_per_cycle;
                    let cyc_floor = abs_cycles.floor();
                    rt.cycle_count = cyc_floor.max(0.0) as u64;
                    rt.phase = abs_cycles - cyc_floor;
                } else {
                    advance_free_phase(rt, dt_s, cycles_per_sec);
                }
            } else {
                advance_free_phase(rt, dt_s, cycles_per_sec);
            }

            let effective_phase = (rt.phase + f64::from(cfg.phase_offset)).rem_euclid(1.0);
            let norm = evaluate_lane_value(idx, cfg, effective_phase, rt.cycle_count);
            rt.last_value_norm = norm as f32;

            // Accumulate elapsed time even while paused so recovery after congestion is immediate.
            rt.tx_accum_s = (rt.tx_accum_s + dt_s).min(1.0);

            if bp == ModBackpressure::Paused {
                continue;
            }

            let base_hz = f64::from(cfg.max_tx_hz.clamp(MIN_MOD_MAX_TX_HZ, MAX_MOD_MAX_TX_HZ));
            let effective_hz = if bp == ModBackpressure::Halved {
                base_hz * 0.5
            } else {
                base_hz
            };
            let min_interval_s = 1.0 / effective_hz;
            if rt.tx_accum_s + 1e-9 < min_interval_s {
                continue;
            }

            let cc_val = ((norm * 127.0).round() as i32).clamp(0, 127) as u8;
            if rt.last_sent_cc == Some(cc_val) {
                continue;
            }

            rt.tx_accum_s = 0.0;
            rt.last_sent_cc = Some(cc_val);

            let status = 0xB0 | (cfg.channel & 0x0F);
            let cc_num = cfg.cc & 0x7F;
            let pkt = OutboundPacket::from_slice(
                port,
                &[status, cc_num, cc_val],
                false,
                Some([port, status, cc_num, 0]),
            );
            out.push(pkt);
            emitted += 1;
        }

        emitted
    }
}

#[inline]
fn synced_beats_per_cycle(cfg: &ModLaneConfig, sub: NoteSubdivision) -> f64 {
    let base = sub.quarter_multiplier().max(1e-6);
    match cfg.mode {
        ModMode::StepSeq { length, .. } => {
            base * f64::from(length.clamp(1, MAX_STEP_SEQ_LEN as u8))
        }
        ModMode::Lfo(_) => base,
    }
}

#[inline]
fn lane_freq_hz(cfg: &ModLaneConfig, bpm: f64) -> f64 {
    match cfg.sync_rate {
        ModRate::FreeHz(hz) => f64::from(hz.clamp(0.02, 20.0)),
        ModRate::Synced(sub) => {
            let beats_per_cycle = synced_beats_per_cycle(cfg, sub);
            (bpm / 60.0) / beats_per_cycle
        }
    }
}

#[inline]
fn advance_free_phase(rt: &mut ModLaneRuntime, dt_s: f64, cycles_per_sec: f64) {
    let total = rt.phase + dt_s * cycles_per_sec;
    let wraps = total.floor().max(0.0) as u64;
    rt.cycle_count = rt.cycle_count.wrapping_add(wraps);
    rt.phase = total - total.floor();
}

/// Evaluates normalized unipolar `[0.0, 1.0]` output for `cfg` at cycle phase `phase in [0, 1)`.
#[inline]
pub fn evaluate_lane_value(
    lane_idx: usize,
    cfg: &ModLaneConfig,
    phase: f64,
    cycle_count: u64,
) -> f64 {
    let p = phase.rem_euclid(1.0);
    let depth = f64::from(cfg.depth.clamp(0.0, 1.0));
    let offset = f64::from(cfg.offset.clamp(0.0, 1.0));

    let raw_unipolar = match cfg.mode {
        ModMode::Lfo(wave) => {
            let bipolar = match wave {
                LfoWave::Sine => (p * TAU).sin(),
                LfoWave::Triangle => {
                    if p < 0.25 {
                        p * 4.0
                    } else if p < 0.75 {
                        2.0 - p * 4.0
                    } else {
                        p * 4.0 - 4.0
                    }
                }
                LfoWave::SawUp => 2.0 * p - 1.0,
                LfoWave::SawDown => 1.0 - 2.0 * p,
                LfoWave::Square => {
                    if p < 0.5 {
                        1.0
                    } else {
                        -1.0
                    }
                }
                LfoWave::SampleHold => {
                    // SplitMix64 hash -> deterministic pseudo-random sample per cycle
                    let mut x = cycle_count
                        .wrapping_add((lane_idx as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
                    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                    x ^= x >> 31;
                    let unit = ((x >> 11) as f64) / ((1u64 << 53) as f64); // [0, 1)
                    unit * 2.0 - 1.0
                }
            };
            return (offset + bipolar * depth * 0.5).clamp(0.0, 1.0);
        }
        ModMode::StepSeq {
            steps,
            length,
            slew,
        } => {
            let len = usize::from(length.clamp(1, MAX_STEP_SEQ_LEN as u8));
            let pos = p * (len as f64);
            let cur_idx = (pos.floor() as usize) % len;
            let frac = pos - pos.floor();
            let cur_val = f64::from(steps[cur_idx] & 0x7F) / 127.0;
            let slew_f = f64::from(slew.clamp(0.0, 1.0));
            if slew_f <= 1e-4 || len == 1 {
                cur_val
            } else {
                let prev_idx = (cur_idx + len - 1) % len;
                let prev_val = f64::from(steps[prev_idx] & 0x7F) / 127.0;
                if frac < slew_f {
                    let t = (frac / slew_f).clamp(0.0, 1.0);
                    let smooth = 0.5 - 0.5 * (t * std::f64::consts::PI).cos();
                    prev_val + (cur_val - prev_val) * smooth
                } else {
                    cur_val
                }
            }
        }
    };

    // For StepSeq: center deviation around 0.5 scaled by depth and shifted by offset
    // When depth == 1.0 and offset == 0.5, output equals exact programmed step value!
    (offset + (raw_unipolar - 0.5) * depth).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drain_ccs(q: &mut OutboundQueue) -> Vec<u8> {
        let mut vals = Vec::new();
        q.drain_ready(|p| vals.push(p.as_slice()[2]));
        vals
    }

    #[test]
    fn deterministic_waveforms_and_step_sequencer() {
        let mut tri_cfg = ModLaneConfig::default_for_lane(0);
        tri_cfg.depth = 1.0;
        tri_cfg.offset = 0.5;
        tri_cfg.mode = ModMode::Lfo(LfoWave::Triangle);
        assert!((evaluate_lane_value(0, &tri_cfg, 0.0, 0) - 0.5).abs() < 1e-6);
        assert!((evaluate_lane_value(0, &tri_cfg, 0.25, 0) - 1.0).abs() < 1e-6);
        assert!((evaluate_lane_value(0, &tri_cfg, 0.5, 0) - 0.5).abs() < 1e-6);
        assert!((evaluate_lane_value(0, &tri_cfg, 0.75, 0) - 0.0).abs() < 1e-6);

        let mut sh_cfg = ModLaneConfig::default_for_lane(1);
        sh_cfg.depth = 1.0;
        sh_cfg.mode = ModMode::Lfo(LfoWave::SampleHold);
        let a = evaluate_lane_value(1, &sh_cfg, 0.1, 42);
        let b = evaluate_lane_value(1, &sh_cfg, 0.9, 42);
        let c = evaluate_lane_value(1, &sh_cfg, 0.1, 43);
        assert_eq!(a, b);
        assert_ne!(a, c);

        let mut seq_cfg = ModLaneConfig::default_for_lane(0);
        seq_cfg.depth = 1.0;
        seq_cfg.offset = 0.5;
        seq_cfg.mode = ModMode::StepSeq {
            steps: [0, 127, 64, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            length: 4,
            slew: 0.0,
        };
        assert!((evaluate_lane_value(0, &seq_cfg, 0.05, 0) - 0.0).abs() < 1e-6);
        assert!((evaluate_lane_value(0, &seq_cfg, 0.30, 0) - 1.0).abs() < 1e-6);

        // With 100% slew, entering step 1 blends smoothly from step 0 -> step 1
        seq_cfg.mode = ModMode::StepSeq {
            steps: [0, 127, 64, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            length: 4,
            slew: 1.0,
        };
        let mid_blend = evaluate_lane_value(0, &seq_cfg, 0.375, 0);
        assert!((mid_blend - 0.5).abs() < 1e-6);
    }

    #[test]
    fn deduplicates_identical_7bit_cc_values() {
        let mut cfg = ModLaneConfig::default_for_lane(0);
        cfg.enabled = true;
        cfg.depth = 0.0; // constant 0.5 -> CC 64
        cfg.offset = 0.5;

        let mut eng = SoftwareModulatorEngine::new([
            cfg,
            ModLaneConfig::default_for_lane(1),
            ModLaneConfig::default_for_lane(2),
            ModLaneConfig::default_for_lane(3),
        ]);
        let mut q = OutboundQueue::default();

        // First step emits CC 64 once; subsequent steps emit nothing because quantized value is unchanged
        assert_eq!(
            eng.step_duration(Duration::from_millis(50), 120.0, 0, 0.0, &mut q),
            1
        );
        assert_eq!(drain_ccs(&mut q), vec![64]);
        for _ in 0..10 {
            assert_eq!(
                eng.step_duration(Duration::from_millis(50), 120.0, 0, 0.0, &mut q),
                0
            );
        }
    }

    #[test]
    fn transport_beat_sync_and_note_retrigger() {
        let mut cfg = ModLaneConfig::default_for_lane(0);
        cfg.enabled = true;
        cfg.depth = 1.0;
        cfg.offset = 0.5;
        cfg.mode = ModMode::Lfo(LfoWave::SawUp);
        cfg.sync_rate = ModRate::Synced(NoteSubdivision::Quarter); // 1 cycle per beat

        let mut eng = SoftwareModulatorEngine::new([
            cfg,
            ModLaneConfig::default_for_lane(1),
            ModLaneConfig::default_for_lane(2),
            ModLaneConfig::default_for_lane(3),
        ]);
        let mut q = OutboundQueue::default();

        // At 0.5 beats, SawUp phase = 0.5 -> 0.5 normalized -> CC 64
        eng.step_audio_block(512, 48_000.0, 120.0, true, Some(0.5), 0, 0.0, &mut q);
        assert_eq!(drain_ccs(&mut q), vec![64]);

        // At 0.75 beats, SawUp phase = 0.75 -> 0.75 normalized -> CC 95
        eng.step_audio_block(2400, 48_000.0, 120.0, true, Some(0.75), 0, 0.0, &mut q);
        assert_eq!(drain_ccs(&mut q), vec![95]);

        // StepSeq synced to Quarter with length 4 steps 0 -> 1 -> 2 -> 3 across beats 0, 1, 2, 3
        let mut seq_cfg = ModLaneConfig::default_for_lane(0);
        seq_cfg.enabled = true;
        seq_cfg.depth = 1.0;
        seq_cfg.offset = 0.5;
        seq_cfg.sync_rate = ModRate::Synced(NoteSubdivision::Quarter);
        seq_cfg.mode = ModMode::StepSeq {
            steps: [10, 40, 80, 120, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            length: 4,
            slew: 0.0,
        };
        let mut seq_eng = SoftwareModulatorEngine::new([
            seq_cfg,
            ModLaneConfig::default_for_lane(1),
            ModLaneConfig::default_for_lane(2),
            ModLaneConfig::default_for_lane(3),
        ]);
        let mut seq_out = Vec::new();
        for beat in [0.0, 1.0, 2.0, 3.0] {
            seq_eng.step_audio_block(2400, 48_000.0, 120.0, true, Some(beat), 0, 0.0, &mut q);
            seq_out.extend(drain_ccs(&mut q));
        }
        assert_eq!(seq_out, vec![10, 40, 80, 120]);

        // Retrigger on note resets SawUp phase back to 0.0 (CC 0)
        cfg.retrigger_on_note = true;
        eng.set_configs([
            cfg,
            ModLaneConfig::default_for_lane(1),
            ModLaneConfig::default_for_lane(2),
            ModLaneConfig::default_for_lane(3),
        ]);
        eng.step_duration(Duration::from_millis(250), 120.0, 0, 0.0, &mut q);
        q.clear();
        eng.notify_note_on(0);
        eng.step_duration(Duration::from_millis(1), 120.0, 0, 0.0, &mut q);
        let vals = drain_ccs(&mut q);
        assert_eq!(vals.len(), 1);
        assert!(
            vals[0] <= 2,
            "expected retriggered phase near 0, got {}",
            vals[0]
        );
    }

    #[test]
    fn wire_utilization_backpressure_halves_then_pauses_emission() {
        let mut cfg = ModLaneConfig::default_for_lane(0);
        cfg.enabled = true;
        cfg.depth = 1.0;
        cfg.mode = ModMode::Lfo(LfoWave::SawUp);
        cfg.sync_rate = ModRate::FreeHz(2.0);
        cfg.max_tx_hz = 20.0; // 50 ms base interval

        // Measure emission count at 50% (normal), 75% (halved), and 90% (paused) over 500 ms
        let measure = |util: f32| -> usize {
            let mut eng = SoftwareModulatorEngine::new([
                cfg,
                ModLaneConfig::default_for_lane(1),
                ModLaneConfig::default_for_lane(2),
                ModLaneConfig::default_for_lane(3),
            ]);
            let mut q = OutboundQueue::default();
            let mut total = 0usize;
            for _ in 0..20 {
                total += eng.step_duration(Duration::from_millis(25), 120.0, 0, util, &mut q);
                q.clear();
            }
            total
        };

        let normal_count = measure(0.50);
        let halved_count = measure(0.75);
        let paused_count = measure(0.90);

        assert!(
            normal_count >= 9,
            "expected ~10 packets at 20Hz over 0.5s, got {normal_count}"
        );
        assert!(
            halved_count < normal_count && halved_count >= 4,
            "expected halved rate at 0.75 utilization: normal={normal_count}, halved={halved_count}"
        );
        assert_eq!(paused_count, 0, "expected 0 packets above 0.85 utilization");

        // Verify congestion recovery resumes emission automatically
        let mut eng = SoftwareModulatorEngine::new([
            cfg,
            ModLaneConfig::default_for_lane(1),
            ModLaneConfig::default_for_lane(2),
            ModLaneConfig::default_for_lane(3),
        ]);
        let mut q = OutboundQueue::default();
        assert_eq!(
            eng.step_duration(Duration::from_millis(50), 120.0, 0, 0.90, &mut q),
            0
        );
        assert_eq!(
            eng.snapshot().lanes[0].backpressure,
            ModBackpressure::Paused
        );
        assert_eq!(
            eng.step_duration(Duration::from_millis(50), 120.0, 0, 0.40, &mut q),
            1
        );
        assert_eq!(
            eng.snapshot().lanes[0].backpressure,
            ModBackpressure::Normal
        );
    }

    #[test]
    fn sanitize_all_waveforms_phase_offset_and_reset_phases() {
        let mut cfg = ModLaneConfig {
            enabled: false,
            channel: 25,
            cc: 127,
            mode: ModMode::StepSeq {
                steps: [200; MAX_STEP_SEQ_LEN],
                length: 0,
                slew: f32::NAN,
            },
            sync_rate: ModRate::FreeHz(99.0),
            depth: f32::INFINITY,
            offset: -0.5,
            phase_offset: 1.25,
            retrigger_on_note: true,
            max_tx_hz: 1.0,
        };
        cfg.sanitize();
        assert_eq!(cfg.channel, 25 & 0x0F);
        assert_eq!(cfg.cc, 119);
        assert_eq!(cfg.depth, 0.5);
        assert_eq!(cfg.offset, 0.0);
        assert!((cfg.phase_offset - 0.25).abs() < 1e-6);
        assert_eq!(cfg.max_tx_hz, MIN_MOD_MAX_TX_HZ);
        assert_eq!(cfg.sync_rate, ModRate::FreeHz(20.0));
        match cfg.mode {
            ModMode::StepSeq {
                steps,
                length,
                slew,
            } => {
                assert_eq!(length, 1);
                assert_eq!(slew, 0.0);
                assert!(steps.iter().all(|&s| s <= 0x7F));
            }
            _ => panic!("expected StepSeq"),
        }

        // Exercise every LfoWave label & evaluation
        for wave in LfoWave::ALL {
            assert!(!wave.label().is_empty());
            let mut lfo_cfg = ModLaneConfig::default_for_lane(0);
            lfo_cfg.mode = ModMode::Lfo(wave);
            lfo_cfg.depth = 1.0;
            lfo_cfg.offset = 0.5;
            for p in [0.0f32, 0.25, 0.5, 0.75] {
                let v = lfo_cfg.evaluate_preview(p);
                assert!(
                    (0.0..=1.0).contains(&v),
                    "{wave:?} phase {p} out of range: {v}"
                );
            }
        }

        // Disabled engine emits zero packets; reset_phases resets active timers
        let mut eng = SoftwareModulatorEngine::new([cfg; NUM_MOD_LANES]);
        let mut q = OutboundQueue::default();
        assert_eq!(
            eng.step_duration(Duration::from_millis(50), 120.0, 0, 0.0, &mut q),
            0
        );
        cfg.enabled = true;
        cfg.mode = ModMode::Lfo(LfoWave::SawDown);
        eng.set_configs([
            cfg,
            ModLaneConfig::default_for_lane(1),
            ModLaneConfig::default_for_lane(2),
            ModLaneConfig::default_for_lane(3),
        ]);
        eng.step_duration(Duration::from_millis(250), 120.0, 0, 0.0, &mut q);
        q.clear();
        eng.notify_note_on(25);
        eng.step_duration(Duration::from_millis(60), 120.0, 0, 0.0, &mut q);
        assert_eq!(q.channel_len(), 1);
    }
}
