//! Serializable Roland SC-88Pro synthesizer state model.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::data::{catalog, ToneMap};
use crate::protocol::DEFAULT_DEVICE_ID;

fn default_true() -> bool {
    true
}

fn default_cc1_num() -> u8 {
    16
}

fn default_cc2_num() -> u8 {
    17
}

fn default_mod_cells() -> [[u8; 11]; 6] {
    let mut cells = [[0u8; 11]; 6];
    for (r, &src) in ModSource::ALL.iter().enumerate() {
        for (c, &dst) in ModDest::ALL.iter().enumerate() {
            cells[r][c] = PartModMatrix::default_raw(src, dst);
        }
    }
    cells
}

/// Modulation source row in the per-part GS Modulation Matrix (`40 2x 00..5A`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum ModSource {
    Mod = 0,
    Bend = 1,
    CAf = 2,
    PAf = 3,
    Cc1 = 4,
    Cc2 = 5,
}

impl ModSource {
    /// All 6 modulation sources in hardware address order (`0x00, 0x10, 0x20, 0x30, 0x40, 0x50`).
    pub const ALL: [Self; 6] = [
        Self::Mod,
        Self::Bend,
        Self::CAf,
        Self::PAf,
        Self::Cc1,
        Self::Cc2,
    ];

    /// GS `40 2x <lsb>` base byte (`0x00, 0x10, 0x20, 0x30, 0x40, 0x50`).
    #[inline]
    pub const fn addr_base(self) -> u8 {
        (self as u8) << 4
    }

    /// Decodes the high nibble (`0..=5`) of a `40 2x <lsb>` address byte.
    #[inline]
    pub const fn from_addr_high_nibble(nibble: u8) -> Option<Self> {
        match nibble {
            0 => Some(Self::Mod),
            1 => Some(Self::Bend),
            2 => Some(Self::CAf),
            3 => Some(Self::PAf),
            4 => Some(Self::Cc1),
            5 => Some(Self::Cc2),
            _ => None,
        }
    }

    /// Short row label for compact UI matrices.
    #[inline]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Mod => "Mod",
            Self::Bend => "Bend",
            Self::CAf => "CAf",
            Self::PAf => "PAf",
            Self::Cc1 => "CC1",
            Self::Cc2 => "CC2",
        }
    }

    /// Human-readable source name.
    #[inline]
    pub const fn full_label(self) -> &'static str {
        match self {
            Self::Mod => "Modulation (CC#1)",
            Self::Bend => "Pitch Bend",
            Self::CAf => "Channel Aftertouch",
            Self::PAf => "Poly Aftertouch",
            Self::Cc1 => "Controller 1 (CC1)",
            Self::Cc2 => "Controller 2 (CC2)",
        }
    }
}

/// Modulation destination column in the per-part GS Modulation Matrix (`+0x00..=+0x0A`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum ModDest {
    Pitch = 0,
    TvfCutoff = 1,
    Amplitude = 2,
    Lfo1Rate = 3,
    Lfo1PitchDepth = 4,
    Lfo1TvfDepth = 5,
    Lfo1TvaDepth = 6,
    Lfo2Rate = 7,
    Lfo2PitchDepth = 8,
    Lfo2TvfDepth = 9,
    Lfo2TvaDepth = 10,
}

impl ModDest {
    /// All 11 modulation destinations in hardware address offset order (`0x00..=0x0A`).
    pub const ALL: [Self; 11] = [
        Self::Pitch,
        Self::TvfCutoff,
        Self::Amplitude,
        Self::Lfo1Rate,
        Self::Lfo1PitchDepth,
        Self::Lfo1TvfDepth,
        Self::Lfo1TvaDepth,
        Self::Lfo2Rate,
        Self::Lfo2PitchDepth,
        Self::Lfo2TvfDepth,
        Self::Lfo2TvaDepth,
    ];

    /// GS `40 2x <lsb>` low-nibble offset (`0x00..=0x0A`).
    #[inline]
    pub const fn addr_offset(self) -> u8 {
        self as u8
    }

    /// Decodes the low nibble (`0x00..=0x0A`) of a `40 2x <lsb>` address byte.
    #[inline]
    pub const fn from_addr_offset(offset: u8) -> Option<Self> {
        match offset {
            0x00 => Some(Self::Pitch),
            0x01 => Some(Self::TvfCutoff),
            0x02 => Some(Self::Amplitude),
            0x03 => Some(Self::Lfo1Rate),
            0x04 => Some(Self::Lfo1PitchDepth),
            0x05 => Some(Self::Lfo1TvfDepth),
            0x06 => Some(Self::Lfo1TvaDepth),
            0x07 => Some(Self::Lfo2Rate),
            0x08 => Some(Self::Lfo2PitchDepth),
            0x09 => Some(Self::Lfo2TvfDepth),
            0x0A => Some(Self::Lfo2TvaDepth),
            _ => None,
        }
    }

