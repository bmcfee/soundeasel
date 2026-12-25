//! Individual EFX parameter controls, delay BPM sync lookup, and module prefix helpers.

use std::collections::HashMap;
use std::sync::OnceLock;

use egui::{Color32, RichText, Vec2};
use midi_host_core::{subdivision_ms, NoteSubdivision};
use midi_host_ui::HostUiContext;

use crate::data::{catalog, EfxControlKind, EfxParameter};
use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId};
use crate::state::Sc88ProState;

use super::format::{format_efx_control_source, format_efx_value, is_efx_param_bipolar};

#[allow(clippy::too_many_arguments)]
pub(super) fn render_efx_knob_param(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    param: &EfxParameter,
    label: &str,
    accent: Color32,
    diameter: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let slot = param.param_index;
    let param_id = Sc88ProParamId::EfxParam(slot);
    let mut val = state.efx.params[usize::from(slot - 1)].clamp(param.min, param.max);
    let disp = format_efx_value(param, val);
    let bipolar = is_efx_param_bipolar(param);
    let ctrl_tag = param
        .efx_control
        .map(|c| if c == 1 { "[C1]" } else { "[C2]" });

    let is_delay_ms = is_efx_delay_time_ms(param);
    ui.vertical(|ui| {
        if ctx.learnable_knob(
            ui,
            device,
            param_id,
            label,
            &mut val,
            param.min..=param.max,
            param.default,
            bipolar,
            accent,
            diameter,
            &disp,
            ctrl_tag,
        ) {
            ctx.push_cmd(Sc88ProCmd::SetEfxParam {
                param_index: slot,
                value: val,
            });
        }

        if is_delay_ms {
            let bpm = ctx.host_bpm;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.spacing_mut().button_padding = Vec2::new(2.5, 1.0);
                for sub in NoteSubdivision::ALL {
                    let target_ms = subdivision_ms(bpm, sub);
                    if let Some(snapped) = nearest_efx_delay_byte(param, target_ms) {
                        let actual_disp = format_efx_value(param, snapped);
                        let is_cur = val == snapped;
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(sub.short_label()).monospace().size(8.5),
                                )
                                .small()
                                .selected(is_cur),
                            )
                            .on_hover_text(format!(
                                "{} @ {:.1} BPM = {:.1} ms -> {}",
                                sub.short_label(),
                                bpm,
                                target_ms,
                                actual_disp
                            ))
                            .clicked()
                        {
                            ctx.push_cmd(Sc88ProCmd::SetEfxParam {
                                param_index: slot,
                                value: snapped,
                            });
                            ctx.set_status(format!(
                                "EFX {label} -> {} ({actual_disp} @ {bpm:.1} BPM)",
                                sub.short_label()
                            ));
                        }
                    }
                }
            });
        }
    });
}

/// Returns `true` when `param` is a millisecond-based EFX delay time parameter.
pub fn is_efx_delay_time_ms(param: &EfxParameter) -> bool {
    if param.unit.as_deref() != Some("ms") {
        return false;
    }
    let name_lower = param.name.to_lowercase();
    name_lower.contains("dly") || name_lower.contains("delay")
}

fn parsed_efx_ms_tables() -> &'static HashMap<u8, Vec<(u8, f64)>> {
    static TABLES: OnceLock<HashMap<u8, Vec<(u8, f64)>>> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut map = HashMap::new();
        for (tid_str, tbl) in &catalog().efx.data_tables {
            if let Ok(tid) = tid_str.parse::<u8>() {
                let mut pairs: Vec<(u8, f64)> = tbl
                    .values
                    .iter()
                    .filter_map(|(k, v)| Some((k.parse::<u8>().ok()?, v.parse::<f64>().ok()?)))
                    .collect();
                pairs.sort_unstable_by_key(|&(b, _)| b);
                if !pairs.is_empty() {
                    map.insert(tid, pairs);
                }
            }
        }
        map
    })
}

