//! Hardware-inspired Insertion Effect (EFX) editor driven strictly by
//! `data/sc88pro/efx.json`.

mod board;
mod controls;
mod faceplates;
mod format;
mod racks;
#[cfg(test)]
mod tests;

use std::collections::HashMap;

use egui::{Color32, CornerRadius, Frame, Margin, Pos2, RichText, Stroke, Vec2};
use midi_host_ui::HostUiContext;

use crate::data::{catalog, EfxAlgorithm};
use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId};
use crate::state::Sc88ProState;
use crate::ui::{fuzzy_score, hardware_module_frame, Sc88ProUi};

pub use format::format_efx_value;

pub(super) const SPECTRUM_BAND_LABELS: [&str; 8] =
    ["250", "500", "1k", "1.25k", "2k", "3.15k", "4k", "8k"];

pub(super) const EFX_FAMILIES: &[&str] = &[
    "Filter", "Drive", "Mod", "Comp", "Chorus", "Dly/Rev", "Pitch", "Lo-Fi/3D", "Series", "Multi",
    "Parallel",
];

/// Persistent per-algorithm draggable panel positions & measured sizes.
#[derive(Clone, Debug, Default)]
pub(crate) struct EfxPanelBoard {
    pub(crate) layouts: HashMap<(u8, u8), AlgoBoardState>,
}

/// Layout state for one EFX algorithm's pedalboard canvas.
#[derive(Clone, Debug, Default)]
pub(crate) struct AlgoBoardState {
    pub(crate) positions: Vec<Pos2>,
    pub(crate) measured_sizes: Vec<Vec2>,
    pub(crate) z_order: Vec<usize>,
    pub(crate) user_arranged: bool,
    pub(crate) last_auto_width: f32,
}

impl AlgoBoardState {
    pub(super) fn ensure_panels(
        &mut self,
        count: usize,
        initial_sizes: &[Vec2],
        max_w: f32,
        gap_x: f32,
    ) {
        if self.positions.len() != count || self.measured_sizes.len() != count {
            self.measured_sizes = initial_sizes.to_vec();
            self.z_order = (0..count).collect();
            self.user_arranged = false;
            self.recompute_auto_layout(max_w, gap_x, 10.0);
        } else if !self.user_arranged && (self.last_auto_width - max_w).abs() > 2.0 {
            self.recompute_auto_layout(max_w, gap_x, 10.0);
        }
    }

    pub(super) fn recompute_auto_layout(&mut self, max_w: f32, gap_x: f32, gap_y: f32) {
        let count = self.measured_sizes.len();
        self.positions.resize(count, Pos2::ZERO);
        let mut x = 0.0f32;
        let mut y = 0.0f32;
        let mut row_h = 0.0f32;

        for i in 0..count {
            let sz = self.measured_sizes[i];
            if x > 0.0 && x + sz.x > max_w {
                x = 0.0;
                y += row_h + gap_y;
                row_h = 0.0;
            }
            self.positions[i] = Pos2::new(x, y);
            x += sz.x + gap_x;
            row_h = row_h.max(sz.y);
        }
        self.last_auto_width = max_w;
    }

    pub(super) fn bring_to_front(&mut self, idx: usize) {
        if let Some(pos) = self.z_order.iter().position(|&k| k == idx) {
            self.z_order.remove(pos);
            self.z_order.push(idx);
        }
    }
}

/// BOSS stompbox enamel color scheme for an effect or pedalboard stage.
#[derive(Clone, Copy, Debug)]
pub(super) struct BossTheme {
    pub(super) panel_bg: Color32,
    pub(super) accent: Color32,
}

