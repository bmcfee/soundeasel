//! Performance Splits/Layers, Linear Hz Detune, 64-Voice Reserve, Super-Part Unison,
//! and 16×18 MIDI Rx Filter Matrix tab (`Perf`) for [`Sc88ProUi`].

use egui::{
    Color32, CornerRadius, CursorIcon, Frame, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2,
};
use midi_host_core::SynthDevice;
use midi_host_ui::viz::{
    color_with_alpha, segmented_toggle, COLOR_PRIMARY_BLUE, COLOR_SECONDARY_AMBER,
};
use midi_host_ui::HostUiContext;

use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId};
use crate::protocol::MAX_VOICE_RESERVE_TOTAL;
use crate::state::{RxSwitch, Sc88ProState};
use crate::super_part::MAX_SUPER_PART_LAYERS;

use super::{hardware_module_frame, midi_note_name, Sc88ProUi};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PerfSubTab {
    #[default]
    SplitsVoices,
    SuperPart,
    RxFilters,
}

const CHANNEL_PALETTE: [Color32; 16] = [
    Color32::from_rgb(63, 144, 218),  // Ch 1
    Color32::from_rgb(78, 198, 155),  // Ch 2
    Color32::from_rgb(245, 166, 35),  // Ch 3
    Color32::from_rgb(224, 98, 130),  // Ch 4
    Color32::from_rgb(160, 130, 240), // Ch 5
    Color32::from_rgb(95, 205, 230),  // Ch 6
    Color32::from_rgb(195, 210, 75),  // Ch 7
    Color32::from_rgb(245, 120, 75),  // Ch 8
    Color32::from_rgb(115, 165, 245), // Ch 9
    Color32::from_rgb(255, 169, 14),  // Ch 10 (Drums amber)
    Color32::from_rgb(105, 220, 130), // Ch 11
    Color32::from_rgb(215, 115, 220), // Ch 12
    Color32::from_rgb(235, 190, 95),  // Ch 13
    Color32::from_rgb(120, 215, 200), // Ch 14
    Color32::from_rgb(235, 115, 100), // Ch 15
    Color32::from_rgb(155, 175, 215), // Ch 16
];

#[inline]
fn channel_color(ch: u8) -> Color32 {
    if ch < 16 {
        CHANNEL_PALETTE[usize::from(ch)]
    } else {
        Color32::from_gray(95)
    }
}