/// Maps `target_ms` (clamped to `param`'s valid hardware ms range) to the nearest
/// valid Roland byte value in `param.min..=param.max` with zero heap allocations.
pub fn nearest_efx_delay_byte(param: &EfxParameter, target_ms: f64) -> Option<u8> {
    if let Some(tid) = param.data_table_id {
        let entries = parsed_efx_ms_tables().get(&tid)?;
        let mut min_ms = f64::INFINITY;
        let mut max_ms = f64::NEG_INFINITY;
        for &(b, ms) in entries {
            if b >= param.min && b <= param.max {
                min_ms = min_ms.min(ms);
                max_ms = max_ms.max(ms);
            }
        }
        if !min_ms.is_finite() || !max_ms.is_finite() {
            return None;
        }
        let clamped = target_ms.clamp(min_ms, max_ms);
        let mut best_byte = None;
        let mut best_err = f64::INFINITY;
        for &(b, ms) in entries {
            if b >= param.min && b <= param.max {
                let err = (ms - clamped).abs();
                if err < best_err {
                    best_err = err;
                    best_byte = Some(b);
                }
            }
        }
        return best_byte;
    }

    if param.display_formula.as_deref() == Some("(value + 1) * 5") {
        let min_ms = f64::from(param.min) * 5.0 + 5.0;
        let max_ms = f64::from(param.max) * 5.0 + 5.0;
        let clamped = target_ms.clamp(min_ms, max_ms);
        let raw = ((clamped - 5.0) / 5.0)
            .round()
            .clamp(f64::from(param.min), f64::from(param.max)) as u8;
        return Some(raw);
    }

    None
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_efx_vslider(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    param: &EfxParameter,
    label: &str,
    accent: Color32,
    height: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let slot = param.param_index;
    let param_id = Sc88ProParamId::EfxParam(slot);
    let mut val = state.efx.params[usize::from(slot - 1)].clamp(param.min, param.max);
    let disp = format_efx_value(param, val);
    let bipolar = is_efx_param_bipolar(param);

    if ctx.learnable_vslider(
        ui,
        device,
        param_id,
        label,
        &mut val,
        param.min..=param.max,
        param.default,
        bipolar,
        accent,
        height,
        &disp,
    ) {
        ctx.push_cmd(Sc88ProCmd::SetEfxParam {
            param_index: slot,
            value: val,
        });
    }
}

pub(super) fn render_efx_control_compact(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo_idx: u8,
    param: &EfxParameter,
    accent: Color32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    render_efx_control_compact_named(ui, device, state, algo_idx, param, &param.name, accent, ctx);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_efx_control_compact_named(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo_idx: u8,
    param: &EfxParameter,
    display_name: &str,
    accent: Color32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let slot = param.param_index;
    let param_id = Sc88ProParamId::EfxParam(slot);
    let cur_val = state.efx.params[usize::from(slot - 1)];

    match param.control_kind {
        EfxControlKind::Range => {
            render_efx_knob_param(ui, device, state, param, display_name, accent, 38.0, ctx);
        }
        EfxControlKind::Enum => {
            let mut v = cur_val;
            let mut options: Vec<(u8, &str)> = param
                .enum_labels
                .as_ref()
                .map(|labels| {
                    let mut list: Vec<(u8, &str)> = labels
                        .iter()
                        .filter_map(|(k, lbl)| k.parse::<u8>().ok().map(|b| (b, lbl.as_str())))
                        .collect();
                    list.sort_by_key(|(b, _)| *b);
                    list
                })
                .unwrap_or_default();
            if options.is_empty() {
                options.push((cur_val, "Value"));
            }
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{display_name}:"))
                        .size(11.0)
                        .color(Color32::from_gray(235)),
                );
                if ctx.learnable_combo(
                    ui,
                    device,
                    ("efx_hw_enum", algo_idx, param.param_index),
                    param_id,
                    &mut v,
                    &options,
                    param.default,
                    88.0,
                ) {
                    ctx.push_cmd(Sc88ProCmd::SetEfxParam {
                        param_index: slot,
                        value: v,
                    });
                }
            });
        }
        EfxControlKind::Toggle => {
            let mut entries: Vec<(u8, &str)> = param
                .enum_labels
                .as_ref()
                .map(|labels| {
                    let mut v: Vec<(u8, &str)> = labels
                        .iter()
                        .filter_map(|(k, lbl)| k.parse::<u8>().ok().map(|b| (b, lbl.as_str())))
                        .collect();
                    v.sort_by_key(|(b, _)| *b);
                    v
                })
                .unwrap_or_else(|| vec![(0, "Off"), (1, "On")]);
            if entries.len() < 2 {
                entries = vec![(0, "Off"), (1, "On")];
            }
            let (off_byte, off_lbl) = entries[0];
            let (on_byte, on_lbl) = entries[1];
            let midpoint = (u16::from(off_byte) + u16::from(on_byte)) / 2;
            let mut is_on = u16::from(cur_val) > midpoint;
            let def_on = u16::from(param.default) > midpoint;
            let lbl = format!("{display_name}: {}", if is_on { on_lbl } else { off_lbl });
            if ctx.learnable_toggle_button(ui, device, param_id, &mut is_on, &lbl, def_on) {
                ctx.push_cmd(Sc88ProCmd::SetEfxParam {
                    param_index: slot,
                    value: if is_on { on_byte } else { off_byte },
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_efx_control_slot(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    title: &str,
    src_val: u8,
    depth_val: u8,
    src_id: Sc88ProParamId,
    depth_id: Sc88ProParamId,
    combo_width: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    ui.label(RichText::new(title).strong().size(11.5));
    static CTRL_SRC_LABELS: OnceLock<Vec<(u8, String)>> = OnceLock::new();
    let labels = CTRL_SRC_LABELS.get_or_init(|| {
        (0u8..=97u8)
            .map(|c| (c, format_efx_control_source(c)))
            .collect()
    });
    let options: Vec<(u8, &str)> = labels.iter().map(|(c, s)| (*c, s.as_str())).collect();
    let mut src = src_val;
    if ctx.learnable_combo(
        ui,
        device,
        ("efx_ctrl_src", title),
        src_id,
        &mut src,
        &options,
        0,
        combo_width,
    ) {
        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
            id: src_id,
            value: src,
        });
    }

    let mut depth = depth_val;
    let pct = ((f32::from(depth) - 64.0) * (100.0 / 63.0))
        .round()
        .clamp(-100.0, 100.0) as i32;
    let disp = format!("{pct:+}%");
    if ctx.learnable_knob(
        ui,
        device,
        depth_id,
        "Depth",
        &mut depth,
        0..=127,
        64,
        true,
        Color32::from_rgb(95, 175, 250),
        38.0,
        &disp,
        None,
    ) {
        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
            id: depth_id,
            value: depth,
        });
    }
}

pub(super) fn group_params_by_module_prefix<'a>(
    params: &'a [EfxParameter],
) -> Vec<(&'static str, Vec<&'a EfxParameter>)> {
    let mut groups: Vec<(&'static str, Vec<&'a EfxParameter>)> = Vec::new();
    for p in params {
        let key = detect_module_prefix(&p.name);
        if let Some(existing) = groups.iter_mut().find(|(k, _)| *k == key) {
            existing.1.push(p);
        } else {
            groups.push((key, vec![p]));
        }
    }
    groups
}

fn detect_module_prefix(name: &str) -> &'static str {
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

pub(super) fn strip_module_prefix(name: &str, prefix: &str) -> String {
    if !prefix.is_empty() && prefix != "OUT" {
        let with_space = format!("{prefix} ");
        if let Some(rest) = name.strip_prefix(&with_space) {
            return rest.to_string();
        }
    }
    name.to_string()
}
