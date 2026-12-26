//! Series, Parallel, and Single Stompbox/Rack builders for EFX panels.

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke, Vec2};
use midi_host_ui::HostUiContext;

use crate::data::{EfxAlgorithm, EfxControlKind, EfxParameter};
use crate::driver::Sc88Pro;
use crate::sc88pro_viz::{
    compute_efx_delay_taps, evaluate_efx_bode_db, group_efx_params_by_module,
    is_efx_post_eq_or_output,
};
use crate::state::Sc88ProState;

use super::board::{render_hardware_rack, BoardPanel, EmbeddedStagePlot, PanelBody, RackChainMode};
use super::controls::{
    render_efx_control_compact, render_efx_control_compact_named, render_efx_knob_param,
    strip_module_prefix,
};
use super::format::{boss_theme_out, module_boss_theme, short_efx_group, single_effect_boss_theme};
use super::{AlgoBoardState, BossTheme};

pub(super) fn render_series_pedalboard(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    board: &mut AlgoBoardState,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let mut modules = group_efx_params_by_module(&algo.parameters);

    let single_master_level: Option<&EfxParameter> = modules
        .last()
        .filter(|(k, ps)| *k == "OUT" && ps.len() == 1 && ps[0].name == "Level")
        .map(|(_, ps)| ps[0]);
    if single_master_level.is_some() {
        modules.pop();
    }

    let chain_pills: Vec<(&'static str, BossTheme)> =
        modules.iter().map(|(k, _)| module_boss_theme(k)).collect();
    let has_bode = evaluate_efx_bode_db(algo, &state.efx.params, 1000.0).is_some();
    let has_delay = compute_efx_delay_taps(algo, &state.efx.params).is_some();

    let mut panels: Vec<BoardPanel<'_>> = modules
        .into_iter()
        .map(|(key, params)| {
            let (mod_title, theme) = module_boss_theme(key);
            let sw_param = params
                .iter()
                .copied()
                .find(|p| p.name.ends_with(" Sw") && !p.name.contains("Amp Sw"));
            let body_params: Vec<&EfxParameter> = params
                .iter()
                .copied()
                .filter(|p| sw_param.is_none_or(|sw| sw.param_index != p.param_index))
                .collect();
            let embedded = if key == "EQ" && has_bode {
                EmbeddedStagePlot::Bode
            } else if key == "Dly" && has_delay {
                EmbeddedStagePlot::Delay
            } else {
                EmbeddedStagePlot::None
            };

            if key == "RT" {
                let w = 368.0f32.min(rack_w);
                BoardPanel {
                    title: mod_title.to_string(),
                    theme,
                    header_switch: sw_param,
                    embedded_plot: EmbeddedStagePlot::None,
                    max_width: w,
                    est_size: Vec2::new(w, 250.0),
                    body: PanelBody::RotaryModule {
                        params: body_params,
                    },
                }
            } else {
                make_param_panel(
                    mod_title,
                    theme,
                    sw_param,
                    embedded,
                    body_params,
                    key,
                    rack_w,
                )
            }
        })
        .collect();

    if let Some(lvl_p) = single_master_level {
        panels.push(BoardPanel {
            title: "OUT".to_string(),
            theme: boss_theme_out(),
            header_switch: None,
            embedded_plot: EmbeddedStagePlot::None,
            max_width: 112.0,
            est_size: Vec2::new(106.0, 140.0),
            body: PanelBody::SingleKnob {
                param: Some(lvl_p),
                label: "Level",
            },
        });
    }

    let title = format!(
        "{:02}: {} — SERIES PEDALBOARD ({} STAGES)",
        algo.index,
        algo.name.to_uppercase(),
        chain_pills.len()
    );

    render_hardware_rack(
        ui,
        device,
        state,
        algo,
        &title,
        Color32::from_rgb(240, 180, 75),
        rack_w,
        RackChainMode::Serial,
        board,
        panels,
        |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("IN ->").monospace().weak());
                for (i, (mod_title, theme)) in chain_pills.iter().enumerate() {
                    Frame::new()
                        .fill(theme.panel_bg)
                        .stroke(Stroke::new(1.0, theme.accent))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(Margin::symmetric(6, 2))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(*mod_title)
                                    .strong()
                                    .size(10.5)
                                    .color(Color32::WHITE),
                            );
                        });
                    if i + 1 < chain_pills.len() {
                        ui.label(RichText::new("->").strong().color(Color32::from_gray(175)));
                    }
                }
                ui.label(RichText::new("-> OUT").monospace().weak());
            });
            ui.add_space(6.0);
        },
        ctx,
    );
}

