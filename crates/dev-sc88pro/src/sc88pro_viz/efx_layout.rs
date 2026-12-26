//! Pure, GUI-independent EFX stage grouping and visual parameter-order descriptors.
//!
//! Shared between the EFX pedalboard UI and [`crate::Sc88Pro::context_bank`] so
//! Launchkey knobs `B1..B8` strictly follow top-to-bottom, left-to-right visual order.

use crate::data::{EfxAlgorithm, EfxControlKind, EfxParameter};

/// Visual stage card metadata for one SC-88Pro EFX algorithm stage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EfxStageDescriptor {
    pub title: String,
    pub has_bypass: bool,
    pub param_indices: Vec<u8>,
}

/// Detects the SC-88Pro hardware sub-module prefix for a multi-FX parameter name.
pub fn detect_efx_module_prefix(name: &str) -> &'static str {
    if name.starts_with("OD1 ") {
        "OD1"
    } else if name.starts_with("OD2 ") {
        "OD2"
    } else if name.starts_with("Cmp ") {
        "Cmp"
    } else if name.starts_with("Wah ") {
        "Wah"
    } else if name.starts_with("AW ") {
        "AW"
    } else if name.starts_with("OD ") {
        "OD"
    } else if name.starts_with("DS ") {
        "DS"
    } else if name.starts_with("EH ") {
        "EH"
    } else if name.starts_with("RM ") {
        "RM"
    } else if name.starts_with("EQ ") {
        "EQ"
    } else if name.starts_with("PS ") {
        "PS"
    } else if name.starts_with("PH ") {
        "PH"
    } else if name.starts_with("CF ") {
        "CF"
    } else if name.starts_with("Cho ") {
        "Cho"
    } else if name.starts_with("FL ") {
        "FL"
    } else if name.starts_with("RT ") {
        "RT"
    } else if name.starts_with("TP ") {
        "TP"
    } else if name.starts_with("Dly ") {
        "Dly"
    } else {
        "OUT"
    }
}

/// Groups `params` cleanly in DSP chain order by hardware module prefix.
pub fn group_efx_params_by_module<'a>(
    params: &'a [EfxParameter],
) -> Vec<(&'static str, Vec<&'a EfxParameter>)> {
    let mut groups: Vec<(&'static str, Vec<&'a EfxParameter>)> = Vec::new();
    for p in params {
        let key = detect_efx_module_prefix(&p.name);
        if let Some(existing) = groups.iter_mut().find(|(k, _)| *k == key) {
            existing.1.push(p);
        } else {
            groups.push((key, vec![p]));
        }
    }
    groups
}

/// Returns `true` when `name` is a post-effect Tone/Mix/Pan/Level parameter.
pub fn is_efx_post_eq_or_output(name: &str) -> bool {
    matches!(
        name,
        "Low Gain" | "Hi Gain" | "Balance" | "Pan" | "EFX Pan" | "Level"
    )
}

fn module_display_title(key: &str) -> &'static str {
    match key {
        "Cmp" => "COMPRESSOR",
        "Wah" => "WAH",
        "AW" => "AUTO WAH",
        "OD" => "OVERDRIVE",
        "OD1" => "DRIVE 1",
        "OD2" => "DRIVE 2",
        "DS" => "DISTORTION",
        "EH" => "ENHANCER",
        "RM" => "RING MOD",
        "EQ" => "EQUALIZER",
        "PS" => "PITCH SHIFT",
        "PH" => "PHASER",
        "CF" => "CHORUS / FLG",
        "Cho" => "CHORUS",
        "FL" => "FLANGER",
        "RT" => "ROTARY",
        "TP" => "TREM / PAN",
        "Dly" => "DELAY",
        _ => "TONE & OUT",
    }
}

fn discrete_then_continuous_indices(params: &[&EfxParameter]) -> Vec<u8> {
    let mut out = Vec::with_capacity(params.len());
    for p in params {
        if !matches!(p.control_kind, EfxControlKind::Range) {
            out.push(p.param_index);
        }
    }
    for p in params {
        if matches!(p.control_kind, EfxControlKind::Range) {
            out.push(p.param_index);
        }
    }
    out
}

