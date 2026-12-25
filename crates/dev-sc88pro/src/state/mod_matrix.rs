//! Per-part Roland GS Modulation Matrix (`40 2x 00..5A`) and CC1/CC2 controller numbers.

use serde::{Deserialize, Serialize};

pub(super) fn default_cc1_num() -> u8 {
    16
}

pub(super) fn default_cc2_num() -> u8 {
    17
}

pub(super) fn default_mod_cells() -> [[u8; 11]; 6] {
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