impl Sc88ProUi {
    pub(crate) fn render_efx_tab(
        &mut self,
        ui: &mut egui::Ui,
        device: &Sc88Pro,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let state = ctx.device_state().clone();
        let cat = catalog();
        let active_algo = cat.find_efx_by_type(state.efx.type_msb, state.efx.type_lsb);
        let active_family = active_algo.map(format::short_efx_group);
        let searching = !self.efx_search.trim().is_empty();
        let compact_viewport = ui.available_height() < 260.0 || ui.available_width() < 600.0;

        let render_efx_family_bar =
            |ui: &mut egui::Ui, efx_search: &mut String, ctx: &mut HostUiContext<'_, Sc88Pro>| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("EFX:").strong());

                    let cur_pos: usize = active_algo.map_or(0, |a| usize::from(a.index));
                    let total_slots = cat.efx.algorithms.len() + 1;
                    if ui
                        .button("<")
                        .on_hover_text("Previous EFX algorithm")
                        .clicked()
                    {
                        let next_pos = if cur_pos == 0 {
                            total_slots - 1
                        } else {
                            cur_pos - 1
                        };
                        efx_search.clear();
                        select_efx_by_slot(next_pos, ctx);
                    }
                    if ui.button(">").on_hover_text("Next EFX algorithm").clicked() {
                        let next_pos = (cur_pos + 1) % total_slots;
                        efx_search.clear();
                        select_efx_by_slot(next_pos, ctx);
                    }

                    let is_thru = active_algo.is_none();
                    if ui
                        .add(
                            egui::Button::new(RichText::new("00 Thru").strong().size(11.5))
                                .selected(is_thru && !searching),
                        )
                        .clicked()
                    {
                        efx_search.clear();
                        if !is_thru {
                            select_efx_by_slot(0, ctx);
                        }
                    }

                    for &family in EFX_FAMILIES {
                        let is_sel = !searching && active_family == Some(family);
                        let accent = format::family_accent(family);
                        let lbl = if is_sel {
                            RichText::new(family)
                                .strong()
                                .size(11.5)
                                .color(Color32::WHITE)
                        } else {
                            RichText::new(family).size(11.5).color(accent)
                        };
                        if ui.add(egui::Button::new(lbl).selected(is_sel)).clicked() {
                            efx_search.clear();
                            if active_family != Some(family) {
                                if let Some(first) = cat
                                    .efx
                                    .algorithms
                                    .iter()
                                    .find(|a| format::short_efx_group(a) == family)
                                {
                                    ctx.push_cmd(Sc88ProCmd::SetEfxType {
                                        type_msb: first.type_msb,
                                        type_lsb: first.type_lsb,
                                    });
                                    ctx.unlatch_context_bank();
                                    ctx.set_status(format!(
                                        "EFX set to {:02}: {} ({:02X} {:02X})",
                                        first.index, first.name, first.type_msb, first.type_lsb
                                    ));
                                }
                            }
                        }
                    }

                    ui.separator();
                    ui.add(
                        egui::TextEdit::singleline(efx_search)
                            .hint_text("Search EFX...")
                            .desired_width(130.0),
                    );
                    if searching && ui.button("X").clicked() {
                        efx_search.clear();
                    }
                });
                ui.separator();
            };

        if !compact_viewport {
            render_efx_family_bar(ui, &mut self.efx_search, ctx);
        }

        let viewport_w = (ui.available_width() - 14.0).max(260.0);

        let scroll_out = egui::ScrollArea::both()
            .id_salt("efx_hardware_scroll")
            .min_scrolled_height(48.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(viewport_w);

                if compact_viewport {
                    render_efx_family_bar(ui, &mut self.efx_search, ctx);
                }

                let visible_algos: Vec<&EfxAlgorithm> = if searching {
                    cat.efx
                        .algorithms
                        .iter()
                        .filter(|a| {
                            let hay = format!(
                                "{:02} {} {} {}",
                                a.index,
                                a.name,
                                format::short_efx_group(a),
                                a.category
                            );
                            fuzzy_score(&self.efx_search, &hay).is_some()
                        })
                        .collect()
                } else if let Some(fam) = active_family {
                    cat.efx
                        .algorithms
                        .iter()
                        .filter(|a| format::short_efx_group(a) == fam)
                        .collect()
                } else {
                    Vec::new()
                };

                if !visible_algos.is_empty() {
                    Frame::new()
                        .fill(Color32::from_rgb(22, 25, 31))
                        .stroke(Stroke::new(1.0, Color32::from_rgb(48, 54, 66)))
                        .corner_radius(CornerRadius::same(5))
                        .inner_margin(Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.set_max_width((viewport_w - 18.0).max(200.0));
                            ui.horizontal_wrapped(|ui| {
                                for algo in visible_algos {
                                    let is_cur = state.efx.type_msb == algo.type_msb
                                        && state.efx.type_lsb == algo.type_lsb;
                                    let theme = format::single_effect_boss_theme(algo);
                                    let lbl = format!("{:02} {}", algo.index, algo.name);
                                    let btn = if is_cur {
                                        egui::Button::new(
                                            RichText::new(lbl)
                                                .strong()
                                                .size(11.5)
                                                .color(Color32::WHITE),
                                        )
                                        .fill(theme.panel_bg)
                                        .stroke(Stroke::new(1.2, theme.accent))
                                    } else {
                                        egui::Button::new(RichText::new(lbl).size(11.5))
                                    };
                                    let resp = ui.add(btn).on_hover_text(format!(
                                        "{:02}: {} ({:02X} {:02X}) — {}",
                                        algo.index,
                                        algo.name,
                                        algo.type_msb,
                                        algo.type_lsb,
                                        algo.category
                                    ));
                                    if resp.clicked() && !is_cur {
                                        ctx.push_cmd(Sc88ProCmd::SetEfxType {
                                            type_msb: algo.type_msb,
                                            type_lsb: algo.type_lsb,
                                        });
                                        ctx.unlatch_context_bank();
                                        ctx.set_status(format!(
                                            "EFX set to {:02}: {} ({:02X} {:02X})",
                                            algo.index, algo.name, algo.type_msb, algo.type_lsb
                                        ));
                                    }
                                }
                            });
                        });
                    ui.add_space(4.0);
                }

                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Part EFX Assign:").strong());
                    for p_idx in 0u8..16u8 {
                        let mut enabled = state.parts[usize::from(p_idx)].efx_enabled;
                        if ctx.learnable_toggle_button(
                            ui,
                            device,
                            Sc88ProParamId::PartEfxEnabled(p_idx),
                            &mut enabled,
                            &format!("P{:02}", p_idx + 1),
                            false,
                        ) {
                            ctx.push_cmd(Sc88ProCmd::SetPartEfxEnabled {
                                part: p_idx,
                                enabled,
                            });
                        }
                    }
                });

                ui.add_space(6.0);

                let rack_inner_w = (viewport_w - 22.0).max(240.0);
                if let Some(algo) = active_algo {
                    let board_state = self
                        .efx_board
                        .layouts
                        .entry((algo.type_msb, algo.type_lsb))
                        .or_default();
                    ui.push_id(("efx_hw_faceplate", algo.type_msb, algo.type_lsb), |ui| {
                        faceplates::render_efx_hardware_faceplate(
                            ui,
                            device,
                            &state,
                            algo,
                            rack_inner_w,
                            board_state,
                            ctx,
                        );
                    });
                } else {
                    hardware_module_frame(
                        ui,
                        "00: THRU — INSERTION EFFECT BYPASSED",
                        Color32::from_gray(140),
                        |ui| {
                            ui.label(
                                "Click any Effect Family above or use < / > to engage an \
                                 Insertion Effect.",
                            );
                        },
                    );
                }

                ui.add_space(8.0);
                render_efx_bottom_strip(ui, device, &state, viewport_w, ctx);
                ui.min_rect().width()
            });
        #[cfg(test)]
        {
            self.last_content_width = self.last_content_width.max(scroll_out.inner);
        }
        let _ = scroll_out;
    }
}