    /// Short column header for the 6x11 Modulation Matrix heatmap.
    #[inline]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Pitch => "Pitch",
            Self::TvfCutoff => "Cutoff",
            Self::Amplitude => "Amp",
            Self::Lfo1Rate => "L1 Rt",
            Self::Lfo1PitchDepth => "L1 Pt",
            Self::Lfo1TvfDepth => "L1 F",
            Self::Lfo1TvaDepth => "L1 A",
            Self::Lfo2Rate => "L2 Rt",
            Self::Lfo2PitchDepth => "L2 Pt",
            Self::Lfo2TvfDepth => "L2 F",
            Self::Lfo2TvaDepth => "L2 A",
        }
    }

    /// Human-readable destination name.
    #[inline]
    pub const fn full_label(self) -> &'static str {
        match self {
            Self::Pitch => "Pitch Control",
            Self::TvfCutoff => "TVF Cutoff Control",
            Self::Amplitude => "Amplitude Control",
            Self::Lfo1Rate => "LFO1 Rate Control",
            Self::Lfo1PitchDepth => "LFO1 Pitch Depth",
            Self::Lfo1TvfDepth => "LFO1 TVF Depth",
            Self::Lfo1TvaDepth => "LFO1 TVA Depth",
            Self::Lfo2Rate => "LFO2 Rate Control",
            Self::Lfo2PitchDepth => "LFO2 Pitch Depth",
            Self::Lfo2TvfDepth => "LFO2 TVF Depth",
            Self::Lfo2TvaDepth => "LFO2 TVA Depth",
        }
    }
}

/// Per-part GS Modulation Matrix (`40 2x 00..5A`) and CC1/CC2 controller numbers (`40 1x 1F..20`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartModMatrix {
    /// CC1 Controller Number (`40 1x 1F`, `0..=95`, default `16`).
    #[serde(default = "default_cc1_num")]
    pub cc1_num: u8,
    /// CC2 Controller Number (`40 1x 20`, `0..=95`, default `17`).
    #[serde(default = "default_cc2_num")]
    pub cc2_num: u8,
    /// Raw 7-bit depths for 6 sources × 11 destinations.
    #[serde(default = "default_mod_cells")]
    pub cells: [[u8; 11]; 6],
}

impl Default for PartModMatrix {
    fn default() -> Self {
        Self {
            cc1_num: default_cc1_num(),
            cc2_num: default_cc2_num(),
            cells: default_mod_cells(),
        }
    }
}

impl PartModMatrix {
    /// Reads the raw 7-bit cell depth for `(source, dest)`.
    #[inline]
    pub const fn get(&self, source: ModSource, dest: ModDest) -> u8 {
        self.cells[source as usize][dest as usize]
    }

    /// Sets the raw 7-bit cell depth for `(source, dest)`, clamped to hardware bounds.
    #[inline]
    pub fn set(&mut self, source: ModSource, dest: ModDest, value: u8) {
        let (min_v, max_v) = Self::bounds(source, dest);
        self.cells[source as usize][dest as usize] = value.clamp(min_v, max_v);
    }

    /// Valid `(min, max)` raw byte bounds for `(source, dest)` per SC-88Pro manual pp. 198-199.
    #[inline]
    pub const fn bounds(source: ModSource, dest: ModDest) -> (u8, u8) {
        match (source, dest) {
            (ModSource::Bend, ModDest::Pitch) => (64, 88),
            (_, ModDest::Pitch) => (40, 88),
            _ => (0, 127),
        }
    }

    /// GS Reset factory default raw byte for `(source, dest)`.
    #[inline]
    pub const fn default_raw(source: ModSource, dest: ModDest) -> u8 {
        match (source, dest) {
            (ModSource::Mod, ModDest::Lfo1PitchDepth) => 10,
            (ModSource::Bend, ModDest::Pitch) => 66,
            (
                _,
                ModDest::Pitch
                | ModDest::TvfCutoff
                | ModDest::Amplitude
                | ModDest::Lfo1Rate
                | ModDest::Lfo2Rate,
            ) => 64,
            _ => 0,
        }
    }

    /// Bipolar center byte (`Some(64)`) if `(source, dest)` is signed, or `None` if unipolar.
    #[inline]
    pub const fn bipolar_center(source: ModSource, dest: ModDest) -> Option<u8> {
        match (source, dest) {
            (ModSource::Bend, ModDest::Pitch) => None,
            (
                _,
                ModDest::Pitch
                | ModDest::TvfCutoff
                | ModDest::Amplitude
                | ModDest::Lfo1Rate
                | ModDest::Lfo2Rate,
            ) => Some(64),
            _ => None,
        }
    }

    /// Neutral zero-effect raw byte (`64` for bipolar controls, `0` for unipolar depths).
    #[inline]
    pub const fn neutral_raw(source: ModSource, dest: ModDest) -> u8 {
        match Self::bipolar_center(source, dest) {
            Some(c) => c,
            None => 0,
        }
    }

    /// GS `40 2x <lsb>` address LSB for `(source, dest)`.
    #[inline]
    pub const fn addr_lsb(source: ModSource, dest: ModDest) -> u8 {
        source.addr_base() | dest.addr_offset()
    }

    /// Decodes a `40 2x <lsb>` address LSB into `(ModSource, ModDest)`, skipping unused gap bytes.
    #[inline]
    pub const fn decode_addr_lsb(lsb: u8) -> Option<(ModSource, ModDest)> {
        let Some(src) = ModSource::from_addr_high_nibble((lsb >> 4) & 0x0F) else {
            return None;
        };
        let Some(dst) = ModDest::from_addr_offset(lsb & 0x0F) else {
            return None;
        };
        Some((src, dst))
    }