pub(super) fn render_parallel_dual_rack(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    board: &mut AlgoBoardState,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let modules = group_efx_params_by_module(&algo.parameters);
    let mut path_modules: Vec<(&'static str, Vec<&EfxParameter>)> = Vec::new();
    let mut master_out: Vec<&EfxParameter> = Vec::new();
    for (key, params) in modules {
        if key == "OUT" {
            master_out.extend(params);
        } else {
            path_modules.push((key, params));
        }
    }
    let has_bode = evaluate_efx_bode_db(algo, &state.efx.params, 1000.0).is_some();
    let has_delay = compute_efx_delay_taps(algo, &state.efx.params).is_some();

    let mut panels: Vec<BoardPanel<'_>> = path_modules
        .into_iter()
        .enumerate()
        .map(|(lane_idx, (key, params))| {
            let (mod_title, theme) = module_boss_theme(key);
            let lane_lbl = format!(
                "PATH {} — {mod_title}",
                if lane_idx == 0 { "A" } else { "B" }
            );
            let embedded = if key == "EQ" && has_bode {
                EmbeddedStagePlot::Bode
            } else if key == "Dly" && has_delay {
                EmbeddedStagePlot::Delay
            } else {
                EmbeddedStagePlot::None
            };
            if key == "RT" {
                let w = 380.0f32.min(rack_w);
                BoardPanel {
                    title: lane_lbl,
                    theme,
                    header_switch: None,
                    embedded_plot: EmbeddedStagePlot::None,
                    max_width: w,
                    est_size: Vec2::new(w, 260.0),
                    body: PanelBody::RotaryModule { params },
                }
            } else {
                make_param_panel(&lane_lbl, theme, None, embedded, params, key, rack_w)
            }
        })
        .collect();

    if master_out.len() == 1 && master_out[0].name == "Level" {
        panels.push(BoardPanel {
            title: "MASTER OUT".to_string(),
            theme: boss_theme_out(),
            header_switch: None,
            embedded_plot: EmbeddedStagePlot::None,
            max_width: 118.0,
            est_size: Vec2::new(112.0, 140.0),
            body: PanelBody::SingleKnob {
                param: Some(master_out[0]),
                label: "Level",
            },
        });
    } else if !master_out.is_empty() {
        panels.push(make_param_panel(
            "MASTER OUT",
            boss_theme_out(),
            None,
            EmbeddedStagePlot::None,
            master_out,
            "",
            rack_w,
        ));
    }

    let title = format!(
        "{:02}: {} — DUAL PARALLEL SIGNAL PATHS",
        algo.index,
        algo.name.to_uppercase()
    );
    render_hardware_rack(
        ui,
        device,
        state,
        algo,
        &title,
        Color32::from_rgb(95, 185, 250),
        rack_w,
        RackChainMode::Parallel,
        board,
        panels,
        |_| {},
        ctx,
    );
}

pub(super) fn render_single_stompbox_rack(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_w: f32,
    board: &mut AlgoBoardState,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let theme = single_effect_boss_theme(algo);
    let title = format!(
        "{:02}: {} — {}",
        algo.index,
        algo.name.to_uppercase(),
        short_efx_group(algo).to_uppercase()
    );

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
    let main_plot = if evaluate_efx_bode_db(algo, &state.efx.params, 1000.0).is_some() {
        EmbeddedStagePlot::Bode
    } else if compute_efx_delay_taps(algo, &state.efx.params).is_some() {
        EmbeddedStagePlot::Delay
    } else {
        EmbeddedStagePlot::None
    };

    let panels = if algo.parameters.len() <= 8 {
        let all_params: Vec<&EfxParameter> = main_params
            .iter()
            .copied()
            .chain(out_params.iter().copied())
            .collect();
        let mut est_w = estimate_unified_pedal_width(&all_params).min(rack_w);
        let mut est_h = 165.0;
        if main_plot != EmbeddedStagePlot::None {
            est_w = est_w.max(260.0).min(rack_w);
            est_h += 68.0;
        }
        vec![BoardPanel {
            title: algo.name.to_uppercase(),
            theme,
            header_switch: None,
            embedded_plot: main_plot,
            max_width: est_w,
            est_size: Vec2::new(est_w, est_h),
            body: PanelBody::UnifiedStompbox {
                main: main_params,
                out: out_params,
            },
        }]
    } else {
        let mut list = Vec::new();
        if !main_params.is_empty() {
            list.push(make_param_panel(
                &algo.name.to_uppercase(),
                theme,
                None,
                main_plot,
                main_params,
                "",
                rack_w,
            ));
        }
        if !out_params.is_empty() {
            list.push(make_param_panel(
                "TONE & OUTPUT",
                boss_theme_out(),
                None,
                EmbeddedStagePlot::None,
                out_params,
                "",
                rack_w,
            ));
        }
        list
    };

    render_hardware_rack(
        ui,
        device,
        state,
        algo,
        &title,
        theme.accent,
        rack_w,
        RackChainMode::None,
        board,
        panels,
        |_| {},
        ctx,
    );
}

pub(super) fn make_param_panel<'a>(
    title: &str,
    theme: BossTheme,
    header_switch: Option<&'a EfxParameter>,
    embedded_plot: EmbeddedStagePlot,
    params: Vec<&'a EfxParameter>,
    strip_prefix: &'static str,
    rack_w: f32,
) -> BoardPanel<'a> {
    let mut est_w = estimate_param_group_width(&params).min(rack_w);
    let has_discrete = params
        .iter()
        .any(|p| !matches!(p.control_kind, EfxControlKind::Range));
    let knob_count = params
        .iter()
        .filter(|p| matches!(p.control_kind, EfxControlKind::Range))
        .count();
    let knob_rows = if knob_count == 0 {
        0
    } else {
        knob_count.div_ceil(4)
    };
    let mut est_h = 46.0 + if has_discrete { 34.0 } else { 0.0 } + (knob_rows as f32) * 98.0;
    if embedded_plot != EmbeddedStagePlot::None {
        est_w = est_w.max(260.0).min(rack_w);
        est_h += 68.0;
    }

    BoardPanel {
        title: title.to_string(),
        theme,
        header_switch,
        embedded_plot,
        max_width: est_w,
        est_size: Vec2::new(est_w, est_h.max(120.0)),
        body: PanelBody::ParamGroup {
            params,
            strip_prefix,
        },
    }
}

