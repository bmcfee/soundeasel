//! Fixed-order hardware EFX pedalboard canvas renderer.

use egui::{Color32, CornerRadius, Frame, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use midi_host_ui::viz::draw_arrowhead;
use midi_host_ui::HostUiContext;

use crate::data::{EfxAlgorithm, EfxParameter};
use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId};
use crate::sc88pro_viz::{compute_efx_delay_taps, evaluate_efx_bode_db};
use crate::state::Sc88ProState;
use crate::ui::viz_ui;

use super::controls::{render_efx_control_compact, render_efx_knob_param, render_efx_vslider};
use super::racks::{
    render_param_group_stripped, render_rotary_module_body, render_unified_stompbox_body,
};
use super::{AlgoBoardState, BossTheme, SPECTRUM_BAND_LABELS};

/// Optional Bode or Delay plot embedded directly inside its owning stage card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum EmbeddedStagePlot {
    #[default]
    None,
    Bode,
    Delay,
}

/// Signal-routing cable topology drawn between fixed-order stage cards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RackChainMode {
    None,
    Serial,
    Parallel,
}

pub(super) enum PanelBody<'a> {
    ParamGroup {
        params: Vec<&'a EfxParameter>,
        strip_prefix: &'static str,
    },
    UnifiedStompbox {
        main: Vec<&'a EfxParameter>,
        out: Vec<&'a EfxParameter>,
    },
    RotaryModule {
        params: Vec<&'a EfxParameter>,
    },
    EqShelfBand {
        freq: Option<&'a EfxParameter>,
        gain: Option<&'a EfxParameter>,
    },
    EqMidBand {
        q: Option<&'a EfxParameter>,
        freq: Option<&'a EfxParameter>,
        gain: Option<&'a EfxParameter>,
    },
    SingleKnob {
        param: Option<&'a EfxParameter>,
        label: &'static str,
    },
    SpectrumBands {
        algo: &'a EfxAlgorithm,
    },
    SpectrumOut {
        width: Option<&'a EfxParameter>,
        pan: Option<&'a EfxParameter>,
        level: Option<&'a EfxParameter>,
    },
    MultiTapMatrix {
        times: Vec<&'a EfxParameter>,
        levels: Vec<&'a EfxParameter>,
    },
}

pub(super) struct BoardPanel<'a> {
    pub(super) title: String,
    pub(super) theme: BossTheme,
    pub(super) header_switch: Option<&'a EfxParameter>,
    pub(super) embedded_plot: EmbeddedStagePlot,
    pub(super) max_width: f32,
    pub(super) est_size: Vec2,
    pub(super) body: PanelBody<'a>,
}

