//! Embedded Roland SC-88Pro Appendix datasets (`data/sc88pro/*.json`).

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

const TONES_JSON: &str = include_str!("../../../data/sc88pro/tones.json");
const DRUMS_JSON: &str = include_str!("../../../data/sc88pro/drums.json");
const EFX_JSON: &str = include_str!("../../../data/sc88pro/efx.json");
const GS_PARAMS_JSON: &str = include_str!("../../../data/sc88pro/gs_params.json");
const PRESET_PATCHES_JSON: &str = include_str!("../../../data/sc88pro/preset_patches.json");

/// Roland SC-88Pro tone / drum sound map (selected via Bank Select LSB CC#32).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
pub enum ToneMap {
    #[default]
    #[serde(rename = "sc88pro")]
    Sc88Pro,
    #[serde(rename = "sc88")]
    Sc88,
    #[serde(rename = "sc55")]
    Sc55,
}

impl ToneMap {
    /// Returns the CC#32 (Bank Select LSB) value for this map:
    /// `3` = SC-88Pro (Native), `2` = SC-88, `1` = SC-55.
    #[inline]
    pub const fn bank_lsb(self) -> u8 {
        match self {
            Self::Sc88Pro => 3,
            Self::Sc88 => 2,
            Self::Sc55 => 1,
        }
    }