    /// Clamps `cc1_num`, `cc2_num`, and all 66 cells to valid SC-88Pro ranges.
    pub fn sanitize(&mut self) {
        self.cc1_num = self.cc1_num.min(95);
        self.cc2_num = self.cc2_num.min(95);
        for src in ModSource::ALL {
            for dst in ModDest::ALL {
                let (min_v, max_v) = Self::bounds(src, dst);
                let cell = &mut self.cells[src as usize][dst as usize];
                *cell = (*cell).clamp(min_v, max_v);
            }
        }
    }

    /// Formats a raw modulation cell value with full physical units.
    pub fn format_cell_value(source: ModSource, dest: ModDest, raw: u8) -> String {
        let (min_v, max_v) = Self::bounds(source, dest);
        let r = raw.clamp(min_v, max_v);
        match (source, dest) {
            (ModSource::Bend, ModDest::Pitch) => format!("{} st", i32::from(r) - 64),
            (_, ModDest::Pitch) => format!("{:+} st", i32::from(r) - 64),
            (_, ModDest::TvfCutoff) => {
                let cents = scale_bipolar(r, 9600.0).round() as i32;
                format!("{cents:+} ct")
            }
            (_, ModDest::Amplitude) => {
                let pct = scale_bipolar(r, 100.0);
                format!("{pct:+.1}%")
            }
            (_, ModDest::Lfo1Rate | ModDest::Lfo2Rate) => {
                let hz = scale_bipolar(r, 10.0);
                format!("{hz:+.1} Hz")
            }
            (_, ModDest::Lfo1PitchDepth | ModDest::Lfo2PitchDepth) => {
                let cents = (f32::from(r) * (600.0 / 127.0)).round() as i32;
                format!("{cents} ct")
            }
            (_, ModDest::Lfo1TvfDepth | ModDest::Lfo2TvfDepth) => {
                let cents = (f32::from(r) * (2400.0 / 127.0)).round() as i32;
                format!("{cents} ct")
            }
            (_, ModDest::Lfo1TvaDepth | ModDest::Lfo2TvaDepth) => {
                let pct = f32::from(r) * (100.0 / 127.0);
                format!("{pct:.1}%")
            }
        }
    }

    /// Compact cell readout designed to fit inside a single heatmap cell.
    pub fn format_cell_compact(source: ModSource, dest: ModDest, raw: u8) -> String {
        let (min_v, max_v) = Self::bounds(source, dest);
        let r = raw.clamp(min_v, max_v);
        match (source, dest) {
            (ModSource::Bend, ModDest::Pitch) => format!("{}st", i32::from(r) - 64),
            (_, ModDest::Pitch) => {
                let st = i32::from(r) - 64;
                if st == 0 {
                    "0".to_string()
                } else {
                    format!("{st:+}st")
                }
            }
            (_, ModDest::TvfCutoff) => {
                if r == 64 {
                    "0".to_string()
                } else {
                    let cents = scale_bipolar(r, 9600.0).round() as i32;
                    if cents.abs() >= 1000 {
                        format!("{:+.1}k", (cents as f32) / 1000.0)
                    } else {
                        format!("{cents:+}")
                    }
                }
            }
            (_, ModDest::Amplitude) => {
                if r == 64 {
                    "0".to_string()
                } else {
                    format!("{:+.0}%", scale_bipolar(r, 100.0))
                }
            }
            (_, ModDest::Lfo1Rate | ModDest::Lfo2Rate) => {
                if r == 64 {
                    "0".to_string()
                } else {
                    format!("{:+.1}", scale_bipolar(r, 10.0))
                }
            }
            (_, ModDest::Lfo1PitchDepth | ModDest::Lfo2PitchDepth) => {
                if r == 0 {
                    "0".to_string()
                } else {
                    let cents = (f32::from(r) * (600.0 / 127.0)).round() as i32;
                    format!("{cents}")
                }
            }
            (_, ModDest::Lfo1TvfDepth | ModDest::Lfo2TvfDepth) => {
                if r == 0 {
                    "0".to_string()
                } else {
                    let cents = (f32::from(r) * (2400.0 / 127.0)).round() as i32;
                    if cents >= 1000 {
                        format!("{:.1}k", (cents as f32) / 1000.0)
                    } else {
                        format!("{cents}")
                    }
                }
            }
            (_, ModDest::Lfo1TvaDepth | ModDest::Lfo2TvaDepth) => {
                if r == 0 {
                    "0".to_string()
                } else {
                    let pct = (f32::from(r) * (100.0 / 127.0)).round() as i32;
                    format!("{pct}%")
                }
            }
        }
    }
}

#[inline]
fn scale_bipolar(raw: u8, span: f32) -> f32 {
    let d = f32::from(raw) - 64.0;
    if d >= 0.0 {
        d * (span / 63.0)
    } else {
        d * (span / 64.0)
    }
}

/// Snapshot of an active or completed raw `.syx` bulk-dump capture buffer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyxCaptureSnapshot {
    pub armed: bool,
    pub scope_label: String,
    pub expected_packets: Option<usize>,
    pub packet_count: usize,
    pub byte_count: usize,
    pub is_streaming: bool,
    pub is_complete: bool,
}

#[derive(Debug, Default)]
struct SyxCaptureBuffer {
    armed: bool,
    scope_label: String,
    expected_packets: Option<usize>,
    packet_count: usize,
    raw_bytes: Vec<u8>,
    started_at: Option<Instant>,
    last_packet_at: Option<Instant>,
}