/// Renders a fixed-order hardware EFX rack in deterministic DSP order with clean
/// mid-height patch cables (or parallel split/merge rails) and co-located stage plots.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_hardware_rack(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    rack_title: &str,
    rack_accent: Color32,
    rack_w: f32,
    chain_mode: RackChainMode,
    board: &mut AlgoBoardState,
    panels: Vec<BoardPanel<'_>>,
    top_banner: impl FnOnce(&mut egui::Ui),
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let gap_x = match chain_mode {
        RackChainMode::Serial | RackChainMode::Parallel => 20.0,
        RackChainMode::None => 10.0,
    };
    let gap_y = 10.0;
    let initial_sizes: Vec<Vec2> = panels.iter().map(|p| p.est_size).collect();
    board.ensure_panels(panels.len(), &initial_sizes, rack_w, gap_x);

    Frame::new()
        .fill(Color32::from_rgb(20, 23, 28))
        .stroke(Stroke::new(1.1, rack_accent.gamma_multiply(0.65)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::new(5.0, 14.0), Sense::hover());
                ui.painter()
                    .rect_filled(dot_rect, CornerRadius::same(2), rack_accent);
                ui.label(
                    RichText::new(rack_title)
                        .strong()
                        .size(11.5)
                        .color(rack_accent),
                );
            });

            ui.add_space(4.0);
            top_banner(ui);
            let any_embedded = panels
                .iter()
                .any(|p| p.embedded_plot != EmbeddedStagePlot::None);
            if !any_embedded {
                if evaluate_efx_bode_db(algo, &state.efx.params, 1000.0).is_some() {
                    viz_ui::render_efx_bode_plot(
                        ui,
                        algo,
                        &state.efx.params,
                        rack_w.min(720.0),
                        68.0,
                    );
                    ui.add_space(6.0);
                } else if let Some(taps) = compute_efx_delay_taps(algo, &state.efx.params) {
                    viz_ui::render_delay_impulse_plot(
                        ui,
                        &taps,
                        ctx.host_bpm,
                        rack_w.min(720.0),
                        68.0,
                        &algo.name,
                        false,
                    );
                    ui.add_space(6.0);
                }
            }

            let mut max_x = if panels.len() > 1 {
                (rack_w - 18.0).max(200.0)
            } else {
                rack_w.min(200.0)
            };
            let mut max_y = 110.0f32;
            for i in 0..panels.len() {
                let pos = board.positions[i];
                let sz = board.measured_sizes[i];
                max_x = max_x.max(pos.x + sz.x + 6.0);
                max_y = max_y.max(pos.y + sz.y + 6.0);
            }
            let canvas_size = Vec2::new(max_x, max_y);
            let (canvas_rect, _) = ui.allocate_exact_size(canvas_size, Sense::hover());

            if panels.len() > 1 {
                let painter = ui.painter_at(canvas_rect);
                let grid_col = Color32::from_rgba_unmultiplied(120, 132, 152, 20);
                let step = 24.0;
                let mut gx = canvas_rect.left() + step;
                while gx < canvas_rect.right() {
                    let mut gy = canvas_rect.top() + step;
                    while gy < canvas_rect.bottom() {
                        painter.circle_filled(Pos2::new(gx, gy), 1.0, grid_col);
                        gy += step;
                    }
                    gx += step;
                }

                let cable_stroke = Stroke::new(2.0, Color32::from_rgb(125, 138, 160));
                match chain_mode {
                    RackChainMode::Serial if panels.len() >= 2 => {
                        for i in 0..(panels.len() - 1) {
                            let a_pos = canvas_rect.min + board.positions[i].to_vec2();
                            let a_sz = board.measured_sizes[i];
                            let b_pos = canvas_rect.min + board.positions[i + 1].to_vec2();
                            let b_sz = board.measured_sizes[i + 1];

                            let a_cy = a_pos.y + a_sz.y * 0.5;
                            let b_cy = b_pos.y + b_sz.y * 0.5;
                            if (a_cy - b_cy).abs() < 85.0 && b_pos.x >= a_pos.x + a_sz.x - 2.0 {
                                let lo_y = a_pos.y.max(b_pos.y) + 14.0;
                                let hi_y = (a_pos.y + a_sz.y).min(b_pos.y + b_sz.y) - 14.0;
                                let mid_y = if lo_y <= hi_y {
                                    (0.5 * (a_cy + b_cy)).clamp(lo_y, hi_y)
                                } else {
                                    0.5 * (a_cy + b_cy)
                                };
                                let start = Pos2::new(a_pos.x + a_sz.x, mid_y);
                                let end = Pos2::new(b_pos.x, mid_y);
                                painter.line_segment([start, end], cable_stroke);
                                draw_arrowhead(
                                    &painter,
                                    end,
                                    Vec2::new(1.0, 0.0),
                                    6.0,
                                    cable_stroke.color,
                                );
                            } else {
                                let start = Pos2::new(a_pos.x + a_sz.x, a_cy);
                                let end = Pos2::new(b_pos.x, b_cy);
                                let row_gap_y = 0.5
                                    * ((a_pos.y + a_sz.y) + b_pos.y).max(a_pos.y + a_sz.y + 4.0);
                                let p1 = Pos2::new(start.x + 8.0, start.y);
                                let p2 = Pos2::new(start.x + 8.0, row_gap_y);
                                let p3 = Pos2::new(
                                    (end.x - 8.0).max(canvas_rect.left() + 2.0),
                                    row_gap_y,
                                );
                                let p4 = Pos2::new(p3.x, end.y);
                                painter.add(egui::Shape::line(
                                    vec![start, p1, p2, p3, p4, end],
                                    cable_stroke,
                                ));
                                draw_arrowhead(
                                    &painter,
                                    end,
                                    Vec2::new(1.0, 0.0),
                                    6.0,
                                    cable_stroke.color,
                                );
                            }
                        }
                    }
                    RackChainMode::Parallel if panels.len() >= 3 => {
                        let out_idx = panels.len() - 1;
                        let out_pos = canvas_rect.min + board.positions[out_idx].to_vec2();
                        let out_sz = board.measured_sizes[out_idx];
                        let out_left = Pos2::new(out_pos.x, out_pos.y + out_sz.y * 0.5);

                        // Connect parallel paths cleanly when MASTER OUT sits to their right on the same band
                        let merge_x = (out_left.x - 10.0).max(canvas_rect.left() + 4.0);
                        let mut bus_min_y = out_left.y;
                        let mut bus_max_y = out_left.y;
                        let mut any_horizontal = false;

                        for i in 0..out_idx {
                            let p_pos = canvas_rect.min + board.positions[i].to_vec2();
                            let p_sz = board.measured_sizes[i];
                            let right_mid = Pos2::new(p_pos.x + p_sz.x, p_pos.y + p_sz.y * 0.5);
                            if right_mid.x <= merge_x {
                                any_horizontal = true;
                                bus_min_y = bus_min_y.min(right_mid.y);
                                bus_max_y = bus_max_y.max(right_mid.y);
                                painter.line_segment(
                                    [right_mid, Pos2::new(merge_x, right_mid.y)],
                                    cable_stroke,
                                );
                            }
                        }
                        if any_horizontal {
                            painter.line_segment(
                                [Pos2::new(merge_x, bus_min_y), Pos2::new(merge_x, bus_max_y)],
                                cable_stroke,
                            );
                            painter.line_segment(
                                [Pos2::new(merge_x, out_left.y), out_left],
                                cable_stroke,
                            );
                            draw_arrowhead(
                                &painter,
                                out_left,
                                Vec2::new(1.0, 0.0),
                                6.0,
                                cable_stroke.color,
                            );
                        }
                    }
                    _ => {}
                }
            }

            let mut size_changed = false;

            for (idx, panel) in panels.iter().enumerate() {
                let top_left = canvas_rect.min + board.positions[idx].to_vec2();
                let child_rect =
                    Rect::from_min_size(top_left, Vec2::new(panel.max_width.max(96.0), 1400.0));
                let panel_id =
                    ui.make_persistent_id(("efx_board_panel", algo.type_msb, algo.type_lsb, idx));

                let mut child_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(child_rect)
                        .scope_id(panel_id),
                );

                let frame_rect = render_board_panel(&mut child_ui, device, state, algo, panel, ctx);

                let actual_size = frame_rect.size();
                if (actual_size.x - board.measured_sizes[idx].x).abs() > 1.5
                    || (actual_size.y - board.measured_sizes[idx].y).abs() > 1.5
                {
                    board.measured_sizes[idx] = actual_size;
                    size_changed = true;
                }
            }

            if size_changed {
                board.recompute_auto_layout(rack_w, gap_x, gap_y);
                ui.ctx().request_repaint();
            }
        });
}

