//! Reusable collapsible Software CC Modulators (LFO / 16-Step Sequencer) drawer
//! shared across standalone and CLAP hardware MIDI synth hosts.

use egui::{Color32, CornerRadius, Frame, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use midi_host_core::{
    LfoWave, ModBackpressure, ModLaneConfig, ModMode, ModRate, NoteSubdivision, SynthDevice,
    MAX_MOD_MAX_TX_HZ, MAX_STEP_SEQ_LEN, MIN_MOD_MAX_TX_HZ, NUM_MOD_LANES,
};

use crate::viz::{color_with_alpha, segmented_toggle, COLOR_PRIMARY_BLUE, COLOR_SECONDARY_AMBER};
use crate::{HostToolbarState, HostUiContext};

/// Renders the collapsible 4-lane Software CC Modulator drawer inside the host toolbar.
pub(crate) fn render_modulator_drawer<D: SynthDevice>(
    ui: &mut egui::Ui,
    device: &D,
    ctx: &mut HostUiContext<'_, D>,
    toolbar: &mut HostToolbarState,
) {
    ui.add_space(2.0);
    let quick_binds = device.modulator_quick_binds(&ctx.persisted.device_state);
    let lane_idx = toolbar.selected_mod_lane.min(NUM_MOD_LANES - 1);
    toolbar.selected_mod_lane = lane_idx;
    let lane_snap = ctx.modulator_snapshot.lanes[lane_idx];

    Frame::new()
        .fill(Color32::from_rgb(22, 26, 33))
        .stroke(Stroke::new(1.0, Color32::from_rgb(56, 66, 86)))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            // Top bar: Lane selectors + Enable + Channel/CC + Quick-Binds + Backpressure pill
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Modulators (CC LFO / Step):")
                        .size(11.0)
                        .strong()
                        .color(COLOR_PRIMARY_BLUE),
                );
                for i in 0..NUM_MOD_LANES {
                    let lc = &ctx.persisted.modulators[i];
                    let is_sel = toolbar.selected_mod_lane == i;
                    let mode_tag = match lc.mode {
                        ModMode::Lfo(_) => "LFO",
                        ModMode::StepSeq { .. } => "SEQ",
                    };
                    let lbl = format!("L{}:{mode_tag} CC{}", i + 1, lc.cc);
                    let mut text = RichText::new(lbl).monospace().size(10.5);
                    if lc.enabled {
                        text = text.color(Color32::from_rgb(130, 235, 175)).strong();
                    } else if !is_sel {
                        text = text.color(Color32::from_gray(165));
                    }
                    if ui.selectable_label(is_sel, text).clicked() {
                        toolbar.selected_mod_lane = i;
                    }
                }

                ui.separator();

                let mut pending_status: Option<String> = None;
                let lane = &mut ctx.persisted.modulators[lane_idx];
                if ui.checkbox(&mut lane.enabled, "Enabled").changed() {
                    pending_status = Some(format!(
                        "Modulator Lane {} {}",
                        lane_idx + 1,
                        if lane.enabled { "enabled" } else { "disabled" }
                    ));
                }

                ui.label("Ch:");
                let mut ch_display = lane.channel + 1;
                if ui
                    .add(
                        egui::DragValue::new(&mut ch_display)
                            .range(1..=16)
                            .speed(0.15),
                    )
                    .changed()
                {
                    lane.channel = ch_display.saturating_sub(1) & 0x0F;
                }

                ui.label("CC:");
                let mut cc_u8 = lane.cc;
                if ui
                    .add(egui::DragValue::new(&mut cc_u8).range(0..=119).speed(0.25))
                    .changed()
                {
                    lane.cc = cc_u8.min(119);
                }

                if !quick_binds.is_empty() {
                    ui.separator();
                    ui.label(RichText::new("Bind:").size(10.5).weak());
                    for qb in &quick_binds {
                        let is_match = lane.channel == qb.channel && lane.cc == qb.cc;
                        if ui
                            .add(
                                egui::Button::new(RichText::new(&qb.label).size(10.0))
                                    .selected(is_match),
                            )
                            .clicked()
                        {
                            lane.channel = qb.channel & 0x0F;
                            lane.cc = qb.cc.min(119);
                            lane.enabled = true;
                            pending_status = Some(format!(
                                "Mod Lane {} bound to {} (Ch {} CC#{})",
                                lane_idx + 1,
                                qb.label,
                                lane.channel + 1,
                                lane.cc
                            ));
                        }
                    }
                }
                if let Some(msg) = pending_status {
                    ctx.set_status(msg);
                }

                ui.separator();
                let (bp_text, bp_color) = match lane_snap.backpressure {
                    ModBackpressure::Normal => (
                        format!("TX CC:{} Normal", lane_snap.last_cc_val),
                        Color32::from_rgb(95, 205, 145),
                    ),
                    ModBackpressure::Halved => (
                        format!("TX CC:{} Rate Halved (>70% wire)", lane_snap.last_cc_val),
                        COLOR_SECONDARY_AMBER,
                    ),
                    ModBackpressure::Paused => (
                        "Paused (>85% wire congestion)".to_string(),
                        Color32::from_rgb(235, 85, 75),
                    ),
                };
                ui.label(
                    RichText::new(bp_text)
                        .monospace()
                        .size(10.0)
                        .color(bp_color),
                );
            });

            ui.add_space(4.0);

            let lane = &mut ctx.persisted.modulators[lane_idx];

            // Row 2: Mode / Shape / StepSeq / Rate / Depth / Offset / Phase / Retrig / MaxHz
            ui.horizontal_wrapped(|ui| {
                let mut is_seq = matches!(lane.mode, ModMode::StepSeq { .. });
                if segmented_toggle(ui, &mut is_seq, &[(false, "LFO"), (true, "Step Seq")]) {
                    lane.mode = if is_seq {
                        ModLaneConfig::default_step_seq()
                    } else {
                        ModMode::Lfo(LfoWave::Sine)
                    };
                }

                match &mut lane.mode {
                    ModMode::Lfo(wave) => {
                        egui::ComboBox::from_id_salt(("mod_wave_combo", lane_idx))
                            .selected_text(wave.label())
                            .width(108.0)
                            .show_ui(ui, |ui| {
                                for w in LfoWave::ALL {
                                    ui.selectable_value(wave, w, w.label());
                                }
                            });
                    }
                    ModMode::StepSeq { length, slew, .. } => {
                        ui.label("Steps:");
                        ui.add(
                            egui::DragValue::new(length)
                                .range(1..=(MAX_STEP_SEQ_LEN as u8))
                                .speed(0.15),
                        );
                        ui.label("Slew:");
                        let mut slew_pct = (*slew * 100.0).clamp(0.0, 100.0);
                        if ui
                            .add(
                                egui::DragValue::new(&mut slew_pct)
                                    .range(0.0..=100.0)
                                    .speed(1.0)
                                    .max_decimals(0)
                                    .suffix("%"),
                            )
                            .changed()
                        {
                            *slew = (slew_pct / 100.0).clamp(0.0, 1.0);
                        }
                    }
                }

                ui.separator();

                let mut is_free = matches!(lane.sync_rate, ModRate::FreeHz(_));
                if segmented_toggle(ui, &mut is_free, &[(false, "Sync"), (true, "Free Hz")]) {
                    lane.sync_rate = if is_free {
                        ModRate::FreeHz(1.0)
                    } else {
                        ModRate::Synced(NoteSubdivision::Whole)
                    };
                }

                match &mut lane.sync_rate {
                    ModRate::Synced(sub) => {
                        egui::ComboBox::from_id_salt(("mod_sub_combo", lane_idx))
                            .selected_text(sub.short_label())
                            .width(74.0)
                            .show_ui(ui, |ui| {
                                for s in NoteSubdivision::ALL_MOD {
                                    ui.selectable_value(sub, s, s.short_label());
                                }
                            });
                    }
                    ModRate::FreeHz(hz) => {
                        ui.add(
                            egui::DragValue::new(hz)
                                .range(0.02..=20.0)
                                .speed(0.05)
                                .max_decimals(2)
                                .suffix(" Hz"),
                        );
                    }
                }

                ui.separator();

                ui.label("Depth:");
                let mut depth_pct = (lane.depth * 100.0).clamp(0.0, 100.0);
                if ui
                    .add(
                        egui::DragValue::new(&mut depth_pct)
                            .range(0.0..=100.0)
                            .speed(1.0)
                            .max_decimals(0)
                            .suffix("%"),
                    )
                    .changed()
                {
                    lane.depth = (depth_pct / 100.0).clamp(0.0, 1.0);
                }

                ui.label("Offset:");
                let mut off_pct = (lane.offset * 100.0).clamp(0.0, 100.0);
                if ui
                    .add(
                        egui::DragValue::new(&mut off_pct)
                            .range(0.0..=100.0)
                            .speed(1.0)
                            .max_decimals(0)
                            .suffix("%"),
                    )
                    .changed()
                {
                    lane.offset = (off_pct / 100.0).clamp(0.0, 1.0);
                }

                ui.label("Phase:");
                let mut ph_deg = (lane.phase_offset * 360.0).clamp(0.0, 359.0);
                if ui
                    .add(
                        egui::DragValue::new(&mut ph_deg)
                            .range(0.0..=359.0)
                            .speed(2.0)
                            .max_decimals(0)
                            .suffix("°"),
                    )
                    .changed()
                {
                    lane.phase_offset = (ph_deg / 360.0).rem_euclid(1.0);
                }

                ui.checkbox(&mut lane.retrigger_on_note, "Note Retrig");

                ui.label("Max Hz:");
                ui.add(
                    egui::DragValue::new(&mut lane.max_tx_hz)
                        .range(MIN_MOD_MAX_TX_HZ..=MAX_MOD_MAX_TX_HZ)
                        .speed(0.5)
                        .max_decimals(0)
                        .suffix(" Hz"),
                );
            });

            ui.add_space(4.0);

            // Row 3: Live Waveform Preview OR Interactive 16-Step Bar Editor + animated phase dot
            let lane = &mut ctx.persisted.modulators[lane_idx];
            let plot_w = (ui.available_width() - 4.0).clamp(220.0, 680.0);
            let plot_h = 74.0f32;
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(plot_w, plot_h), Sense::click_and_drag());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(14, 17, 22));
            painter.rect_stroke(
                rect,
                CornerRadius::same(4),
                Stroke::new(1.0, Color32::from_rgb(44, 52, 66)),
                egui::StrokeKind::Inside,
            );

            // Midline (CC 64 reference)
            painter.line_segment(
                [
                    Pos2::new(rect.left() + 2.0, rect.center().y),
                    Pos2::new(rect.right() - 2.0, rect.center().y),
                ],
                Stroke::new(0.8, color_with_alpha(Color32::from_gray(160), 0.3)),
            );

            match &mut lane.mode {
                ModMode::StepSeq {
                    steps,
                    length,
                    slew,
                } => {
                    let len = usize::from((*length).clamp(1, MAX_STEP_SEQ_LEN as u8));
                    let col_w = rect.width() / (len as f32);

                    if resp.dragged() || resp.clicked() {
                        if let Some(pos) = resp.interact_pointer_pos() {
                            let step_i = (((pos.x - rect.left()) / col_w).floor() as isize)
                                .clamp(0, (len as isize) - 1)
                                as usize;
                            let norm_y =
                                (1.0 - (pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
                            steps[step_i] = (norm_y * 127.0).round() as u8;
                        }
                    }

                    let active_step =
                        ((lane_snap.phase * len as f32).floor() as usize).min(len - 1);
                    for (s_idx, &step_val) in steps.iter().enumerate().take(len) {
                        let x0 = rect.left() + (s_idx as f32) * col_w;
                        let step_norm = f32::from(step_val & 0x7F) / 127.0;
                        let top_y = rect.bottom() - step_norm * (rect.height() - 4.0) - 2.0;
                        let bar_rect = Rect::from_min_max(
                            Pos2::new(x0 + 2.0, top_y),
                            Pos2::new(x0 + col_w - 2.0, rect.bottom() - 2.0),
                        );
                        let is_cur = lane.enabled && s_idx == active_step;
                        let bar_col = if is_cur {
                            COLOR_SECONDARY_AMBER
                        } else {
                            COLOR_PRIMARY_BLUE
                        };
                        painter.rect_filled(
                            bar_rect,
                            CornerRadius::same(2),
                            color_with_alpha(bar_col, if is_cur { 0.85 } else { 0.45 }),
                        );
                        painter.rect_stroke(
                            bar_rect,
                            CornerRadius::same(2),
                            Stroke::new(1.0, bar_col),
                            egui::StrokeKind::Inside,
                        );
                    }

                    // Overlay slewed/scaled trajectory curve when slew > 0
                    if *slew > 0.01 {
                        let mut pts = Vec::with_capacity(65);
                        let cfg_copy = *lane;
                        for k in 0..=64usize {
                            let ph = (k as f32) / 64.0;
                            let v = cfg_copy.evaluate_preview(ph);
                            let x = rect.left() + ph * rect.width();
                            let y = rect.bottom() - v * (rect.height() - 6.0) - 3.0;
                            pts.push(Pos2::new(x, y));
                        }
                        painter.add(egui::Shape::line(
                            pts,
                            Stroke::new(1.4, color_with_alpha(Color32::WHITE, 0.7)),
                        ));
                    }
                }
                ModMode::Lfo(_) => {
                    let samples = 96usize;
                    let mut pts = Vec::with_capacity(samples + 1);
                    for i in 0..=samples {
                        let ph = (i as f32) / (samples as f32);
                        let v = lane.evaluate_preview(ph);
                        let x = rect.left() + ph * rect.width();
                        let y = rect.bottom() - v * (rect.height() - 6.0) - 3.0;
                        pts.push(Pos2::new(x, y));
                    }
                    painter.add(egui::Shape::line(pts, Stroke::new(1.8, COLOR_PRIMARY_BLUE)));
                }
            }

            // Animated phase cursor & live output value dot
            let dot_x = rect.left() + lane_snap.phase.clamp(0.0, 1.0) * rect.width();
            let dot_y =
                rect.bottom() - lane_snap.value_norm.clamp(0.0, 1.0) * (rect.height() - 6.0) - 3.0;
            painter.line_segment(
                [
                    Pos2::new(dot_x, rect.top() + 2.0),
                    Pos2::new(dot_x, rect.bottom() - 2.0),
                ],
                Stroke::new(1.0, color_with_alpha(COLOR_SECONDARY_AMBER, 0.45)),
            );
            let dot_color = if lane.enabled {
                COLOR_SECONDARY_AMBER
            } else {
                Color32::from_gray(145)
            };
            painter.circle_filled(Pos2::new(dot_x, dot_y), 4.2, dot_color);
            painter.circle_stroke(
                Pos2::new(dot_x, dot_y),
                4.2,
                Stroke::new(1.0, Color32::WHITE),
            );
        });
}