/// Shared, `#[serde(skip)]` handle for verbatim `.syx` bulk-dump capture.
///
/// Cloning shares the underlying buffer (`Arc`), and `PartialEq`/`Eq` always
/// yield `true` so undo history, scene diffs, and patch round-trip equality
/// compare only synthesizer parameter state.
#[derive(Clone, Debug, Default)]
pub struct SyxCaptureHandle {
    inner: Arc<Mutex<SyxCaptureBuffer>>,
}

impl PartialEq for SyxCaptureHandle {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for SyxCaptureHandle {}

impl SyxCaptureHandle {
    /// Arms a fresh `.syx` archive capture for `scope_label`.
    pub fn arm(&self, scope_label: impl Into<String>, expected_packets: Option<usize>) {
        if let Ok(mut buf) = self.inner.lock() {
            buf.armed = true;
            buf.scope_label = scope_label.into();
            buf.expected_packets = expected_packets;
            buf.packet_count = 0;
            buf.raw_bytes.clear();
            buf.started_at = Some(Instant::now());
            buf.last_packet_at = None;
        }
    }

    /// Clears any captured `.syx` data and disarms capture.
    pub fn clear(&self) {
        if let Ok(mut buf) = self.inner.lock() {
            *buf = SyxCaptureBuffer::default();
        }
    }

    /// Records a checksum-verified incoming `DT1` frame verbatim when capture is
    /// armed or when `is_bulk_addr` indicates a bulk-dump frame (`08/28..2B/48..59 xx xx`).
    pub fn record_dt1_frame(&self, raw: &[u8], is_bulk_addr: bool) {
        let Ok(mut buf) = self.inner.lock() else {
            return;
        };
        let now = Instant::now();
        if !buf.armed {
            if !is_bulk_addr {
                return;
            }
            buf.armed = true;
            buf.scope_label = "Bulk Dump".to_string();
            buf.expected_packets = None;
            buf.packet_count = 0;
            buf.raw_bytes.clear();
            buf.started_at = Some(now);
            buf.last_packet_at = None;
        } else if !is_bulk_addr
            && buf.packet_count > 0
            && buf
                .last_packet_at
                .is_some_and(|t| now.duration_since(t) >= Duration::from_millis(1500))
        {
            // Previous capture finished; do not append unrelated single DT1 edits.
            return;
        } else if is_bulk_addr
            && buf.packet_count > 0
            && buf.scope_label == "Bulk Dump"
            && buf
                .last_packet_at
                .is_some_and(|t| now.duration_since(t) >= Duration::from_millis(1500))
        {
            // New passive bulk dump started after previous completed.
            buf.packet_count = 0;
            buf.raw_bytes.clear();
            buf.started_at = Some(now);
        }

        buf.raw_bytes.extend_from_slice(raw);
        buf.packet_count += 1;
        buf.last_packet_at = Some(now);
    }

    /// Returns a non-blocking status snapshot of the capture buffer.
    pub fn snapshot(&self) -> SyxCaptureSnapshot {
        let Ok(buf) = self.inner.lock() else {
            return SyxCaptureSnapshot::default();
        };
        let since_last = buf.last_packet_at.map(|t| t.elapsed());
        let is_streaming = buf.armed
            && (since_last.is_some_and(|d| d < Duration::from_millis(1500))
                || (buf.packet_count == 0
                    && buf
                        .started_at
                        .is_some_and(|t| t.elapsed() < Duration::from_secs(3))));
        let is_complete =
            buf.packet_count > 0 && since_last.is_some_and(|d| d >= Duration::from_millis(1500));
        SyxCaptureSnapshot {
            armed: buf.armed,
            scope_label: buf.scope_label.clone(),
            expected_packets: buf.expected_packets,
            packet_count: buf.packet_count,
            byte_count: buf.raw_bytes.len(),
            is_streaming,
            is_complete,
        }
    }