    /// Converts a CC#32 (Bank Select LSB) byte into a [`ToneMap`].
    #[inline]
    pub const fn from_bank_lsb(lsb: u8) -> Option<Self> {
        match lsb {
            3 => Some(Self::Sc88Pro),
            2 => Some(Self::Sc88),
            1 => Some(Self::Sc55),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct ToneCounts {
    pub total_entries: usize,
    pub unique_sounds: usize,
    pub by_map: BTreeMap<String, usize>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ToneEntry {
    pub map: ToneMap,
    pub bank_msb: u8,
    pub bank_lsb: u8,
    pub program: u8,
    pub name: String,
    pub instrument_category: String,
    pub voices: u8,
    pub legato: bool,
    pub percussive: bool,
    pub same_as_map: Option<String>,
    pub is_unique_sound: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ToneCatalog {
    pub device: String,
    pub source: String,
    pub source_pages: String,
    pub counts: ToneCounts,
    pub tones: Vec<ToneEntry>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DrumCounts {
    pub total_entries: usize,
    pub unique_drum_sets: usize,
    pub by_map: BTreeMap<String, usize>,
    pub default_gs_drum_notes: usize,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DrumSetEntry {
    pub map: ToneMap,
    pub bank_lsb: u8,
    pub program: u8,
    pub name: String,
    pub same_as_map: Option<String>,
    pub is_unique: bool,
    pub random_variation: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DrumNoteEntry {
    pub note: u8,
    pub name: String,
    pub voices: u8,
    pub exc_group: Option<u8>,
    pub scope: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DrumCatalog {
    pub device: String,
    pub source: String,
    pub source_pages: String,
    pub counts: DrumCounts,
    pub drum_sets: Vec<DrumSetEntry>,
    pub default_gs_drum_notes: Vec<DrumNoteEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EfxControlKind {
    Range,
    Enum,
    Toggle,
}

#[derive(Clone, Debug, Deserialize)]
pub struct EfxThru {
    pub index: u8,
    pub type_msb: u8,
    pub type_lsb: u8,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct EfxDataTable {
    pub id: u8,
    pub name: String,
    pub unit: Option<String>,
    pub min: u8,
    pub max: u8,
    pub values: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct EfxParameter {
    pub param_index: u8,
    pub roland_address_lsb: u8,
    pub name: String,
    pub control_kind: EfxControlKind,
    pub min: u8,
    pub max: u8,
    pub default: u8,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub display_formula: Option<String>,
    #[serde(default)]
    pub data_table_id: Option<u8>,
    #[serde(default)]
    pub enum_labels: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub efx_control: Option<u8>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct EfxAlgorithm {
    pub index: u8,
    pub type_msb: u8,
    pub type_lsb: u8,
    pub name: String,
    pub category: String,
    pub parameters: Vec<EfxParameter>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct EfxCatalog {
    pub device: String,
    pub source: String,
    pub source_pages: String,
    pub thru: EfxThru,
    pub data_tables: BTreeMap<String, EfxDataTable>,
    pub algorithms: Vec<EfxAlgorithm>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum GsDefaultValue {
    Single(u8),
    Bytes(Vec<u8>),
}

#[derive(Clone, Debug, Deserialize)]
pub struct GsParamEntry {
    pub address_hex: String,
    pub address_bytes: [u8; 3],
    #[serde(default)]
    pub address_template_vars: Option<BTreeMap<String, u8>>,
    pub size: usize,
    pub size_bytes: [u8; 3],
    pub name: String,
    pub min: u8,
    pub max: u8,
    pub default: Option<GsDefaultValue>,
    pub bipolar_center: Option<u8>,
    pub generation: String,
    pub description: String,
    #[serde(default)]
    pub nibblized: Option<bool>,
    #[serde(default)]
    pub raw_range_hex: Option<String>,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub enum_labels: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub default_notes: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct GsParamSections {
    pub patch_common: Vec<GsParamEntry>,
    pub reverb: Vec<GsParamEntry>,
    pub chorus: Vec<GsParamEntry>,
    pub delay: Vec<GsParamEntry>,
    pub eq: Vec<GsParamEntry>,
    pub efx: Vec<GsParamEntry>,
    pub patch_part: Vec<GsParamEntry>,
    pub patch_part_controllers: Vec<GsParamEntry>,
    pub patch_part_extensions: Vec<GsParamEntry>,
    pub drum_part: Vec<GsParamEntry>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DelayTimeRange {
    pub min_byte: u8,
    pub max_byte: u8,
    pub min_ms: f32,
    pub max_ms: f32,
    pub resolution_ms: f32,
}

#[derive(Clone, Debug, Deserialize)]
pub struct BulkDumpRequestEntry {
    pub id: String,
    pub name: String,
    pub address_bytes: [u8; 3],
    pub size_bytes: [u8; 3],
    pub packet_count: usize,
    pub description: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct GsParamCatalog {
    pub device: String,
    pub source: String,
    pub source_pages: String,
    pub model_id: u8,
    pub manufacturer_id: u8,
    pub port_b_address_msb: u8,
    pub sections: GsParamSections,
    pub delay_time_center_table: Vec<DelayTimeRange>,
    #[serde(default)]
    pub bulk_dump_requests: Vec<BulkDumpRequestEntry>,
}

/// Voice assignment inside a factory [`PresetPatchEntry`].
#[derive(Clone, Debug, Deserialize)]
pub struct PresetPatchLayer {
    pub map: ToneMap,
    pub bank_msb: u8,
    pub program: u8,
    pub is_rhythm: bool,
    pub instrument: String,
}

/// One of the 128 SC-88Pro Factory Preset Patches (`docs/SC-88PRO_OM.pdf` pp. 188–189).
#[derive(Clone, Debug, Deserialize)]
pub struct PresetPatchEntry {
    pub index: u8,
    pub name: String,
    pub map: ToneMap,
    pub bank_msb: u8,
    pub program: u8,
    pub is_rhythm: bool,
    pub instrument: String,
    pub part2: Option<PresetPatchLayer>,
    pub efx_index: Option<u8>,
    pub efx_name: Option<String>,
}

/// Complete deserialized Roland SC-88Pro Appendix catalog.
#[derive(Clone, Debug)]
pub struct Sc88ProCatalog {
    pub tones: ToneCatalog,
    pub drums: DrumCatalog,
    pub efx: EfxCatalog,
    pub gs_params: GsParamCatalog,
    pub preset_patches: Vec<PresetPatchEntry>,
}

impl Sc88ProCatalog {
    fn load() -> Self {
        let tones: ToneCatalog =
            serde_json::from_str(TONES_JSON).expect("embedded tones.json must be valid");
        let drums: DrumCatalog =
            serde_json::from_str(DRUMS_JSON).expect("embedded drums.json must be valid");
        let efx: EfxCatalog =
            serde_json::from_str(EFX_JSON).expect("embedded efx.json must be valid");
        let gs_params: GsParamCatalog =
            serde_json::from_str(GS_PARAMS_JSON).expect("embedded gs_params.json must be valid");
        let preset_patches: Vec<PresetPatchEntry> = serde_json::from_str(PRESET_PATCHES_JSON)
            .expect("embedded preset_patches.json must be valid");
        Self {
            tones,
            drums,
            efx,
            gs_params,
            preset_patches,
        }
    }

    /// Finds a factory Preset Patch by 1-based index (`1..=128`).
    pub fn find_preset_patch(&self, index: u8) -> Option<&PresetPatchEntry> {
        self.preset_patches.iter().find(|p| p.index == index)
    }

    /// Finds a preset tone by `(map, bank_msb, program)`.
    pub fn find_tone(&self, map: ToneMap, bank_msb: u8, program: u8) -> Option<&ToneEntry> {
        self.tones
            .tones
            .iter()
            .find(|t| t.map == map && t.bank_msb == bank_msb && t.program == program)
    }

    /// Looks up `(bank_msb, program)` across all three sound maps in `[SC-55, SC-88, SC-88Pro]` order.
    pub fn find_tone_across_maps(&self, bank_msb: u8, program: u8) -> [Option<&ToneEntry>; 3] {
        [
            self.find_tone(ToneMap::Sc55, bank_msb, program),
            self.find_tone(ToneMap::Sc88, bank_msb, program),
            self.find_tone(ToneMap::Sc88Pro, bank_msb, program),
        ]
    }

    /// Finds a preset drum set by `(map, program)`.
    pub fn find_drum_set(&self, map: ToneMap, program: u8) -> Option<&DrumSetEntry> {
        self.drums
            .drum_sets
            .iter()
            .find(|d| d.map == map && d.program == program)
    }

    /// Looks up a drum set `program` across all three sound maps in `[SC-55, SC-88, SC-88Pro]` order.
    pub fn find_drum_set_across_maps(&self, program: u8) -> [Option<&DrumSetEntry>; 3] {
        [
            self.find_drum_set(ToneMap::Sc55, program),
            self.find_drum_set(ToneMap::Sc88, program),
            self.find_drum_set(ToneMap::Sc88Pro, program),
        ]
    }

    /// Finds the default GS drum instrument entry for MIDI note `note` (`0..=127`).
    pub fn find_drum_note(&self, note: u8) -> Option<&DrumNoteEntry> {
        self.drums
            .default_gs_drum_notes
            .iter()
            .find(|n| n.note == note)
    }

    /// Finds an EFX algorithm by `(type_msb, type_lsb)`.
    pub fn find_efx_by_type(&self, type_msb: u8, type_lsb: u8) -> Option<&EfxAlgorithm> {
        self.efx
            .algorithms
            .iter()
            .find(|a| a.type_msb == type_msb && a.type_lsb == type_lsb)
    }

    /// Finds an EFX algorithm by its 1-based manual index (`1..=64`).
    pub fn find_efx_by_index(&self, index: u8) -> Option<&EfxAlgorithm> {
        self.efx.algorithms.iter().find(|a| a.index == index)
    }
}

/// Returns the lazily deserialized static SC-88Pro catalog.
pub fn catalog() -> &'static Sc88ProCatalog {
    static CATALOG: OnceLock<Sc88ProCatalog> = OnceLock::new();
    CATALOG.get_or_init(Sc88ProCatalog::load)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_catalog_deserializes_with_expected_counts() {
        let cat = catalog();
        assert_eq!(cat.tones.counts.unique_sounds, 1117);
        assert_eq!(cat.tones.tones.len(), 1610);
        assert_eq!(cat.drums.counts.unique_drum_sets, 42);
        assert_eq!(cat.drums.drum_sets.len(), 49);
        assert_eq!(cat.efx.algorithms.len(), 64);
        assert_eq!(cat.gs_params.model_id, 0x42);
        assert_eq!(cat.gs_params.manufacturer_id, 0x41);
        assert_eq!(cat.preset_patches.len(), 128);
        assert_eq!(cat.find_preset_patch(1).unwrap().name, "RB STRAT");
        assert_eq!(cat.find_preset_patch(128).unwrap().name, "EPILOGUE");

        // Spot check lookup helpers
        let euro_pf = cat.find_tone(ToneMap::Sc88Pro, 16, 0).unwrap();
        assert_eq!(euro_pf.name, "European Pf");
        assert_eq!(euro_pf.bank_lsb, 3);

        let phaser = cat.find_efx_by_type(0x01, 0x20).unwrap();
        assert_eq!(phaser.name, "Phaser");
        assert_eq!(phaser.index, 7);
    }

    #[test]
    fn cross_map_lookup_finds_matching_tones_across_sc55_sc88_sc88pro() {
        let cat = catalog();

        // (0, 0): present in all 3 maps
        let [t55, t88, tpro] = cat.find_tone_across_maps(0, 0);
        assert_eq!(t55.unwrap().name, "Piano 1");
        assert_eq!(t88.unwrap().name, "Piano 1");
        assert_eq!(tpro.unwrap().name, "Piano 1");

        // (16, 0): present in all 3 maps with distinct SC-88Pro variation name
        let [t55, t88, tpro] = cat.find_tone_across_maps(16, 0);
        assert_eq!(t55.unwrap().name, "Piano 1d");
        assert_eq!(t88.unwrap().name, "Piano 1d");
        assert_eq!(tpro.unwrap().name, "European Pf");

        // (24, 0): SC-88Pro only
        let [t55, t88, tpro] = cat.find_tone_across_maps(24, 0);
        assert!(t55.is_none());
        assert!(t88.is_none());
        assert_eq!(tpro.unwrap().name, "Piano + Str.");

        // (127, 0): SC-55 only (CM-64 bank)
        let [t55, t88, tpro] = cat.find_tone_across_maps(127, 0);
        assert_eq!(t55.unwrap().name, "Acou Piano1");
        assert!(t88.is_none());
        assert!(tpro.is_none());
    }
}