fn select_efx_by_slot(slot: usize, ctx: &mut HostUiContext<'_, Sc88Pro>) {
    let cat = catalog();
    if slot == 0 {
        ctx.push_cmd(Sc88ProCmd::SetEfxType {
            type_msb: 0x00,
            type_lsb: 0x00,
        });
        ctx.unlatch_context_bank();
        ctx.set_status("EFX set to 00: Thru (Bypass)");
    } else if let Some(algo) = cat.efx.algorithms.get(slot - 1) {
        ctx.push_cmd(Sc88ProCmd::SetEfxType {
            type_msb: algo.type_msb,
            type_lsb: algo.type_lsb,
        });
        ctx.unlatch_context_bank();
        ctx.set_status(format!(
            "EFX set to {:02}: {} ({:02X} {:02X})",
            algo.index, algo.name, algo.type_msb, algo.type_lsb
        ));
    }
}

fn render_efx_bottom_strip(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    viewport_w: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let gap = 8.0;
    let render_sends = |ui: &mut egui::Ui, max_w: f32, ctx: &mut HostUiContext<'_, Sc88Pro>| {
        ui.set_max_width(max_w);
        hardware_module_frame(
            ui,
            "EFX SYSTEM SENDS (40 03 17..19 / 1F)",
            Color32::from_rgb(70, 185, 185),
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (lbl, cur, def, id) in [
                        (
                            "To Reverb",
                            state.efx.send_to_reverb,
                            40,
                            Sc88ProParamId::EfxSendToReverb,
                        ),
                        (
                            "To Chorus",
                            state.efx.send_to_chorus,
                            0,
                            Sc88ProParamId::EfxSendToChorus,
                        ),
                        (
                            "To Delay",
                            state.efx.send_to_delay,
                            0,
                            Sc88ProParamId::EfxSendToDelay,
                        ),
                    ] {
                        let mut v = cur;
                        let disp = format!("{v}");
                        if ctx.learnable_knob(
                            ui,
                            device,
                            id,
                            lbl,
                            &mut v,
                            0..=127,
                            def,
                            false,
                            Color32::from_rgb(80, 210, 210),
                            40.0,
                            &disp,
                            None,
                        ) {
                            ctx.push_cmd(Sc88ProCmd::SetParamRaw { id, value: v });
                        }
                    }
                });

                ui.add_space(3.0);
                let mut eq_sw = state.efx.send_eq_switch;
                if ctx.learnable_checkbox(
                    ui,
                    device,
                    Sc88ProParamId::EfxSendEqSwitch,
                    &mut eq_sw,
                    "Route EFX through Master 2-Band EQ (40 03 1F)",
                    true,
                ) {
                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                        id: Sc88ProParamId::EfxSendEqSwitch,
                        value: u8::from(eq_sw),
                    });
                }
            },
        );
    };

    let render_ctrls = |ui: &mut egui::Ui, max_w: f32, ctx: &mut HostUiContext<'_, Sc88Pro>| {
        ui.set_max_width(max_w);
        hardware_module_frame(
            ui,
            "EFX REALTIME CONTROLLERS (40 03 1B..1E)",
            Color32::from_rgb(95, 175, 250),
            |ui| {
                let inner_w = (max_w - 24.0).max(180.0);
                if inner_w >= 340.0 {
                    let slot_w = ((inner_w - 10.0) / 2.0).floor();
                    ui.horizontal_top(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(slot_w);
                            controls::render_efx_control_slot(
                                ui,
                                device,
                                "Control 1 [C1]",
                                state.efx.control_source_1,
                                state.efx.control_depth_1,
                                Sc88ProParamId::EfxControlSource1,
                                Sc88ProParamId::EfxControlDepth1,
                                (slot_w - 12.0).clamp(115.0, 155.0),
                                ctx,
                            );
                        });
                        ui.vertical(|ui| {
                            ui.set_width(slot_w);
                            controls::render_efx_control_slot(
                                ui,
                                device,
                                "Control 2 [C2]",
                                state.efx.control_source_2,
                                state.efx.control_depth_2,
                                Sc88ProParamId::EfxControlSource2,
                                Sc88ProParamId::EfxControlDepth2,
                                (slot_w - 12.0).clamp(115.0, 155.0),
                                ctx,
                            );
                        });
                    });
                } else {
                    let combo_w = (inner_w - 12.0).clamp(115.0, 180.0);
                    controls::render_efx_control_slot(
                        ui,
                        device,
                        "Control 1 [C1]",
                        state.efx.control_source_1,
                        state.efx.control_depth_1,
                        Sc88ProParamId::EfxControlSource1,
                        Sc88ProParamId::EfxControlDepth1,
                        combo_w,
                        ctx,
                    );
                    ui.separator();
                    controls::render_efx_control_slot(
                        ui,
                        device,
                        "Control 2 [C2]",
                        state.efx.control_source_2,
                        state.efx.control_depth_2,
                        Sc88ProParamId::EfxControlSource2,
                        Sc88ProParamId::EfxControlDepth2,
                        combo_w,
                        ctx,
                    );
                }
            },
        );
    };

    if viewport_w >= 780.0 {
        let col_w = ((viewport_w - gap) / 2.0).floor();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.vertical(|ui| {
                ui.set_width(col_w);
                render_sends(ui, col_w, ctx);
            });
            ui.vertical(|ui| {
                ui.set_width(col_w);
                render_ctrls(ui, col_w, ctx);
            });
        });
    } else {
        render_sends(ui, viewport_w, ctx);
        ui.add_space(6.0);
        render_ctrls(ui, viewport_w, ctx);
    }
}