    /// Clones the captured `.syx` bytes for saving to disk.
    pub fn bytes(&self) -> Vec<u8> {
        self.inner
            .lock()
            .map(|buf| buf.raw_bytes.clone())
            .unwrap_or_default()
    }
}

/// Per-part SC-88Pro state (16 parts per port).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartState {
    /// Assigned MIDI receive channel (`0..=15` for channels 1..=16).
    pub midi_channel: u8,
    /// Active sound map (`sc88pro` / `sc88` / `sc55`, CC#32 = 3 / 2 / 1).
    pub map: ToneMap,
    /// Variation bank MSB (`CC#0`, `0..=127`).
    pub bank_msb: u8,
    /// 0-indexed Program Change number (`0..=127`).
    pub program: u8,
    /// Part Level (`40 1x 19`, default `100` / `0x64`).
    pub level: u8,
    /// Part Panpot (`40 1x 1C`, `1..=127` = L63..R63, default `64`; `random_pan` emits `0`).
    pub pan: u8,
    /// Explicit Random Pan mode (`40 1x 1C = 0x00`, default `false`).
    #[serde(default)]
    pub random_pan: bool,
    /// Reverb Send Level (`40 1x 22`, default `40` / `0x28`).
    pub reverb_send: u8,
    /// Chorus Send Level (`40 1x 21`, default `0`).
    pub chorus_send: u8,
    /// Delay Send Level (`40 1x 2C`, default `0`).
    pub delay_send: u8,
    /// Pitch Key Shift (`40 1x 16`, `0x28..=0x58` -> `-24..=+24`, default `64`).
    pub key_shift: u8,
    /// Tone Modify 1: Vibrato Rate (`40 1x 30`, default `64`).
    pub vibrato_rate: u8,
    /// Tone Modify 2: Vibrato Depth (`40 1x 31`, default `64`).
    pub vibrato_depth: u8,
    /// Tone Modify 3: TVF Cutoff Freq (`40 1x 32`, default `64`).
    pub cutoff: u8,
    /// Tone Modify 4: TVF Resonance (`40 1x 33`, default `64`).
    pub resonance: u8,
    /// Tone Modify 5: TVF & TVA Env Attack (`40 1x 34`, default `64`).
    pub attack: u8,
    /// Tone Modify 6: TVF & TVA Env Decay (`40 1x 35`, default `64`).
    pub decay: u8,
    /// Tone Modify 7: TVF & TVA Env Release (`40 1x 36`, default `64`).
    pub release: u8,
    /// Tone Modify 8: Vibrato Delay (`40 1x 37`, default `64`).
    pub vibrato_delay: u8,
    /// Use For Rhythm Part (`40 1x 15`: `0` = Off, `1` = Map1, `2` = Map2).
    #[serde(default)]
    pub rhythm_map: u8,
    /// Typed Rhythm Part mode (`40 1x 15`: Normal, Drum Map 1, Drum Map 2).
    #[serde(default)]
    pub rhythm_mode: RhythmMode,
    /// Part EQ On/Off (`40 4x 20`, default `true`).
    #[serde(default = "default_true")]
    pub eq_enabled: bool,
    /// Output Assign (`40 4x 21`: `0`..=`3`, default `0` = OUTPUT-1).
    pub output_assign: u8,
    /// Part EFX Assign (`40 4x 22`: `false` = BYPASS, `true` = EFX).
    pub efx_enabled: bool,
    /// Pitch Bend Range (`40 2x 10`: `0x40..=0x58` -> `0..=24` semitones, default `0x42` = 2).
    #[serde(default = "default_pitch_bend_range")]
    pub pitch_bend_range: u8,
    /// Pitch Fine Tune MSB (`40 1x 2A`: `0..=127`, center `64` -> `-100..=+100` cents).
    #[serde(default = "default_center_64")]
    pub fine_tune: u8,
    /// Portamento Switch (`CC#65`: `false` = 0, `true` = 127).
    #[serde(default)]
    pub portamento_on: bool,
    /// Portamento Time (`CC#5`: `0..=127`).
    #[serde(default)]
    pub portamento_time: u8,
    /// Host-side Mixer Mute toggle (preserves `level` while silencing hardware part).
    #[serde(default)]
    pub muted: bool,
    /// Host-side Mixer Solo toggle.
    #[serde(default)]
    pub soloed: bool,
    /// Per-part GS Modulation Matrix (`40 2x 00..5A`) and CC1/CC2 controller numbers (`40 1x 1F..20`).
    #[serde(default)]
    pub mod_matrix: PartModMatrix,
}

fn default_pitch_bend_range() -> u8 {
    0x42
}

fn default_center_64() -> u8 {
    64
}

impl PartState {
    /// Creates factory GS Reset defaults for a 0-indexed part (`0..=15`).
    pub fn default_for_part(part: u8) -> Self {
        Self {
            midi_channel: part & 0x0F,
            map: ToneMap::Sc88Pro,
            bank_msb: 0,
            program: 0,
            level: 100,
            pan: 64,
            random_pan: false,
            reverb_send: 40,
            chorus_send: 0,
            delay_send: 0,
            key_shift: 64,
            vibrato_rate: 64,
            vibrato_depth: 64,
            cutoff: 64,
            resonance: 64,
            attack: 64,
            decay: 64,
            release: 64,
            vibrato_delay: 64,
            rhythm_map: if part == 9 { 1 } else { 0 },
            rhythm_mode: if part == 9 {
                RhythmMode::DrumMap1
            } else {
                RhythmMode::Normal
            },
            eq_enabled: true,
            output_assign: 0,
            efx_enabled: false,
            pitch_bend_range: 0x42, // 2 semitones
            fine_tune: 64,          // 0 cents
            portamento_on: false,
            portamento_time: 0,
            muted: false,
            soloed: false,
            mod_matrix: PartModMatrix::default(),
        }
    }

    /// Returns the effective GS `40 1x 1C` byte (`0x00` if `random_pan`, else clamped `1..=127`).
    #[inline]
    pub fn effective_pan_byte(&self) -> u8 {
        if self.random_pan {
            0x00
        } else {
            self.pan.clamp(1, 127)
        }
    }

    /// Returns the effective Pitch Bend Range (`40 2x 10`), preferring non-default
    /// `mod_matrix(Bend, Pitch)` while keeping direct `pitch_bend_range` writes valid.
    #[inline]
    pub fn effective_bend_pitch(&self) -> u8 {
        let matrix_val = self.mod_matrix.get(ModSource::Bend, ModDest::Pitch);
        if matrix_val != 0x42 {
            matrix_val
        } else {
            self.pitch_bend_range
        }
    }