fn estimate_unified_pedal_width(params: &[&EfxParameter]) -> f32 {
    let mut discrete_w = 0.0f32;
    let mut knob_count = 0usize;
    for p in params {
        match p.control_kind {
            EfxControlKind::Range => knob_count += 1,
            EfxControlKind::Enum => discrete_w += 172.0,
            EfxControlKind::Toggle => discrete_w += 132.0,
        }
    }
    let knobs_w = (knob_count.min(8) as f32) * 86.0 + 22.0;
    knobs_w.max(discrete_w.min(640.0)).max(170.0) + 24.0
}

fn estimate_param_group_width(params: &[&EfxParameter]) -> f32 {
    let mut discrete_w = 0.0f32;
    let mut knob_count = 0usize;
    for p in params {
        match p.control_kind {
            EfxControlKind::Range => knob_count += 1,
            EfxControlKind::Enum => discrete_w += 172.0,
            EfxControlKind::Toggle => discrete_w += 132.0,
        }
    }
    let knobs_w = (knob_count.min(4) as f32) * 86.0;
    let content_w = knobs_w.max(discrete_w.min(360.0)).max(130.0);
    content_w + 26.0
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_unified_stompbox_body(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo_idx: u8,
    main_params: &[&EfxParameter],
    out_params: &[&EfxParameter],
    accent: Color32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let discrete: Vec<&EfxParameter> = main_params
        .iter()
        .chain(out_params.iter())
        .copied()
        .filter(|p| !matches!(p.control_kind, EfxControlKind::Range))
        .collect();
    let main_knobs: Vec<&EfxParameter> = main_params
        .iter()
        .copied()
        .filter(|p| matches!(p.control_kind, EfxControlKind::Range))
        .collect();
    let out_knobs: Vec<&EfxParameter> = out_params
        .iter()
        .copied()
        .filter(|p| matches!(p.control_kind, EfxControlKind::Range))
        .collect();

    if !discrete.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for p in discrete {
                render_efx_control_compact(ui, device, state, algo_idx, p, accent, ctx);
            }
        });
        ui.add_space(4.0);
    }

    ui.horizontal_wrapped(|ui| {
        for p in &main_knobs {
            render_efx_knob_param(ui, device, state, p, &p.name, accent, 40.0, ctx);
        }
        if !main_knobs.is_empty() && !out_knobs.is_empty() {
            ui.separator();
        }
        let out_accent = boss_theme_out().accent;
        for p in &out_knobs {
            let short = match p.name.as_str() {
                "Low Gain" => "Low",
                "Hi Gain" => "High",
                other => other,
            };
            render_efx_knob_param(ui, device, state, p, short, out_accent, 40.0, ctx);
        }
    });
}