fn render_board_panel(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo: &EfxAlgorithm,
    panel: &BoardPanel<'_>,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) -> Rect {
    let algo_idx = algo.index;
    let sw_on = panel
        .header_switch
        .map(|p| state.efx.params[usize::from(p.param_index - 1)] != 0);
    let is_bypassed = sw_on == Some(false);

    let border_col = if is_bypassed {
        Color32::from_gray(64)
    } else {
        panel.theme.accent.gamma_multiply(0.92)
    };
    let bg_col = if is_bypassed {
        Color32::from_rgb(24, 25, 29)
    } else {
        panel.theme.panel_bg
    };

    let frame_resp = Frame::new()
        .fill(bg_col)
        .stroke(Stroke::new(1.3, border_col))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            let max_inner_w = (panel.max_width - 18.0).max(86.0);
            ui.set_max_width(max_inner_w);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    // Paint circular status LED ONLY on stages with an actual hardware bypass switch
                    if let Some(on) = sw_on {
                        let (led_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
                        let led_col = if on {
                            Color32::from_rgb(255, 70, 50)
                        } else {
                            Color32::from_gray(62)
                        };
                        ui.painter().circle_filled(led_rect.center(), 4.0, led_col);
                    }

                    let title_text =
                        RichText::new(&panel.title)
                            .strong()
                            .size(11.0)
                            .color(if is_bypassed {
                                Color32::from_gray(135)
                            } else {
                                Color32::WHITE
                            });
                    ui.add(egui::Label::new(title_text).selectable(false));

                    if let Some(sw) = panel.header_switch {
                        let mut active = state.efx.params[usize::from(sw.param_index - 1)] != 0;
                        let lbl = if active { "ON" } else { "BYP" };
                        if ctx.learnable_toggle_button(
                            ui,
                            device,
                            Sc88ProParamId::EfxParam(sw.param_index),
                            &mut active,
                            lbl,
                            sw.default != 0,
                        ) {
                            ctx.push_cmd(Sc88ProCmd::SetEfxParam {
                                param_index: sw.param_index,
                                value: u8::from(active),
                            });
                        }
                    }
                });

                ui.separator();

                match &panel.body {
                    PanelBody::ParamGroup {
                        params,
                        strip_prefix,
                    } => {
                        render_param_group_stripped(
                            ui,
                            device,
                            state,
                            algo_idx,
                            strip_prefix,
                            params,
                            panel.theme.accent,
                            ctx,
                        );
                    }
                    PanelBody::UnifiedStompbox { main, out } => {
                        render_unified_stompbox_body(
                            ui,
                            device,
                            state,
                            algo_idx,
                            main,
                            out,
                            panel.theme.accent,
                            ctx,
                        );
                    }
                    PanelBody::RotaryModule { params } => {
                        render_rotary_module_body(
                            ui,
                            device,
                            state,
                            algo_idx,
                            params,
                            panel.theme.accent,
                            ctx,
                        );
                    }
                    PanelBody::EqShelfBand { freq, gain } => {
                        if let Some(p) = freq {
                            render_eq_freq_toggle(ui, device, state, p, ctx);
                            ui.add_space(4.0);
                        }
                        if let Some(p) = gain {
                            render_efx_knob_param(
                                ui,
                                device,
                                state,
                                p,
                                "Gain",
                                panel.theme.accent,
                                40.0,
                                ctx,
                            );
                        }
                    }
                    PanelBody::EqMidBand { q, freq, gain } => {
                        if let Some(p) = q {
                            render_eq_q_combo(ui, device, state, algo_idx, p, ctx);
                            ui.add_space(4.0);
                        }
                        ui.horizontal(|ui| {
                            if let Some(p) = freq {
                                render_efx_knob_param(
                                    ui,
                                    device,
                                    state,
                                    p,
                                    "Freq",
                                    panel.theme.accent,
                                    40.0,
                                    ctx,
                                );
                            }
                            if let Some(p) = gain {
                                render_efx_knob_param(
                                    ui,
                                    device,
                                    state,
                                    p,
                                    "Gain",
                                    panel.theme.accent,
                                    40.0,
                                    ctx,
                                );
                            }
                        });
                    }
                    PanelBody::SingleKnob { param, label } => {
                        if let Some(p) = param {
                            render_efx_knob_param(
                                ui,
                                device,
                                state,
                                p,
                                label,
                                panel.theme.accent,
                                40.0,
                                ctx,
                            );
                        }
                    }
                    PanelBody::SpectrumBands { algo } => {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            for (i, &freq_lbl) in SPECTRUM_BAND_LABELS.iter().enumerate() {
                                let name = format!("Band {}", i + 1);
                                if let Some(p) = algo.parameters.iter().find(|p| p.name == name) {
                                    render_efx_vslider(
                                        ui,
                                        device,
                                        state,
                                        p,
                                        freq_lbl,
                                        panel.theme.accent,
                                        106.0,
                                        ctx,
                                    );
                                }
                            }
                        });
                    }
                    PanelBody::SpectrumOut { width, pan, level } => {
                        if let Some(p) = width {
                            render_efx_control_compact(
                                ui,
                                device,
                                state,
                                algo_idx,
                                p,
                                panel.theme.accent,
                                ctx,
                            );
                            ui.add_space(4.0);
                        }
                        ui.horizontal(|ui| {
                            if let Some(p) = pan {
                                render_efx_knob_param(
                                    ui,
                                    device,
                                    state,
                                    p,
                                    "Pan",
                                    panel.theme.accent,
                                    40.0,
                                    ctx,
                                );
                            }
                            if let Some(p) = level {
                                render_efx_knob_param(
                                    ui,
                                    device,
                                    state,
                                    p,
                                    "Level",
                                    panel.theme.accent,
                                    40.0,
                                    ctx,
                                );
                            }
                        });
                    }
                    PanelBody::MultiTapMatrix { times, levels } => {
                        ui.horizontal(|ui| {
                            for p in times {
                                let lbl = p.name.replace("Dly ", "");
                                render_efx_knob_param(
                                    ui,
                                    device,
                                    state,
                                    p,
                                    &lbl,
                                    panel.theme.accent,
                                    38.0,
                                    ctx,
                                );
                            }
                        });
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            for p in levels {
                                let lbl = p.name.replace("Dly ", "");
                                render_efx_knob_param(
                                    ui,
                                    device,
                                    state,
                                    p,
                                    &lbl,
                                    Color32::from_rgb(130, 210, 250),
                                    38.0,
                                    ctx,
                                );
                            }
                        });
                    }
                }

                match panel.embedded_plot {
                    EmbeddedStagePlot::None => {}
                    EmbeddedStagePlot::Bode => {
                        if evaluate_efx_bode_db(algo, &state.efx.params, 1000.0).is_some() {
                            ui.add_space(4.0);
                            viz_ui::render_efx_bode_plot(
                                ui,
                                algo,
                                &state.efx.params,
                                max_inner_w.clamp(190.0, 360.0),
                                60.0,
                            );
                        }
                    }
                    EmbeddedStagePlot::Delay => {
                        if let Some(taps) = compute_efx_delay_taps(algo, &state.efx.params) {
                            ui.add_space(4.0);
                            viz_ui::render_delay_impulse_plot(
                                ui,
                                &taps,
                                ctx.host_bpm,
                                max_inner_w.clamp(190.0, 360.0),
                                60.0,
                                &panel.title,
                                false,
                            );
                        }
                    }
                }
            });
        });

    frame_resp.response.rect
}