    /// Returns the effective [`RhythmMode`] (`40 1x 15`), falling back to legacy `rhythm_map`
    /// when deserializing v1 fixtures where `rhythm_mode` defaulted to `Normal`.
    #[inline]
    pub const fn effective_rhythm_mode(&self) -> RhythmMode {
        if !matches!(self.rhythm_mode, RhythmMode::Normal) {
            self.rhythm_mode
        } else {
            RhythmMode::from_u8(self.rhythm_map)
        }
    }

    /// Sets both `rhythm_mode` and legacy `rhythm_map` (`40 1x 15`) in lockstep.
    #[inline]
    pub fn set_rhythm_mode(&mut self, mode: RhythmMode) {
        self.rhythm_mode = mode;
        self.rhythm_map = mode.as_u8();
    }
}

/// Per-part GS Rhythm Part mode (`40 1x 15` `USE FOR RHYTHM PART`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum RhythmMode {
    #[default]
    Normal = 0,
    DrumMap1 = 1,
    DrumMap2 = 2,
}

impl RhythmMode {
    pub const ALL: [Self; 3] = [Self::Normal, Self::DrumMap1, Self::DrumMap2];

    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::DrumMap1,
            2 => Self::DrumMap2,
            _ => Self::Normal,
        }
    }

    /// Returns `Some(0)` for `DrumMap1`, `Some(1)` for `DrumMap2`, or `None` for `Normal`.
    #[inline]
    pub const fn drum_map_index(self) -> Option<u8> {
        match self {
            Self::Normal => None,
            Self::DrumMap1 => Some(0),
            Self::DrumMap2 => Some(1),
        }
    }

    #[inline]
    pub const fn is_drum(self) -> bool {
        !matches!(self, Self::Normal)
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::DrumMap1 => "Drum 1",
            Self::DrumMap2 => "Drum 2",
        }
    }
}

/// Per-note GS Drum Setup parameter field (`41 m1 rr .. 41 m9 rr`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum DrumNoteField {
    PitchCoarse = 1,
    Level = 2,
    AssignGroup = 3,
    Pan = 4,
    ReverbSend = 5,
    ChorusSend = 6,
    RxNoteOff = 7,
    RxNoteOn = 8,
    DelaySend = 9,
}

impl DrumNoteField {
    /// All 9 Drum Setup fields in hardware address order (`41 m1 rr .. 41 m9 rr`).
    pub const ALL: [Self; 9] = [
        Self::PitchCoarse,
        Self::Level,
        Self::AssignGroup,
        Self::Pan,
        Self::ReverbSend,
        Self::ChorusSend,
        Self::RxNoteOff,
        Self::RxNoteOn,
        Self::DelaySend,
    ];

    /// Low address nibble `1..=9` in `41 m<nibble> rr`.
    #[inline]
    pub const fn addr_nibble(self) -> u8 {
        self as u8
    }

    /// Decodes low address nibble `1..=9` of `41 m<nibble> rr`.
    #[inline]
    pub const fn from_addr_nibble(nibble: u8) -> Option<Self> {
        match nibble {
            1 => Some(Self::PitchCoarse),
            2 => Some(Self::Level),
            3 => Some(Self::AssignGroup),
            4 => Some(Self::Pan),
            5 => Some(Self::ReverbSend),
            6 => Some(Self::ChorusSend),
            7 => Some(Self::RxNoteOff),
            8 => Some(Self::RxNoteOn),
            9 => Some(Self::DelaySend),
            _ => None,
        }
    }

    /// Valid `(min, max)` 7-bit hardware range for this Drum Setup field.
    #[inline]
    pub const fn bounds(self) -> (u8, u8) {
        match self {
            Self::RxNoteOff | Self::RxNoteOn => (0, 1),
            _ => (0, 127),
        }
    }

    /// Baseline GS Standard 1 default for note `note` (`0..=127`) when no override is stored.
    pub fn default_raw(self, note: u8) -> u8 {
        let n = note & 0x7F;
        match self {
            Self::PitchCoarse => n,
            Self::Level => 127,
            Self::AssignGroup => catalog()
                .find_drum_note(n)
                .and_then(|e| e.exc_group)
                .unwrap_or(0),
            Self::Pan => 64,
            Self::ReverbSend => 64,
            Self::ChorusSend => 0,
            Self::RxNoteOff => 0,
            Self::RxNoteOn => 1,
            Self::DelaySend => 0,
        }
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::PitchCoarse => "Pitch",
            Self::Level => "Level",
            Self::AssignGroup => "Excl Grp",
            Self::Pan => "Pan",
            Self::ReverbSend => "Rev",
            Self::ChorusSend => "Cho",
            Self::RxNoteOff => "Gate",
            Self::RxNoteOn => "On",
            Self::DelaySend => "Del",
        }
    }
}

/// Sparse per-note GS Drum Setup overrides (`41 m1 rr .. 41 m9 rr`).
///
/// Untouched fields remain `None` so `sync_hardware` and `diff_states` emit zero
/// SysEx packets for unmodified drum instruments.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrumNoteParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pitch_coarse: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assign_group: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pan: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverb_send: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chorus_send: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rx_note_off: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rx_note_on: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_send: Option<u8>,
}