pub(super) fn render_rotary_module_body(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo_idx: u8,
    params: &[&EfxParameter],
    accent: Color32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let mut low_knobs = Vec::new();
    let mut hi_knobs = Vec::new();
    let mut other_discrete = Vec::new();
    let mut other_knobs = Vec::new();

    for &p in params {
        let short = strip_module_prefix(&p.name, "RT");
        if !matches!(p.control_kind, EfxControlKind::Range) {
            other_discrete.push((p, short));
        } else if short.starts_with("L ") || short.starts_with("Lo ") {
            low_knobs.push((p, short));
        } else if short.starts_with("H ") || short.starts_with("Hi ") {
            hi_knobs.push((p, short));
        } else {
            other_knobs.push((p, short));
        }
    }

    if !other_discrete.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for (p, lbl) in &other_discrete {
                render_efx_control_compact_named(ui, device, state, algo_idx, p, lbl, accent, ctx);
            }
        });
        ui.add_space(3.0);
    }

    if !low_knobs.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for (p, lbl) in &low_knobs {
                render_efx_knob_param(
                    ui,
                    device,
                    state,
                    p,
                    lbl,
                    Color32::from_rgb(100, 185, 248),
                    38.0,
                    ctx,
                );
            }
        });
    }
    if !hi_knobs.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for (p, lbl) in &hi_knobs {
                render_efx_knob_param(ui, device, state, p, lbl, accent, 38.0, ctx);
            }
        });
    }
    if !other_knobs.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for (p, lbl) in &other_knobs {
                render_efx_knob_param(
                    ui,
                    device,
                    state,
                    p,
                    lbl,
                    boss_theme_out().accent,
                    38.0,
                    ctx,
                );
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_param_group_stripped(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo_idx: u8,
    prefix_to_strip: &str,
    params: &[&EfxParameter],
    accent: Color32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let discrete: Vec<&EfxParameter> = params
        .iter()
        .copied()
        .filter(|p| !matches!(p.control_kind, EfxControlKind::Range))
        .collect();
    let continuous: Vec<&EfxParameter> = params
        .iter()
        .copied()
        .filter(|p| matches!(p.control_kind, EfxControlKind::Range))
        .collect();

    if !discrete.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for p in discrete {
                let short_lbl = strip_module_prefix(&p.name, prefix_to_strip);
                render_efx_control_compact_named(
                    ui, device, state, algo_idx, p, &short_lbl, accent, ctx,
                );
            }
        });
        if !continuous.is_empty() {
            ui.add_space(4.0);
        }
    }

    if !continuous.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for p in continuous {
                let short_lbl = strip_module_prefix(&p.name, prefix_to_strip);
                render_efx_knob_param(ui, device, state, p, &short_lbl, accent, 38.0, ctx);
            }
        });
    }
}
