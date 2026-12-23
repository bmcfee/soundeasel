//! Embedded Yamaha Reface CS / DX parameter and FM algorithm catalogs.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Deserialize;

const CS_PARAMS_JSON: &str = include_str!("../../../data/reface/cs_params.json");
const DX_PARAMS_JSON: &str = include_str!("../../../data/reface/dx_params.json");
const DX_ALGORITHMS_JSON: &str = include_str!("../../../data/reface/dx_algorithms.json");

#[derive(Clone, Debug, Deserialize)]
pub struct CcStepRange {
    pub value: u8,
    pub label: String,
    pub transmitted: Option<u8>,
    pub recognized_min: u8,
    pub recognized_max: u8,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RefaceParamEntry {
    pub name: String,
    pub address: [u8; 3],
    pub size: u8,
    pub offset_in_block: u8,
    pub min: u8,
    pub max: u8,
    #[serde(default)]
    pub reserved: bool,
    pub control_kind: String,
    #[serde(default)]
    pub default: Option<u8>,
    #[serde(default)]
    pub enum_labels: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub midi_cc: Option<u8>,
    #[serde(default)]
    pub cc_ranges: Option<Vec<CcStepRange>>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct CsOscLabels {
    pub name: String,
    pub texture: String,
    pub mod_label: Option<String>,
    #[serde(rename = "mod")]
    pub mod_text: String,
    pub lfo_osc: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct CsEffectLabels {
    pub name: String,
    pub depth: String,
    pub rate: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct CsParamCatalog {
    pub device: String,
    pub manufacturer_id: u8,
    pub group_id: [u8; 2],
    pub model_id: u8,
    pub system_parameters: Vec<RefaceParamEntry>,
    pub tone_generator_parameters: Vec<RefaceParamEntry>,
    pub osc_type_labels: BTreeMap<String, CsOscLabels>,
    pub effect_type_labels: BTreeMap<String, CsEffectLabels>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DxEffectTypeMeta {
    pub code: String,
    pub name: String,
    pub param1: String,
    pub param2: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DxControlChangeEntry {
    pub cc: u8,
    pub name: String,
    pub block: String,
    pub operator: Option<u8>,
    pub address: [u8; 3],
    pub offset_in_block: u8,
    #[serde(default)]
    pub min: Option<u8>,
    #[serde(default)]
    pub max: Option<u8>,
    #[serde(default)]
    pub cc_ranges: Option<Vec<CcStepRange>>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DxParamCatalog {
    pub device: String,
    pub manufacturer_id: u8,
    pub group_id: [u8; 2],
    pub model_id: u8,
    pub system_parameters: Vec<RefaceParamEntry>,
    pub voice_common_parameters: Vec<RefaceParamEntry>,
    pub operator_parameters: Vec<RefaceParamEntry>,
    pub control_changes: Vec<DxControlChangeEntry>,
    pub effect_types: BTreeMap<String, DxEffectTypeMeta>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DxAlgorithm {
    /// 1-based algorithm number (`1..=12`).
    pub id: u8,
    pub name: String,
    pub description: String,
    /// 1-based carrier operator indices (`1..=4`).
    pub carriers: Vec<u8>,
    /// Directed `[modulator, target]` edges (1-based `1..=4`).
    pub edges: Vec<[u8; 2]>,
    /// Normalized `[x, y]` coordinates in `0.0..=1.0` keyed by `"1".."4"`.
    pub layout: BTreeMap<String, [f32; 2]>,
}

impl DxAlgorithm {
    /// Returns `true` if 1-based operator `op_1based` (`1..=4`) is a carrier.
    #[inline]
    pub fn is_carrier(&self, op_1based: u8) -> bool {
        self.carriers.contains(&op_1based)
    }

    /// Returns normalized `(x, y)` coordinates for 1-based operator `op_1based`.
    pub fn pos(&self, op_1based: u8) -> [f32; 2] {
        let key = op_1based.to_string();
        self.layout.get(&key).copied().unwrap_or([0.5, 0.5])
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct DxAlgorithmCatalog {
    pub device: String,
    pub operator_count: u8,
    pub all_operators_have_feedback: bool,
    pub algorithms: Vec<DxAlgorithm>,
}

static CS_CATALOG: OnceLock<CsParamCatalog> = OnceLock::new();
static DX_CATALOG: OnceLock<DxParamCatalog> = OnceLock::new();
static DX_ALGORITHMS: OnceLock<DxAlgorithmCatalog> = OnceLock::new();

/// Returns the lazily deserialized Yamaha Reface CS parameter catalog.
pub fn cs_catalog() -> &'static CsParamCatalog {
    CS_CATALOG.get_or_init(|| {
        serde_json::from_str(CS_PARAMS_JSON).expect("embedded data/reface/cs_params.json is valid")
    })
}

/// Returns the lazily deserialized Yamaha Reface DX parameter catalog.
pub fn dx_catalog() -> &'static DxParamCatalog {
    DX_CATALOG.get_or_init(|| {
        serde_json::from_str(DX_PARAMS_JSON).expect("embedded data/reface/dx_params.json is valid")
    })
}

/// Returns the lazily deserialized Yamaha Reface DX 12-algorithm catalog.
pub fn dx_algorithms() -> &'static DxAlgorithmCatalog {
    DX_ALGORITHMS.get_or_init(|| {
        serde_json::from_str(DX_ALGORITHMS_JSON)
            .expect("embedded data/reface/dx_algorithms.json is valid")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_reface_catalogs_load_cleanly() {
        let cs = cs_catalog();
        assert_eq!(cs.model_id, 0x03);
        assert_eq!(cs.osc_type_labels.len(), 5);
        assert_eq!(cs.effect_type_labels.len(), 5);

        let dx = dx_catalog();
        assert_eq!(dx.model_id, 0x05);
        assert_eq!(dx.effect_types.len(), 8);
        assert_eq!(dx.control_changes.len(), 25);

        let algos = dx_algorithms();
        assert_eq!(algos.algorithms.len(), 12);
        for (i, a) in algos.algorithms.iter().enumerate() {
            assert_eq!(a.id, (i + 1) as u8);
            assert!(!a.carriers.is_empty());
        }
    }
}