#[inline]
fn is_black_key(note: u8) -> bool {
    matches!(note % 12, 1 | 3 | 6 | 8 | 10)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum RangeDragMode {
    #[default]
    LowHandle,
    HighHandle,
    MoveWindow {
        anchor_note: u8,
        span: u8,
    },
}

impl Sc88ProUi {
    pub(super) fn render_performance_tab(
        &mut self,
        ui: &mut egui::Ui,
        device: &Sc88Pro,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let state = ctx.device_state().clone();
        let active_part = state.selected_part.min(15);
        let viewport_w = (ui.available_width() - 14.0).max(260.0);

        let _scroll_out = egui::ScrollArea::both()
            .id_salt("perf_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(viewport_w);

                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Performance View:").strong().size(11.0));
                    segmented_toggle(
                        ui,
                        &mut self.perf_subtab,
                        &[
                            (PerfSubTab::SplitsVoices, "Splits & 64-Voice Reserve"),
                            (PerfSubTab::SuperPart, "Super-Part Unison"),
                            (PerfSubTab::RxFilters, "MIDI Rx Filters"),
                        ],
                    );
                    ui.separator();
                    let rx_ch = state.parts[usize::from(active_part)].midi_channel;
                    let ch_lbl = if rx_ch < 16 {
                        format!("Ch {}", rx_ch + 1)
                    } else {
                        "OFF".to_string()
                    };
                    ui.label(
                        RichText::new(format!("Focused: Part {:02} ({ch_lbl})", active_part + 1))
                            .monospace()
                            .size(11.0)
                            .color(channel_color(rx_ch)),
                    );
                });
                ui.add_space(4.0);

                match self.perf_subtab {
                    PerfSubTab::SplitsVoices => {
                        self.render_splits_and_voices(
                            ui,
                            device,
                            &state,
                            active_part,
                            viewport_w,
                            ctx,
                        );
                    }
                    PerfSubTab::SuperPart => {
                        self.render_super_part_builder(ui, &state, viewport_w, ctx);
                    }
                    PerfSubTab::RxFilters => {
                        self.render_rx_filters_grid(
                            ui,
                            device,
                            &state,
                            active_part,
                            viewport_w,
                            ctx,
                        );
                    }
                }
            });

        #[cfg(test)]
        {
            self.last_content_width = self.last_content_width.max(_scroll_out.content_size.x);
        }
    }

    fn render_splits_and_voices(
        &mut self,
        ui: &mut egui::Ui,
        device: &Sc88Pro,
        state: &Sc88ProState,
        active_part: u8,
        viewport_w: f32,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        hardware_module_frame(
            ui,
            "16-PART KEYBOARD SPLIT / LAYER MAP (40 1x 1D..1E & VELOCITY ZONES)",
            COLOR_PRIMARY_BLUE,
            |ui| {
                let inner_w = (viewport_w - 28.0).max(200.0);
                ui.set_max_width(inner_w);
                let gutter_w = if inner_w < 540.0 { 64.0 } else { 88.0 };
                let ruler_h = 16.0;
                let row_h = 13.0;
                let total_h = ruler_h + row_h * 16.0 + 4.0;
                let (map_rect, _) =
                    ui.allocate_exact_size(Vec2::new(inner_w, total_h), Sense::hover());

                let painter = ui.painter_at(map_rect);
                painter.rect_filled(
                    map_rect,
                    CornerRadius::same(4),
                    Color32::from_rgb(16, 18, 23),
                );

                let piano_left = map_rect.left() + gutter_w;
                let piano_right = (map_rect.right() - 6.0).max(piano_left + 40.0);
                let piano_w = piano_right - piano_left;

                // Subtle black-key vertical stripes across the grid
                for note in 0u8..=127u8 {
                    let x0 = piano_left + (f32::from(note) / 128.0) * piano_w;
                    let x1 = piano_left + (f32::from(note + 1) / 128.0) * piano_w;
                    if is_black_key(note) {
                        painter.rect_filled(
                            Rect::from_min_max(
                                Pos2::new(x0, map_rect.top() + ruler_h),
                                Pos2::new(x1, map_rect.bottom() - 2.0),
                            ),
                            CornerRadius::ZERO,
                            Color32::from_rgba_premultiplied(0, 0, 0, 55),
                        );
                    }
                    if note % 12 == 0 {
                        painter.line_segment(
                            [
                                Pos2::new(x0, map_rect.top()),
                                Pos2::new(x0, map_rect.bottom() - 2.0),
                            ],
                            Stroke::new(1.0, Color32::from_gray(42)),
                        );
                        if piano_w >= 260.0 || note % 24 == 0 {
                            painter.text(
                                Pos2::new(x0 + 2.0, map_rect.top() + 2.0),
                                egui::Align2::LEFT_TOP,
                                midi_note_name(note),
                                egui::FontId::monospace(9.0),
                                Color32::from_gray(165),
                            );
                        }
                    }
                }

                for part_idx in 0u8..16u8 {
                    let p = &state.parts[usize::from(part_idx)];
                    let y0 = map_rect.top() + ruler_h + f32::from(part_idx) * row_h;
                    let row_rect = Rect::from_min_size(
                        Pos2::new(map_rect.left() + 2.0, y0),
                        Vec2::new(inner_w - 4.0, row_h - 1.0),
                    );
                    let is_active = part_idx == active_part;
                    let ch_col = channel_color(p.midi_channel);

                    if is_active {
                        painter.rect_filled(
                            row_rect,
                            CornerRadius::same(2),
                            color_with_alpha(COLOR_PRIMARY_BLUE, 0.14),
                        );
                    }

                    let ch_str = if p.midi_channel < 16 {
                        format!("C{:02}", p.midi_channel + 1)
                    } else {
                        "OFF".to_string()
                    };
                    let badge_text = if gutter_w >= 80.0 {
                        format!("P{:02} {ch_str}", part_idx + 1)
                    } else {
                        format!("{:02}/{ch_str}", part_idx + 1)
                    };
                    painter.rect_filled(
                        Rect::from_center_size(
                            Pos2::new(map_rect.left() + 7.0, row_rect.center().y),
                            Vec2::new(6.0, row_h - 4.0),
                        ),
                        CornerRadius::same(1),
                        ch_col,
                    );
                    painter.text(
                        Pos2::new(map_rect.left() + 13.0, row_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        badge_text,
                        egui::FontId::monospace(9.5),
                        if is_active {
                            Color32::WHITE
                        } else {
                            Color32::from_gray(190)
                        },
                    );

                    let low = p.key_range_low.min(p.key_range_high);
                    let high = p.key_range_high.max(low);
                    let bar_left = piano_left + (f32::from(low) / 128.0) * piano_w;
                    let bar_right =
                        (piano_left + (f32::from(high + 1) / 128.0) * piano_w).max(bar_left + 6.0);
                    let bar_rect = Rect::from_min_max(
                        Pos2::new(bar_left, row_rect.top() + 1.5),
                        Pos2::new(bar_right, row_rect.bottom() - 1.5),
                    );

                    // Velocity-zone shading: depth modulates fill intensity, offset shifts warm/cool edge
                    let vel_norm = (f32::from(p.vel_sense_depth) / 127.0).clamp(0.15, 1.0);
                    let alpha = 0.24 + vel_norm * 0.54;
                    let bar_fill = if p.midi_channel < 16 {
                        color_with_alpha(ch_col, alpha)
                    } else {
                        Color32::from_gray(60)
                    };
                    painter.rect_filled(bar_rect, CornerRadius::same(2), bar_fill);

                    // Inner velocity offset bar height indicator along bottom edge
                    let vel_off_frac = (f32::from(p.vel_sense_offset) / 127.0).clamp(0.05, 1.0);
                    let off_h = (bar_rect.height() * 0.35 * vel_off_frac).max(1.5);
                    painter.rect_filled(
                        Rect::from_min_max(
                            Pos2::new(bar_rect.left(), bar_rect.bottom() - off_h),
                            bar_rect.max,
                        ),
                        CornerRadius::ZERO,
                        color_with_alpha(COLOR_SECONDARY_AMBER, 0.62),
                    );

                    // Left/Right handles
                    let handle_stroke = Stroke::new(
                        if is_active { 1.4 } else { 0.9 },
                        if is_active { Color32::WHITE } else { ch_col },
                    );
                    painter.rect_stroke(
                        bar_rect,
                        CornerRadius::same(2),
                        handle_stroke,
                        egui::StrokeKind::Inside,
                    );
                    painter.rect_filled(
                        Rect::from_min_size(bar_rect.min, Vec2::new(3.0, bar_rect.height())),
                        CornerRadius::ZERO,
                        Color32::from_gray(235),
                    );
                    painter.rect_filled(
                        Rect::from_min_size(
                            Pos2::new(
                                (bar_rect.right() - 3.0).max(bar_rect.left()),
                                bar_rect.top(),
                            ),
                            Vec2::new(3.0, bar_rect.height()),
                        ),
                        CornerRadius::ZERO,
                        Color32::from_gray(235),
                    );

                    // Interactive lane hitbox for selecting part and dragging L/R key range handles
                    let drag_rect = Rect::from_min_max(
                        Pos2::new(piano_left, row_rect.top()),
                        Pos2::new(piano_right, row_rect.bottom()),
                    );
                    let resp = ui.interact(
                        drag_rect,
                        ui.make_persistent_id(("sc88pro_split_lane", part_idx)),
                        Sense::click_and_drag(),
                    );
                    let mode_id = ui.make_persistent_id(("sc88pro_split_mode", part_idx));

                    if resp.clicked() && part_idx != active_part {
                        ctx.push_cmd(Sc88ProCmd::SelectPart { part: part_idx });
                        ctx.unlatch_context_bank();
                    }
                    if resp.double_clicked() {
                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                            id: Sc88ProParamId::PartKeyRangeLow(part_idx),
                            value: 0,
                        });
                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                            id: Sc88ProParamId::PartKeyRangeHigh(part_idx),
                            value: 127,
                        });
                    }
                    if resp.drag_started() {
                        if part_idx != active_part {
                            ctx.push_cmd(Sc88ProCmd::SelectPart { part: part_idx });
                            ctx.unlatch_context_bank();
                        }
                        if let Some(pos) = resp.interact_pointer_pos() {
                            let near_left = (pos.x - bar_rect.left()).abs() <= 8.0;
                            let near_right = (pos.x - bar_rect.right()).abs() <= 8.0;
                            let mode = if near_left && (!near_right || pos.x <= bar_rect.center().x)
                            {
                                RangeDragMode::LowHandle
                            } else if near_right {
                                RangeDragMode::HighHandle
                            } else if pos.x >= bar_rect.left() && pos.x <= bar_rect.right() {
                                let anchor = (((pos.x - piano_left) / piano_w).clamp(0.0, 1.0)
                                    * 127.0)
                                    .round() as u8;
                                RangeDragMode::MoveWindow {
                                    anchor_note: anchor,
                                    span: high.saturating_sub(low),
                                }
                            } else if pos.x < bar_rect.left() {
                                RangeDragMode::LowHandle
                            } else {
                                RangeDragMode::HighHandle
                            };
                            ui.ctx().data_mut(|d| d.insert_temp(mode_id, mode));
                        }
                    } else if resp.dragged() {
                        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                        if let (Some(pos), Some(mode)) = (
                            resp.interact_pointer_pos(),
                            ui.ctx().data(|d| d.get_temp::<RangeDragMode>(mode_id)),
                        ) {
                            let pointer_note = (((pos.x - piano_left) / piano_w).clamp(0.0, 1.0)
                                * 127.0)
                                .round() as i16;
                            match mode {
                                RangeDragMode::LowHandle => {
                                    let next_low = (pointer_note.clamp(0, i16::from(high))) as u8;
                                    if next_low != p.key_range_low {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id: Sc88ProParamId::PartKeyRangeLow(part_idx),
                                            value: next_low,
                                        });
                                    }
                                }
                                RangeDragMode::HighHandle => {
                                    let next_high = (pointer_note.clamp(i16::from(low), 127)) as u8;
                                    if next_high != p.key_range_high {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id: Sc88ProParamId::PartKeyRangeHigh(part_idx),
                                            value: next_high,
                                        });
                                    }
                                }
                                RangeDragMode::MoveWindow { anchor_note, span } => {
                                    let delta = pointer_note - i16::from(anchor_note);
                                    let max_start = 127i16 - i16::from(span);
                                    let next_low =
                                        (i16::from(low) + delta).clamp(0, max_start) as u8;
                                    let next_high = next_low + span;
                                    if next_low != p.key_range_low || next_high != p.key_range_high
                                    {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id: Sc88ProParamId::PartKeyRangeLow(part_idx),
                                            value: next_low,
                                        });
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id: Sc88ProParamId::PartKeyRangeHigh(part_idx),
                                            value: next_high,
                                        });
                                        ui.ctx().data_mut(|d| {
                                            d.insert_temp(
                                                mode_id,
                                                RangeDragMode::MoveWindow {
                                                    anchor_note: pointer_note.clamp(0, 127) as u8,
                                                    span,
                                                },
                                            );
                                        });
                                    }
                                }
                            }
                        }
                    } else if resp.drag_stopped() {
                        ui.ctx()
                            .data_mut(|d| d.remove_temp::<RangeDragMode>(mode_id));
                    }

                    let tip = format!(
                        "Part {:02} ({ch_str}) • Key Range: {} ({low}) .. {} ({high})\nVel Depth: {} • Vel Offset: {} • Fine Offset: {:+.1} Hz\nDrag bar edges to split/layer • Drag middle to slide • Double-click resets full range",
                        part_idx + 1,
                        midi_note_name(low),
                        midi_note_name(high),
                        p.vel_sense_depth,
                        p.vel_sense_offset,
                        f32::from(p.pitch_offset_fine_tenths) / 10.0,
                    );
                    resp.on_hover_text(tip);
                }
            },
        );

        ui.add_space(4.0);

        let p = &state.parts[usize::from(active_part)];
        hardware_module_frame(
            ui,
            &format!("ACTIVE PART {:02} PERFORMANCE CONTROLS", active_part + 1),
            channel_color(p.midi_channel),
            |ui| {
                let inner_w = (viewport_w - 28.0).max(200.0);
                ui.set_max_width(inner_w);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Rx Ch:").size(10.5));
                    let mut ch = p.midi_channel;
                    const CH_OPTS: [(u8, &str); 17] = [
                        (0, "Ch 1"),
                        (1, "Ch 2"),
                        (2, "Ch 3"),
                        (3, "Ch 4"),
                        (4, "Ch 5"),
                        (5, "Ch 6"),
                        (6, "Ch 7"),
                        (7, "Ch 8"),
                        (8, "Ch 9"),
                        (9, "Ch 10"),
                        (10, "Ch 11"),
                        (11, "Ch 12"),
                        (12, "Ch 13"),
                        (13, "Ch 14"),
                        (14, "Ch 15"),
                        (15, "Ch 16"),
                        (16, "OFF"),
                    ];
                    if ctx.learnable_combo(
                        ui,
                        device,
                        ("perf_rx_ch", active_part),
                        Sc88ProParamId::PartRxChannel(active_part),
                        &mut ch,
                        &CH_OPTS,
                        active_part,
                        68.0,
                    ) {
                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                            id: Sc88ProParamId::PartRxChannel(active_part),
                            value: ch,
                        });
                    }

                    ui.separator();
                    ui.label(RichText::new("Mode:").size(10.5));
                    let mut poly = p.poly_mode;
                    let lbl = if poly { "Poly" } else { "Mono" };
                    if ctx.learnable_toggle(
                        ui,
                        device,
                        Sc88ProParamId::PartMonoPoly(active_part),
                        &mut poly,
                        lbl,
                        true,
                    ) {
                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                            id: Sc88ProParamId::PartMonoPoly(active_part),
                            value: u8::from(poly),
                        });
                    }

                    ui.separator();
                    ui.label(RichText::new("Key L:").size(10.5));
                    let mut kl = p.key_range_low;
                    if ctx.learnable_drag(
                        ui,
                        device,
                        Sc88ProParamId::PartKeyRangeLow(active_part),
                        &mut kl,
                        0..=127,
                        0,
                        0.4,
                    ) {
                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                            id: Sc88ProParamId::PartKeyRangeLow(active_part),
                            value: kl,
                        });
                    }
                    ui.label(
                        RichText::new(midi_note_name(kl))
                            .monospace()
                            .size(10.0)
                            .weak(),
                    );

                    ui.label(RichText::new("Key H:").size(10.5));
                    let mut kh = p.key_range_high;
                    if ctx.learnable_drag(
                        ui,
                        device,
                        Sc88ProParamId::PartKeyRangeHigh(active_part),
                        &mut kh,
                        0..=127,
                        127,
                        0.4,
                    ) {
                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                            id: Sc88ProParamId::PartKeyRangeHigh(active_part),
                            value: kh,
                        });
                    }
                    ui.label(
                        RichText::new(midi_note_name(kh))
                            .monospace()
                            .size(10.0)
                            .weak(),
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Vel Depth:").size(10.5));
                    let mut vd = p.vel_sense_depth;
                    if ctx.learnable_drag(
                        ui,
                        device,
                        Sc88ProParamId::PartVelSenseDepth(active_part),
                        &mut vd,
                        0..=127,
                        64,
                        0.4,
                    ) {
                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                            id: Sc88ProParamId::PartVelSenseDepth(active_part),
                            value: vd,
                        });
                    }

                    ui.label(RichText::new("Vel Off:").size(10.5));
                    let mut vo = p.vel_sense_offset;
                    if ctx.learnable_drag(
                        ui,
                        device,
                        Sc88ProParamId::PartVelSenseOffset(active_part),
                        &mut vo,
                        0..=127,
                        64,
                        0.4,
                    ) {
                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                            id: Sc88ProParamId::PartVelSenseOffset(active_part),
                            value: vo,
                        });
                    }

                    ui.separator();
                    ui.label(RichText::new("Lin Hz:").size(10.5));
                    let mut hz = f32::from(p.pitch_offset_fine_tenths) / 10.0;
                    let hz_resp = ui
                        .add(
                            egui::DragValue::new(&mut hz)
                                .range(-12.0..=12.0)
                                .speed(0.1)
                                .fixed_decimals(1)
                                .suffix(" Hz"),
                        )
                        .on_hover_text(
                            "SC-88Pro Pitch Offset Fine (40 1x 17..18, ±12.0 Hz linear beat detune)",
                        );
                    if hz_resp.double_clicked() {
                        ctx.push_cmd(Sc88ProCmd::SetPartPitchOffsetFineTenths {
                            part: active_part,
                            tenths: 0,
                        });
                    } else if hz_resp.changed() {
                        ctx.push_cmd(Sc88ProCmd::SetPartPitchOffsetFineTenths {
                            part: active_part,
                            tenths: (hz * 10.0).round() as i16,
                        });
                    }
                    if ctx.attach_learn_chrome(
                        device,
                        &hz_resp,
                        &Sc88ProParamId::PartPitchOffsetFine(active_part),
                    ) {
                        ctx.push_cmd(Sc88ProCmd::SetPartPitchOffsetFineTenths {
                            part: active_part,
                            tenths: 0,
                        });
                    }

                    ui.separator();
                    ui.label(RichText::new("Map-0 Target:").size(10.5))
                        .on_hover_text(
                            "Tone Map-0 Number (40 4x 01): selects which map Bank LSB 00 (SELECTED) aliases on this part (01=SC-55, 02=SC-88, 03=SC-88Pro Native)",
                        );
                    let mut map0 = p.tone_map0_number;
                    const MAP0_OPTS: [(u8, &str); 3] = [
                        (1, "01: SC-55"),
                        (2, "02: SC-88"),
                        (3, "03: SC-88Pro"),
                    ];
                    if ctx.learnable_combo(
                        ui,
                        device,
                        ("perf_map0", active_part),
                        Sc88ProParamId::PartToneMap0Number(active_part),
                        &mut map0,
                        &MAP0_OPTS,
                        3,
                        86.0,
                    ) {
                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                            id: Sc88ProParamId::PartToneMap0Number(active_part),
                            value: map0,
                        });
                    }
                });
            },
        );

        ui.add_space(4.0);

        let used_total: u16 = state
            .system
            .voice_reserve
            .iter()
            .map(|&v| u16::from(v))
            .sum();
        let free_voices = MAX_VOICE_RESERVE_TOTAL.saturating_sub(used_total.min(64) as u8);
        hardware_module_frame(
            ui,
            &format!("64-VOICE RESERVE ALLOCATION (40 01 10) — USED {used_total} / 64 (FREE {free_voices})"),
            COLOR_SECONDARY_AMBER,
            |ui| {
                let inner_w = (viewport_w - 28.0).max(200.0);
                ui.set_max_width(inner_w);
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button("Reset All (0)").clicked() {
                        ctx.push_cmd(Sc88ProCmd::ResetVoiceReserves);
                    }
                    ui.label(
                        RichText::new("Total reserved voices across all 16 parts cannot exceed 64.")
                            .size(10.0)
                            .weak(),
                    );
                });

                // 64-voice stacked bar
                let (bar_rect, _) =
                    ui.allocate_exact_size(Vec2::new(inner_w, 20.0), Sense::hover());
                let painter = ui.painter_at(bar_rect);
                painter.rect_filled(bar_rect, CornerRadius::same(4), Color32::from_rgb(20, 22, 28));
                let mut cursor_x = bar_rect.left();
                for part_idx in 0u8..16u8 {
                    let v = state.system.voice_reserve[usize::from(part_idx)];
                    if v == 0 {
                        continue;
                    }
                    let seg_w = (f32::from(v) / 64.0) * inner_w;
                    let seg_rect = Rect::from_min_max(
                        Pos2::new(cursor_x, bar_rect.top() + 1.0),
                        Pos2::new((cursor_x + seg_w).min(bar_rect.right()), bar_rect.bottom() - 1.0),
                    );
                    let col = channel_color(state.parts[usize::from(part_idx)].midi_channel);
                    painter.rect_filled(seg_rect, CornerRadius::same(2), col);
                    if seg_w >= 26.0 {
                        painter.text(
                            seg_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            format!("P{}:{v}", part_idx + 1),
                            egui::FontId::monospace(9.5),
                            Color32::from_rgb(16, 18, 22),
                        );
                    }
                    let seg_resp = ui.interact(
                        seg_rect,
                        ui.make_persistent_id(("vr_seg", part_idx)),
                        Sense::click(),
                    );
                    if seg_resp.clicked() {
                        ctx.push_cmd(Sc88ProCmd::SelectPart { part: part_idx });
                        ctx.unlatch_context_bank();
                    }
                    seg_resp.on_hover_text(format!("Part {:02}: {v} reserved voices", part_idx + 1));
                    cursor_x += seg_w;
                }
                if free_voices > 0 && cursor_x < bar_rect.right() - 2.0 {
                    let free_rect = Rect::from_min_max(
                        Pos2::new(cursor_x, bar_rect.top() + 1.0),
                        Pos2::new(bar_rect.right() - 1.0, bar_rect.bottom() - 1.0),
                    );
                    if free_rect.width() >= 54.0 {
                        painter.text(
                            free_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            format!("Free: {free_voices}"),
                            egui::FontId::monospace(9.5),
                            Color32::from_gray(165),
                        );
                    }
                }
                painter.rect_stroke(
                    bar_rect,
                    CornerRadius::same(4),
                    Stroke::new(1.0, Color32::from_gray(65)),
                    egui::StrokeKind::Inside,
                );

                ui.add_space(4.0);
                let cols = if inner_w >= 620.0 { 8usize } else { 4usize };
                egui::Grid::new("sc88pro_voice_reserve_grid")
                    .num_columns(cols)
                    .spacing([4.0, 4.0])
                    .show(ui, |ui| {
                        for part_idx in 0u8..16u8 {
                            let cur = state.system.voice_reserve[usize::from(part_idx)];
                            let max_for_part = cur.saturating_add(free_voices).min(64);
                            let is_sel = part_idx == active_part;
                            let col =
                                channel_color(state.parts[usize::from(part_idx)].midi_channel);
                            Frame::new()
                                .fill(if is_sel {
                                    color_with_alpha(COLOR_PRIMARY_BLUE, 0.15)
                                } else {
                                    Color32::from_rgb(20, 23, 29)
                                })
                                .stroke(Stroke::new(
                                    1.0,
                                    if is_sel { col } else { Color32::from_gray(48) },
                                ))
                                .corner_radius(CornerRadius::same(3))
                                .inner_margin(Margin::symmetric(4, 2))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 2.0;
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(format!(
                                                        "P{:02}",
                                                        part_idx + 1
                                                    ))
                                                    .monospace()
                                                    .size(10.0)
                                                    .color(col),
                                                )
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            ctx.push_cmd(Sc88ProCmd::SelectPart {
                                                part: part_idx,
                                            });
                                            ctx.unlatch_context_bank();
                                        }
                                        let mut v = cur;
                                        let drag = ui.add(
                                            egui::DragValue::new(&mut v)
                                                .range(0..=max_for_part)
                                                .speed(0.25),
                                        );
                                        if drag.changed() {
                                            ctx.push_cmd(Sc88ProCmd::SetVoiceReserve {
                                                part: part_idx,
                                                voices: v,
                                            });
                                        }
                                    });
                                });
                            if usize::from(part_idx + 1) % cols == 0 {
                                ui.end_row();
                            }
                        }
                    });
            },
        );
    }

    fn selected_super_parts(&self) -> Vec<u8> {
        (0u8..16u8)
            .filter(|&p| (self.super_part_mask & (1u16 << p)) != 0)
            .take(MAX_SUPER_PART_LAYERS)
            .collect()
    }

    fn render_super_part_builder(
        &mut self,
        ui: &mut egui::Ui,
        state: &Sc88ProState,
        viewport_w: f32,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let selected = self.selected_super_parts();
        hardware_module_frame(
            ui,
            "SUPER-PART UNISON / LAYER BUILDER (2–4 PARTS)",
            COLOR_PRIMARY_BLUE,
            |ui| {
                ui.set_max_width((viewport_w - 28.0).max(200.0));
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Layers (select 2–4):").strong().size(10.5));
                    for p in 0u8..16u8 {
                        let bit = 1u16 << p;
                        let is_on = (self.super_part_mask & bit) != 0;
                        let count = self.super_part_mask.count_ones() as usize;
                        let can_toggle = is_on || count < MAX_SUPER_PART_LAYERS;
                        let resp = ui.add_enabled(
                            can_toggle,
                            egui::Button::new(format!("P{:02}", p + 1)).selected(is_on),
                        );
                        if resp.clicked() {
                            if is_on && count > 2 {
                                self.super_part_mask &= !bit;
                            } else if !is_on && count < MAX_SUPER_PART_LAYERS {
                                self.super_part_mask |= bit;
                            }
                        }
                    }
                });

                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Shared Rx Ch:").size(10.5));
                    egui::ComboBox::from_id_salt("super_part_link_ch")
                        .selected_text(format!("Ch {}", self.super_link_channel + 1))
                        .width(68.0)
                        .show_ui(ui, |ui| {
                            for ch in 0u8..16u8 {
                                ui.selectable_value(
                                    &mut self.super_link_channel,
                                    ch,
                                    format!("Ch {}", ch + 1),
                                );
                            }
                        });
                    if ui.button("Link Layers to Rx Ch").clicked() && selected.len() >= 2 {
                        ctx.push_cmd(Sc88ProCmd::ApplySuperPartLink {
                            parts: selected.clone(),
                            channel: self.super_link_channel,
                        });
                    }
                });

                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Lin Hz Spread:").size(10.5));
                    let mut hz = f32::from(self.super_detune_hz_tenths) / 10.0;
                    if ui
                        .add(
                            egui::Slider::new(&mut hz, 0.0..=12.0)
                                .fixed_decimals(1)
                                .suffix(" Hz"),
                        )
                        .changed()
                    {
                        self.super_detune_hz_tenths = (hz * 10.0).round() as i16;
                        if selected.len() >= 2 {
                            ctx.push_cmd(Sc88ProCmd::ApplySuperPartDetuneHzTenths {
                                parts: selected.clone(),
                                max_tenths: self.super_detune_hz_tenths,
                            });
                        }
                    }

                    ui.separator();
                    ui.label(RichText::new("Cent Spread:").size(10.5));
                    if ui
                        .add(egui::Slider::new(&mut self.super_detune_cents, 0..=63))
                        .changed()
                        && selected.len() >= 2
                    {
                        ctx.push_cmd(Sc88ProCmd::ApplySuperPartDetuneCents {
                            parts: selected.clone(),
                            max_raw_offset: i16::from(self.super_detune_cents),
                        });
                    }

                    ui.separator();
                    ui.label(RichText::new("Pan Width:").size(10.5));
                    if ui
                        .add(egui::Slider::new(&mut self.super_pan_width, 0..=63))
                        .changed()
                        && selected.len() >= 2
                    {
                        ctx.push_cmd(Sc88ProCmd::ApplySuperPartPanWidth {
                            parts: selected.clone(),
                            width: self.super_pan_width,
                        });
                    }
                });

                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Layer Level:").size(10.5));
                    let lvl_changed = ui
                        .add(egui::Slider::new(&mut self.super_base_level, 0..=127))
                        .changed();
                    ui.label(RichText::new("Tilt:").size(10.5));
                    let tilt_changed = ui
                        .add(egui::Slider::new(&mut self.super_level_tilt, -64..=64))
                        .changed();
                    if (lvl_changed || tilt_changed) && selected.len() >= 2 {
                        ctx.push_cmd(Sc88ProCmd::ApplySuperPartLevelBalance {
                            parts: selected.clone(),
                            base_level: self.super_base_level,
                            tilt: self.super_level_tilt,
                        });
                    }
                });

                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Shared TVF/TVA:").strong().size(10.5));
                    let mut c_changed = false;
                    ui.label("Cutoff:");
                    c_changed |= ui
                        .add(egui::DragValue::new(&mut self.super_cutoff).range(0..=127))
                        .changed();
                    ui.label("Reso:");
                    c_changed |= ui
                        .add(egui::DragValue::new(&mut self.super_resonance).range(0..=127))
                        .changed();
                    ui.label("Atk:");
                    c_changed |= ui
                        .add(egui::DragValue::new(&mut self.super_attack).range(0..=127))
                        .changed();
                    ui.label("Rel:");
                    c_changed |= ui
                        .add(egui::DragValue::new(&mut self.super_release).range(0..=127))
                        .changed();
                    if c_changed && selected.len() >= 2 {
                        ctx.push_cmd(Sc88ProCmd::ApplySuperPartTvfTva {
                            parts: selected.clone(),
                            cutoff: self.super_cutoff,
                            resonance: self.super_resonance,
                            attack: self.super_attack,
                            release: self.super_release,
                        });
                    }
                });

                ui.separator();
                ui.label(RichText::new("Active Super-Part Layers:").size(10.5).weak());
                egui::Grid::new("super_part_layer_table")
                    .num_columns(7)
                    .spacing([12.0, 4.0])
                    .striped(true)
                    .show(ui, |ui| {
                        for h in ["Part", "RxCh", "Lin Hz", "Fine", "Pan", "Level", "Cutoff"] {
                            ui.label(RichText::new(h).strong().size(10.0));
                        }
                        ui.end_row();
                        for p in selected {
                            let ps = &state.parts[usize::from(p)];
                            ui.label(RichText::new(format!("P{:02}", p + 1)).monospace());
                            ui.label(
                                RichText::new(if ps.midi_channel < 16 {
                                    format!("Ch {}", ps.midi_channel + 1)
                                } else {
                                    "OFF".to_string()
                                })
                                .monospace(),
                            );
                            ui.label(
                                RichText::new(format!(
                                    "{:+.1} Hz",
                                    f32::from(ps.pitch_offset_fine_tenths) / 10.0
                                ))
                                .monospace(),
                            );
                            ui.label(
                                RichText::new(format!("{:+}", i32::from(ps.fine_tune) - 64))
                                    .monospace(),
                            );
                            ui.label(RichText::new(super::format_pan_gs(ps.pan)).monospace());
                            ui.label(RichText::new(format!("{}", ps.level)).monospace());
                            ui.label(
                                RichText::new(format!("{:+}", i32::from(ps.cutoff) - 64))
                                    .monospace(),
                            );
                            ui.end_row();
                        }
                    });
            },
        );
    }

    fn render_rx_filters_grid(
        &mut self,
        ui: &mut egui::Ui,
        device: &Sc88Pro,
        state: &Sc88ProState,
        active_part: u8,
        viewport_w: f32,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        hardware_module_frame(
            ui,
            "16×18 MIDI RECEIVE (Rx.) FILTER MATRIX (40 1x 03..12, 23..24)",
            COLOR_PRIMARY_BLUE,
            |ui| {
                ui.set_max_width((viewport_w - 28.0).max(200.0));
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("Part {:02}:", active_part + 1)).strong());
                    if ui.button("All On").clicked() {
                        ctx.push_cmd(Sc88ProCmd::SetPartRxPreset {
                            part: Some(active_part),
                            lock_mixer_and_tones: false,
                        });
                    }
                    if ui
                        .button("Lock Mixer/Tones")
                        .on_hover_text(
                            "Disable Rx Program Change, Bank MSB/LSB, Volume, and Panpot for legacy SMF re-voicing",
                        )
                        .clicked()
                    {
                        ctx.push_cmd(Sc88ProCmd::SetPartRxPreset {
                            part: Some(active_part),
                            lock_mixer_and_tones: true,
                        });
                    }
                    ui.separator();
                    ui.label(RichText::new("All 16 Parts:").strong());
                    if ui.button("All 16 On").clicked() {
                        ctx.push_cmd(Sc88ProCmd::SetPartRxPreset {
                            part: None,
                            lock_mixer_and_tones: false,
                        });
                    }
                    if ui
                        .button("Lock Mixer/Tones (All 16)")
                        .on_hover_text(
                            "Disable Rx PC, Bank MSB/LSB, Volume, and Panpot across all 16 parts",
                        )
                        .clicked()
                    {
                        ctx.push_cmd(Sc88ProCmd::SetPartRxPreset {
                            part: None,
                            lock_mixer_and_tones: true,
                        });
                    }
                });

                ui.add_space(4.0);
                let draw_table = |ui: &mut egui::Ui, ctx: &mut HostUiContext<'_, Sc88Pro>| {
                    egui::Grid::new("sc88pro_rx_filters_table")
                        .num_columns(1 + RxSwitch::ALL.len())
                        .spacing([2.0, 2.0])
                        .striped(true)
                        .show(ui, |ui| {
                            ui.label(RichText::new("Part").strong().size(9.5));
                            for &sw in &RxSwitch::ALL {
                                ui.allocate_ui_with_layout(
                                    Vec2::new(42.0, 16.0),
                                    egui::Layout::centered_and_justified(
                                        egui::Direction::LeftToRight,
                                    ),
                                    |ui| {
                                        ui.label(
                                            RichText::new(sw.short_label()).strong().size(9.5),
                                        )
                                        .on_hover_text(sw.label());
                                    },
                                );
                            }
                            ui.end_row();

                            for part_idx in 0u8..16u8 {
                                let p = &state.parts[usize::from(part_idx)];
                                let is_sel = part_idx == active_part;
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(format!("P{:02}", part_idx + 1))
                                                .monospace()
                                                .size(9.5)
                                                .color(if is_sel {
                                                    Color32::WHITE
                                                } else {
                                                    channel_color(p.midi_channel)
                                                }),
                                        )
                                        .selected(is_sel)
                                        .min_size(Vec2::new(34.0, 18.0)),
                                    )
                                    .clicked()
                                {
                                    ctx.push_cmd(Sc88ProCmd::SelectPart { part: part_idx });
                                    ctx.unlatch_context_bank();
                                }

                                for &sw in &RxSwitch::ALL {
                                    let on = p.rx_filters.get(sw);
                                    let id = Sc88ProParamId::PartRxSwitch {
                                        part: part_idx,
                                        switch: sw,
                                    };
                                    let is_dirty = device.is_param_dirty(state, &id);
                                    let label = if on { "ON" } else { "--" };
                                    let resp =
                                        ui.add(
                                            egui::Button::new(
                                                RichText::new(label).monospace().size(9.0).color(
                                                    if on {
                                                        Color32::WHITE
                                                    } else if is_dirty {
                                                        COLOR_SECONDARY_AMBER
                                                    } else {
                                                        Color32::from_gray(120)
                                                    },
                                                ),
                                            )
                                            .selected(on)
                                            .min_size(Vec2::new(40.0, 18.0)),
                                        )
                                        .on_hover_text(
                                            format!("Part {:02} {}", part_idx + 1, sw.label()),
                                        );
                                    if resp.clicked() {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id,
                                            value: u8::from(!on),
                                        });
                                    }
                                    if ctx.attach_learn_chrome(device, &resp, &id) {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw { id, value: 1 });
                                    }
                                }
                                ui.end_row();
                            }
                        });
                };

                // Keep <= 1100x720 completely flat with zero horizontal scroll, while allowing
                // horizontal scroll on sub-compact viewports (< 840px wide).
                if ui.available_width() < 840.0 {
                    egui::ScrollArea::horizontal()
                        .id_salt("rx_matrix_hscroll")
                        .auto_shrink([false, true])
                        .show(ui, |ui| draw_table(ui, ctx));
                } else {
                    draw_table(ui, ctx);
                }
            },
        );
    }
}