fn rotary_visual_indices(params: &[&EfxParameter]) -> Vec<u8> {
    let mut out = Vec::with_capacity(params.len());
    let mut low = Vec::new();
    let mut hi = Vec::new();
    let mut other_knobs = Vec::new();

    for &p in params {
        let short = p.name.strip_prefix("RT ").unwrap_or(&p.name);
        if !matches!(p.control_kind, EfxControlKind::Range) {
            out.push(p.param_index);
        } else if short.starts_with("L ") || short.starts_with("Lo ") {
            low.push(p.param_index);
        } else if short.starts_with("H ") || short.starts_with("Hi ") {
            hi.push(p.param_index);
        } else {
            other_knobs.push(p.param_index);
        }
    }
    out.extend(low);
    out.extend(hi);
    out.extend(other_knobs);
    out
}

/// Returns ordered visual stage descriptors for `algo` matching the EFX pedalboard renderer.
pub fn efx_stage_descriptors(algo: &EfxAlgorithm) -> Vec<EfxStageDescriptor> {
    let find_idx = |name: &str| {
        algo.parameters
            .iter()
            .find(|p| p.name == name)
            .map(|p| p.param_index)
    };
    let collect_opt =
        |names: &[&str]| -> Vec<u8> { names.iter().filter_map(|&n| find_idx(n)).collect() };

    match (algo.type_msb, algo.type_lsb) {
        (0x01, 0x00) => vec![
            EfxStageDescriptor {
                title: "LOW SHELF".to_string(),
                has_bypass: false,
                param_indices: collect_opt(&["Low Freq", "Low Gain"]),
            },
            EfxStageDescriptor {
                title: "MID 1".to_string(),
                has_bypass: false,
                param_indices: collect_opt(&["M1 Q", "M1 Freq", "M1 Gain"]),
            },
            EfxStageDescriptor {
                title: "MID 2".to_string(),
                has_bypass: false,
                param_indices: collect_opt(&["M2 Q", "M2 Freq", "M2 Gain"]),
            },
            EfxStageDescriptor {
                title: "HIGH SHELF".to_string(),
                has_bypass: false,
                param_indices: collect_opt(&["Hi Freq", "Hi Gain"]),
            },
            EfxStageDescriptor {
                title: "OUTPUT".to_string(),
                has_bypass: false,
                param_indices: collect_opt(&["Level"]),
            },
        ],
        (0x01, 0x01) => vec![
            EfxStageDescriptor {
                title: "8-BAND GRAPHIC EQ".to_string(),
                has_bypass: false,
                param_indices: collect_opt(&[
                    "Band 1", "Band 2", "Band 3", "Band 4", "Band 5", "Band 6", "Band 7", "Band 8",
                ]),
            },
            EfxStageDescriptor {
                title: "SHAPE & OUTPUT".to_string(),
                has_bypass: false,
                param_indices: collect_opt(&["Width", "Pan", "Level"]),
            },
        ],
        (0x01, 0x21) => {
            let filter_env: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| {
                    matches!(
                        p.name.as_str(),
                        "Fil Type" | "Polarity" | "Sens" | "Manual" | "Peak"
                    )
                })
                .collect();
            let lfo: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| matches!(p.name.as_str(), "Rate" | "Depth"))
                .collect();
            let out: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| is_efx_post_eq_or_output(&p.name))
                .collect();
            vec![
                EfxStageDescriptor {
                    title: "FILTER & ENVELOPE".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&filter_env),
                },
                EfxStageDescriptor {
                    title: "AUTO LFO".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&lfo),
                },
                EfxStageDescriptor {
                    title: "TONE & OUTPUT".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&out),
                },
            ]
        }
        (0x01, 0x22) => {
            let low_params: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| p.name.starts_with("Low ") && p.name != "Low Gain")
                .collect();
            let hi_params: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| p.name.starts_with("Hi ") && p.name != "Hi Gain")
                .collect();
            let motor_out: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| {
                    matches!(p.name.as_str(), "Speed" | "Separate")
                        || is_efx_post_eq_or_output(&p.name)
                })
                .collect();
            vec![
                EfxStageDescriptor {
                    title: "WOOFER (LOW ROTOR)".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&low_params),
                },
                EfxStageDescriptor {
                    title: "HORN (HIGH ROTOR)".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&hi_params),
                },
                EfxStageDescriptor {
                    title: "MOTOR, EQ & OUT".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&motor_out),
                },
            ]
        }
        (0x01, 0x40) => {
            let core: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| matches!(p.name.as_str(), "Pre Dly" | "Rate" | "Depth"))
                .collect();
            let dev: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| p.name.ends_with(" Dev"))
                .collect();
            let out: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| is_efx_post_eq_or_output(&p.name))
                .collect();
            vec![
                EfxStageDescriptor {
                    title: "CHORUS CORE".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&core),
                },
                EfxStageDescriptor {
                    title: "6-VOICE SPREAD".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&dev),
                },
                EfxStageDescriptor {
                    title: "TONE & OUTPUT".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&out),
                },
            ]
        }
        (0x01, 0x41) => {
            let cho_p: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| matches!(p.name.as_str(), "Pre Dly" | "Cho Rate" | "Cho Depth"))
                .collect();
            let trem_p: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| p.name.starts_with("Trem "))
                .collect();
            let out_p: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| is_efx_post_eq_or_output(&p.name))
                .collect();
            vec![
                EfxStageDescriptor {
                    title: "CHORUS".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&cho_p),
                },
                EfxStageDescriptor {
                    title: "TREMOLO".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&trem_p),
                },
                EfxStageDescriptor {
                    title: "TONE & OUTPUT".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&out_p),
                },
            ]
        }
        (0x01, 0x51) => {
            let dly_p: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| !p.name.starts_with("Mod ") && !is_efx_post_eq_or_output(&p.name))
                .collect();
            let mod_p: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| p.name.starts_with("Mod "))
                .collect();
            let out_p: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| is_efx_post_eq_or_output(&p.name))
                .collect();
            vec![
                EfxStageDescriptor {
                    title: "DELAY & FEEDBACK".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&dly_p),
                },
                EfxStageDescriptor {
                    title: "MODULATION".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&mod_p),
                },
                EfxStageDescriptor {
                    title: "TONE & OUTPUT".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&out_p),
                },
            ]
        }
        (0x01, 0x52 | 0x53 | 0x57) => {
            let tap_times: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| p.name.starts_with("Dly Tm "))
                .collect();
            let tap_levels: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| p.name.starts_with("Dly Lev "))
                .collect();
            let rest: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| !p.name.starts_with("Dly Tm ") && !p.name.starts_with("Dly Lev "))
                .collect();
            let mut tap_indices: Vec<u8> = tap_times.iter().map(|p| p.param_index).collect();
            tap_indices.extend(tap_levels.iter().map(|p| p.param_index));
            vec![
                EfxStageDescriptor {
                    title: "DELAY TAPS (TIME / LEVEL)".to_string(),
                    has_bypass: false,
                    param_indices: tap_indices,
                },
                EfxStageDescriptor {
                    title: "FEEDBACK, EQ & OUT".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&rest),
                },
            ]
        }
        (0x01, 0x60) => {
            let v1: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| p.name.ends_with(" 1"))
                .collect();
            let v2: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| p.name.ends_with(" 2"))
                .collect();
            let rest: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| !p.name.ends_with(" 1") && !p.name.ends_with(" 2"))
                .collect();
            vec![
                EfxStageDescriptor {
                    title: "PITCH VOICE A".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&v1),
                },
                EfxStageDescriptor {
                    title: "PITCH VOICE B".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&v2),
                },
                EfxStageDescriptor {
                    title: "MODE, MIX & OUT".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&rest),
                },
            ]
        }
        (0x01, 0x73) => {
            let mut buckets: [(&str, Vec<&EfxParameter>); 6] = [
                ("DEGRADER & FILTER", Vec::new()),
                ("RADIO DETUNE", Vec::new()),
                ("WHITE / PINK NOISE", Vec::new()),
                ("VINYL DISC NOISE", Vec::new()),
                ("AC HUM", Vec::new()),
                ("MIX, EQ & OUT", Vec::new()),
            ];
            for p in &algo.parameters {
                let idx = if p.name.starts_with("R.") {
                    1
                } else if p.name.starts_with("W/P") {
                    2
                } else if p.name.starts_with("Disc") {
                    3
                } else if p.name.starts_with("Hum") {
                    4
                } else if is_efx_post_eq_or_output(&p.name)
                    || p.name == "M/S"
                    || p.name == "Pan(Mono)"
                {
                    5
                } else {
                    0
                };
                buckets[idx].1.push(p);
            }
            buckets
                .into_iter()
                .filter(|(_, ps)| !ps.is_empty())
                .map(|(title, ps)| EfxStageDescriptor {
                    title: title.to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&ps),
                })
                .collect()
        }
        (0x02 | 0x04 | 0x05, _) => {
            let mut modules = group_efx_params_by_module(&algo.parameters);
            let single_master_level = modules
                .last()
                .filter(|(k, ps)| *k == "OUT" && ps.len() == 1 && ps[0].name == "Level")
                .map(|(_, ps)| ps[0]);
            if single_master_level.is_some() {
                modules.pop();
            }

            let mut stages: Vec<EfxStageDescriptor> = modules
                .into_iter()
                .map(|(key, params)| {
                    let sw_param = params
                        .iter()
                        .copied()
                        .find(|p| p.name.ends_with(" Sw") && !p.name.contains("Amp Sw"));
                    let body_params: Vec<&EfxParameter> = params
                        .iter()
                        .copied()
                        .filter(|p| sw_param.is_none_or(|sw| sw.param_index != p.param_index))
                        .collect();
                    let mut indices = Vec::with_capacity(params.len());
                    if let Some(sw) = sw_param {
                        indices.push(sw.param_index);
                    }
                    if key == "RT" {
                        indices.extend(rotary_visual_indices(&body_params));
                    } else {
                        indices.extend(discrete_then_continuous_indices(&body_params));
                    }
                    EfxStageDescriptor {
                        title: module_display_title(key).to_string(),
                        has_bypass: sw_param.is_some(),
                        param_indices: indices,
                    }
                })
                .collect();

            if let Some(lvl) = single_master_level {
                stages.push(EfxStageDescriptor {
                    title: "OUT".to_string(),
                    has_bypass: false,
                    param_indices: vec![lvl.param_index],
                });
            }
            stages
        }
        (0x11, _) => {
            let modules = group_efx_params_by_module(&algo.parameters);
            let mut path_modules = Vec::new();
            let mut master_out = Vec::new();
            for (key, params) in modules {
                if key == "OUT" {
                    master_out.extend(params);
                } else {
                    path_modules.push((key, params));
                }
            }
            let mut stages: Vec<EfxStageDescriptor> = path_modules
                .into_iter()
                .enumerate()
                .map(|(lane_idx, (key, params))| {
                    let title = format!(
                        "PATH {} — {}",
                        if lane_idx == 0 { "A" } else { "B" },
                        module_display_title(key)
                    );
                    let indices = if key == "RT" {
                        rotary_visual_indices(&params)
                    } else {
                        discrete_then_continuous_indices(&params)
                    };
                    EfxStageDescriptor {
                        title,
                        has_bypass: false,
                        param_indices: indices,
                    }
                })
                .collect();
            if !master_out.is_empty() {
                stages.push(EfxStageDescriptor {
                    title: "MASTER OUT".to_string(),
                    has_bypass: false,
                    param_indices: discrete_then_continuous_indices(&master_out),
                });
            }
            stages
        }
        _ => {
            let main_params: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| !is_efx_post_eq_or_output(&p.name))
                .collect();
            let out_params: Vec<&EfxParameter> = algo
                .parameters
                .iter()
                .filter(|p| is_efx_post_eq_or_output(&p.name))
                .collect();

            if algo.parameters.len() <= 8 {
                let mut indices = Vec::with_capacity(algo.parameters.len());
                for p in main_params.iter().chain(out_params.iter()) {
                    if !matches!(p.control_kind, EfxControlKind::Range) {
                        indices.push(p.param_index);
                    }
                }
                for p in &main_params {
                    if matches!(p.control_kind, EfxControlKind::Range) {
                        indices.push(p.param_index);
                    }
                }
                for p in &out_params {
                    if matches!(p.control_kind, EfxControlKind::Range) {
                        indices.push(p.param_index);
                    }
                }
                vec![EfxStageDescriptor {
                    title: algo.name.to_uppercase(),
                    has_bypass: false,
                    param_indices: indices,
                }]
            } else {
                let mut stages = Vec::new();
                if !main_params.is_empty() {
                    stages.push(EfxStageDescriptor {
                        title: algo.name.to_uppercase(),
                        has_bypass: false,
                        param_indices: discrete_then_continuous_indices(&main_params),
                    });
                }
                if !out_params.is_empty() {
                    stages.push(EfxStageDescriptor {
                        title: "TONE & OUTPUT".to_string(),
                        has_bypass: false,
                        param_indices: discrete_then_continuous_indices(&out_params),
                    });
                }
                stages
            }
        }
    }
}

/// Returns `algo`'s parameter indices (`1..=20`) in exact visual stage-major, row-major
/// (top-to-bottom, left-to-right) order across its rendered EFX pedalboard cards.
pub fn visual_efx_param_order(algo: &EfxAlgorithm) -> Vec<u8> {
    let mut order = Vec::with_capacity(algo.parameters.len());
    for stage in efx_stage_descriptors(algo) {
        order.extend(stage.param_indices);
    }
    order
}