impl DrumNoteParams {
    /// Reads the stored override for `field`, or `None` if unmodified.
    pub const fn get(&self, field: DrumNoteField) -> Option<u8> {
        match field {
            DrumNoteField::PitchCoarse => self.pitch_coarse,
            DrumNoteField::Level => self.level,
            DrumNoteField::AssignGroup => self.assign_group,
            DrumNoteField::Pan => self.pan,
            DrumNoteField::ReverbSend => self.reverb_send,
            DrumNoteField::ChorusSend => self.chorus_send,
            DrumNoteField::RxNoteOff => self.rx_note_off,
            DrumNoteField::RxNoteOn => self.rx_note_on,
            DrumNoteField::DelaySend => self.delay_send,
        }
    }

    /// Sets a clamped override for `field`.
    pub fn set(&mut self, field: DrumNoteField, value: u8) {
        let (min_v, max_v) = field.bounds();
        let clamped = value.clamp(min_v, max_v);
        match field {
            DrumNoteField::PitchCoarse => self.pitch_coarse = Some(clamped),
            DrumNoteField::Level => self.level = Some(clamped),
            DrumNoteField::AssignGroup => self.assign_group = Some(clamped),
            DrumNoteField::Pan => self.pan = Some(clamped),
            DrumNoteField::ReverbSend => self.reverb_send = Some(clamped),
            DrumNoteField::ChorusSend => self.chorus_send = Some(clamped),
            DrumNoteField::RxNoteOff => self.rx_note_off = Some(clamped),
            DrumNoteField::RxNoteOn => self.rx_note_on = Some(clamped),
            DrumNoteField::DelaySend => self.delay_send = Some(clamped),
        }
    }

    /// Clears the override for `field`.
    pub fn clear(&mut self, field: DrumNoteField) {
        match field {
            DrumNoteField::PitchCoarse => self.pitch_coarse = None,
            DrumNoteField::Level => self.level = None,
            DrumNoteField::AssignGroup => self.assign_group = None,
            DrumNoteField::Pan => self.pan = None,
            DrumNoteField::ReverbSend => self.reverb_send = None,
            DrumNoteField::ChorusSend => self.chorus_send = None,
            DrumNoteField::RxNoteOff => self.rx_note_off = None,
            DrumNoteField::RxNoteOn => self.rx_note_on = None,
            DrumNoteField::DelaySend => self.delay_send = None,
        }
    }

    /// Returns `true` when no fields are overridden.
    pub fn is_empty(&self) -> bool {
        DrumNoteField::ALL.iter().all(|&f| self.get(f).is_none())
    }

    /// Number of overridden fields in this note entry.
    pub fn override_count(&self) -> usize {
        DrumNoteField::ALL
            .iter()
            .filter(|&&f| self.get(f).is_some())
            .count()
    }

    /// Clamps any present overrides to valid 7-bit hardware bounds.
    pub fn sanitize(&mut self) {
        for &field in &DrumNoteField::ALL {
            if let Some(v) = self.get(field) {
                self.set(field, v);
            }
        }
    }
}

/// Global GS Reverb parameters (`40 01 30..37`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReverbState {
    pub r#macro: u8,
    pub character: u8,
    pub pre_lpf: u8,
    pub level: u8,
    pub time: u8,
    pub delay_feedback: u8,
    pub predelay_time: u8,
}

impl Default for ReverbState {
    fn default() -> Self {
        Self {
            r#macro: 4, // Hall 2
            character: 4,
            pre_lpf: 0,
            level: 64,
            time: 64,
            delay_feedback: 0,
            predelay_time: 0,
        }
    }
}

/// Global GS Chorus parameters (`40 01 38..40`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChorusState {
    pub r#macro: u8,
    pub pre_lpf: u8,
    pub level: u8,
    pub feedback: u8,
    pub delay: u8,
    pub rate: u8,
    pub depth: u8,
    pub send_to_reverb: u8,
    pub send_to_delay: u8,
}

impl Default for ChorusState {
    fn default() -> Self {
        Self {
            r#macro: 2, // Chorus 3
            pre_lpf: 0,
            level: 64,
            feedback: 8,
            delay: 80,
            rate: 3,
            depth: 19,
            send_to_reverb: 0,
            send_to_delay: 0,
        }
    }
}

/// Global SC-88/Pro Delay parameters (`40 01 50..5A`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelayState {
    pub r#macro: u8,
    pub pre_lpf: u8,
    pub time_center: u8,
    pub time_ratio_left: u8,
    pub time_ratio_right: u8,
    pub level_center: u8,
    pub level_left: u8,
    pub level_right: u8,
    pub level: u8,
    pub feedback: u8,
    pub send_to_reverb: u8,
}

impl Default for DelayState {
    fn default() -> Self {
        Self {
            r#macro: 0, // Delay 1
            pre_lpf: 0,
            time_center: 0x61, // 340 ms
            time_ratio_left: 1,
            time_ratio_right: 1,
            level_center: 127,
            level_left: 0,
            level_right: 0,
            level: 64,
            feedback: 0x50, // +16 (center 64)
            send_to_reverb: 0,
        }
    }
}

/// Global SC-88/Pro 2-band Equalizer parameters (`40 02 00..03`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EqState {
    /// `0` = 200 Hz, `1` = 400 Hz.
    pub low_freq: u8,
    /// `0x34..=0x4C` (`-12..=+12 dB`, center `64`).
    pub low_gain: u8,
    /// `0` = 3 kHz, `1` = 6 kHz.
    pub high_freq: u8,
    /// `0x34..=0x4C` (`-12..=+12 dB`, center `64`).
    pub high_gain: u8,
}