fn render_eq_freq_toggle(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    param: &EfxParameter,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let slot = param.param_index;
    let param_id = Sc88ProParamId::EfxParam(slot);
    let cur_val = state.efx.params[usize::from(slot - 1)];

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
        .unwrap_or_else(|| vec![(0, "Low"), (1, "High")]);
    if entries.len() < 2 {
        entries = vec![(0, "Low"), (1, "High")];
    }
    let (off_byte, off_lbl) = entries[0];
    let (on_byte, on_lbl) = entries[1];
    let mut is_on = cur_val == on_byte;
    let def_on = param.default == on_byte;
    let unit = param.unit.as_deref().unwrap_or("");
    let lbl = if unit.is_empty() {
        if is_on { on_lbl } else { off_lbl }.to_string()
    } else {
        format!("{} {unit}", if is_on { on_lbl } else { off_lbl })
    };
    if ctx.learnable_toggle_button(ui, device, param_id, &mut is_on, &lbl, def_on) {
        ctx.push_cmd(Sc88ProCmd::SetEfxParam {
            param_index: slot,
            value: if is_on { on_byte } else { off_byte },
        });
    }
}

fn render_eq_q_combo(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    algo_idx: u8,
    param: &EfxParameter,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let slot = param.param_index;
    let param_id = Sc88ProParamId::EfxParam(slot);
    let mut v = state.efx.params[usize::from(slot - 1)];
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
        options.push((v, "1.0"));
    }
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Q:")
                .size(11.0)
                .color(Color32::from_gray(235)),
        );
        if ctx.learnable_combo(
            ui,
            device,
            ("efx_eq_q", algo_idx, param.param_index),
            param_id,
            &mut v,
            &options,
            param.default,
            58.0,
        ) {
            ctx.push_cmd(Sc88ProCmd::SetEfxParam {
                param_index: slot,
                value: v,
            });
        }
    });
}