impl Default for EqState {
    fn default() -> Self {
        Self {
            low_freq: 0,
            low_gain: 64,
            high_freq: 0,
            high_gain: 64,
        }
    }
}

/// Active Insertion Effect (EFX) state (`40 03 00..1F`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EfxState {
    /// EFX Type MSB (`40 03 00` byte 0, `0x00` = Thru).
    pub type_msb: u8,
    /// EFX Type LSB (`40 03 00` byte 1, `0x00` = Thru).
    pub type_lsb: u8,
    /// 20 EFX parameter slots (`params[0]` = Param 1 at `40 03 03` .. `params[19]` = Param 20 at `40 03 16`).
    pub params: [u8; 20],
    /// EFX Send Level to Reverb (`40 03 17`, default `40` / `0x28`).
    pub send_to_reverb: u8,
    /// EFX Send Level to Chorus (`40 03 18`, default `0`).
    pub send_to_chorus: u8,
    /// EFX Send Level to Delay (`40 03 19`, default `0`).
    pub send_to_delay: u8,
    /// EFX Control Source 1 (`40 03 1B`, default `0` = Off).
    pub control_source_1: u8,
    /// EFX Control Depth 1 (`40 03 1C`, `-100..=+100%`, center `64`).
    pub control_depth_1: u8,
    /// EFX Control Source 2 (`40 03 1D`, default `0` = Off).
    pub control_source_2: u8,
    /// EFX Control Depth 2 (`40 03 1E`, `-100..=+100%`, center `64`).
    pub control_depth_2: u8,
    /// EFX Send EQ Switch (`40 03 1F`, default `true` = ON).
    pub send_eq_switch: bool,
}

impl Default for EfxState {
    fn default() -> Self {
        Self {
            type_msb: 0x00,
            type_lsb: 0x00,
            params: [0u8; 20],
            send_to_reverb: 40,
            send_to_chorus: 0,
            send_to_delay: 0,
            control_source_1: 0,
            control_depth_1: 64,
            control_source_2: 0,
            control_depth_2: 64,
            send_eq_switch: true,
        }
    }
}

/// Complete Roland SC-88Pro state snapshot (16 parts on Port A, ready for future Port B).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sc88ProState {
    /// Roland SysEx Device ID (`0x10` default, range `0x00..=0x1F`).
    pub device_id: u8,
    /// Logical MIDI output port (`0` = Port A, `1` = Port B for future 32-part mode).
    pub port: u8,
    /// Currently focused 0-indexed part (`0..=15`) for context encoder banks.
    pub selected_part: u8,
    /// 16 multi-timbral parts.
    pub parts: [PartState; 16],
    /// Global Reverb state.
    #[serde(default)]
    pub reverb: ReverbState,
    /// Global Chorus state.
    #[serde(default)]
    pub chorus: ChorusState,
    /// Global Delay state.
    #[serde(default)]
    pub delay: DelayState,
    /// Global 2-band Equalizer state.
    #[serde(default)]
    pub eq: EqState,
    /// Insertion Effect (EFX) state.
    #[serde(default)]
    pub efx: EfxState,
    /// System Mode Set (`00 00 7F`: `false` = MODE-1 Single Module, `true` = MODE-2 Double Module).
    /// When active, Global 2-Band EQ and Global Delay are bypassed by SC-88Pro hardware.
    #[serde(default)]
    pub double_module_mode: bool,
    /// Accept incoming Roland GS `DT1` SysEx regardless of Device ID (`true` for `.syx` imports & plug-and-play RX).
    #[serde(default = "default_true")]
    pub omni_device_rx: bool,
    /// Sparse per-note Drum Setup overrides (`41 m1 rr .. 41 m9 rr`) for Map 1 (`[0]`) and Map 2 (`[1]`).
    #[serde(default)]
    pub drum_maps: [BTreeMap<u8, DrumNoteParams>; 2],
    /// Focused Drum Map index (`0` = Map 1, `1` = Map 2) for Drum Editor & context encoder bank.
    #[serde(default)]
    pub selected_drum_map: u8,
    /// Focused MIDI drum note (`0..=127`, default `36` = Kick) for Drum Editor & context encoder bank.
    #[serde(default = "default_selected_drum_note")]
    pub selected_drum_note: u8,
    /// Verbatim `.syx` raw capture handle for bulk dump archiving.
    #[serde(skip)]
    pub syx_capture: SyxCaptureHandle,
}

fn default_selected_drum_note() -> u8 {
    36
}

impl Default for Sc88ProState {
    fn default() -> Self {
        Self {
            device_id: DEFAULT_DEVICE_ID,
            port: 0,
            selected_part: 0,
            parts: std::array::from_fn(|i| PartState::default_for_part(i as u8)),
            reverb: ReverbState::default(),
            chorus: ChorusState::default(),
            delay: DelayState::default(),
            eq: EqState::default(),
            efx: EfxState::default(),
            double_module_mode: false,
            omni_device_rx: true,
            drum_maps: [BTreeMap::new(), BTreeMap::new()],
            selected_drum_map: 0,
            selected_drum_note: 36,
            syx_capture: SyxCaptureHandle::default(),
        }
    }
}
