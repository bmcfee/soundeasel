//! 2D Stereo Mix Stage (`Pan × Wet Send`, bubble radius = `Level`).

use egui::{Color32, Pos2, Rect, Sense, Shape, Stroke, Vec2};
use midi_host_ui::viz::{
    paint_viz_frame, COLOR_MUTED_SLATE, COLOR_PRIMARY_BLUE, COLOR_SECONDARY_AMBER,
};
use midi_host_ui::HostUiContext;

use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId};
use crate::state::Sc88ProState;
use crate::ui::{current_part_voice_label, format_pan_gs};

/// Selectable Y-axis wet send for the 2D Stereo Mix Stage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum MixStageYAxis {
    #[default]
    Reverb,
    Chorus,
    Delay,
    MaxWet,
}

impl MixStageYAxis {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Reverb => "Reverb",
            Self::Chorus => "Chorus",
            Self::Delay => "Delay",
            Self::MaxWet => "Max Wet",
        }
    }

    fn part_value(self, state: &Sc88ProState, part: u8) -> u8 {
        let p = &state.parts[usize::from(part.min(15))];
        match self {
            Self::Reverb => p.reverb_send,
            Self::Chorus => p.chorus_send,
            Self::Delay => p.delay_send,
            Self::MaxWet => p.reverb_send.max(p.chorus_send).max(p.delay_send),
        }
    }

    fn target_param(self, state: &Sc88ProState, part: u8) -> Sc88ProParamId {
        let p = &state.parts[usize::from(part.min(15))];
        match self {
            Self::Reverb => Sc88ProParamId::PartReverbSend(part),
            Self::Chorus => Sc88ProParamId::PartChorusSend(part),
            Self::Delay => Sc88ProParamId::PartDelaySend(part),
            Self::MaxWet => {
                if p.delay_send > p.reverb_send && p.delay_send >= p.chorus_send {
                    Sc88ProParamId::PartDelaySend(part)
                } else if p.chorus_send > p.reverb_send {
                    Sc88ProParamId::PartChorusSend(part)
                } else {
                    Sc88ProParamId::PartReverbSend(part)
                }
            }
        }
    }
}

/// Interactive 2D Stereo Mix Stage (`Pan × Wet Send`, radius = `Level`) in the Mixer tab.
pub(crate) fn render_mix_stage(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    y_axis: MixStageYAxis,
    max_w: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let plot_w = max_w.clamp(240.0, 920.0);
    let desired = Vec2::new(plot_w, 172.0);
    let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());
    let painter = ui.painter_at(rect);
    paint_viz_frame(&painter, rect);

    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + 28.0, rect.top() + 24.0),
        Pos2::new(rect.right() - 10.0, rect.bottom() - 18.0),
    );
    let rnd_x = inner.left() + inner.width() * 0.04;
    let pan_left = inner.left() + inner.width() * 0.09;
    let pan_right = inner.right() - 4.0;
    let pan_w = (pan_right - pan_left).max(40.0);
    let pan_center_x = pan_left + (63.0 / 126.0) * pan_w;

    for &(yn, lbl) in &[(0.0f32, "0"), (0.5, "64"), (1.0, "127")] {
        let y = inner.bottom() - yn * inner.height();
        painter.line_segment(
            [Pos2::new(inner.left(), y), Pos2::new(pan_right, y)],
            Stroke::new(
                0.8,
                midi_host_ui::viz::color_with_alpha(COLOR_MUTED_SLATE, 0.22),
            ),
        );
        painter.text(
            Pos2::new(inner.left() - 4.0, y),
            egui::Align2::RIGHT_CENTER,
            lbl,
            egui::FontId::monospace(8.5),
            Color32::from_gray(145),
        );
    }
    painter.line_segment(
        [
            Pos2::new(pan_center_x, inner.top()),
            Pos2::new(pan_center_x, inner.bottom()),
        ],
        Stroke::new(
            1.0,
            midi_host_ui::viz::color_with_alpha(COLOR_MUTED_SLATE, 0.35),
        ),
    );
    painter.line_segment(
        [
            Pos2::new(rnd_x, inner.top()),
            Pos2::new(rnd_x, inner.bottom()),
        ],
        Stroke::new(
            0.8,
            midi_host_ui::viz::color_with_alpha(COLOR_MUTED_SLATE, 0.2),
        ),
    );

    for (x, lbl) in [
        (rnd_x, "RND"),
        (pan_left, "L63"),
        (pan_center_x, "C"),
        (pan_right, "R63"),
    ] {
        painter.text(
            Pos2::new(x, rect.bottom() - 4.0),
            egui::Align2::CENTER_BOTTOM,
            lbl,
            egui::FontId::monospace(8.5),
            Color32::from_gray(160),
        );
    }
    painter.text(
        Pos2::new(rect.left() + 6.0, rect.top() + 4.0),
        egui::Align2::LEFT_TOP,
        format!(
            "2D Mix Stage: Pan × {} (Size=Level • Drag=Pan/Send • Alt+Drag/Wheel=Level)",
            y_axis.label()
        ),
        egui::FontId::monospace(9.0),
        Color32::from_gray(180),
    );

    let any_solo = state.parts.iter().any(|p| p.soloed);
    let selected_part = state.selected_part.min(15);

    let mut order: Vec<u8> = (0..16).filter(|&i| i != selected_part).collect();
    order.push(selected_part);

    for part_idx in order {
        let p = &state.parts[usize::from(part_idx)];
        let is_sel = part_idx == selected_part;
        let silenced = p.muted || (any_solo && !p.soloed) || p.midi_channel >= 16;

        let pan_clamped = p.pan.clamp(1, 127);
        let cx = if p.random_pan {
            rnd_x
        } else {
            pan_left + (f32::from(pan_clamped - 1) / 126.0) * pan_w
        };
        let send_val = y_axis.part_value(state, part_idx);
        let cy = inner.bottom() - (f32::from(send_val) / 127.0) * inner.height();
        let radius = 6.5 + (f32::from(p.level) / 127.0) * 10.5;
        let center = Pos2::new(cx, cy);

        let hit_rect = Rect::from_center_size(center, Vec2::splat((radius + 4.0) * 2.0));
        let resp = ui.interact(
            hit_rect,
            ui.make_persistent_id(("mix_stage_bubble", part_idx)),
            Sense::click_and_drag(),
        );

        if (resp.clicked() || resp.drag_started()) && state.selected_part != part_idx {
            ctx.push_cmd(Sc88ProCmd::SelectPart { part: part_idx });
            ctx.unlatch_context_bank();
        }

        let send_param_id = y_axis.target_param(state, part_idx);
        let pan_id = Sc88ProParamId::PartPan(part_idx);
        let level_id = Sc88ProParamId::PartLevel(part_idx);

        if resp.drag_started() {
            ui.ctx().data_mut(|d| {
                d.insert_temp(
                    resp.id,
                    (
                        f32::from(pan_clamped),
                        f32::from(send_val),
                        f32::from(p.level),
                    ),
                )
            });
        } else if resp.dragged() {
            let fine = ui.input(|i| i.modifiers.shift);
            let alt = ui.input(|i| i.modifiers.alt);
            let scale = if fine { 0.25 } else { 1.0 };
            let delta = resp.drag_delta();
            let (mut f_pan, mut f_send, mut f_lvl) = ui
                .ctx()
                .data(|d| d.get_temp::<(f32, f32, f32)>(resp.id))
                .unwrap_or((
                    f32::from(pan_clamped),
                    f32::from(send_val),
                    f32::from(p.level),
                ));

            if alt {
                f_lvl = (f_lvl - delta.y * 0.75 * scale).clamp(0.0, 127.0);
                ui.ctx()
                    .data_mut(|d| d.insert_temp(resp.id, (f_pan, f_send, f_lvl)));
                let new_lvl = f_lvl.round() as u8;
                if new_lvl != p.level {
                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                        id: level_id,
                        value: new_lvl,
                    });
                    ctx.unlatch_param(device, &level_id);
                }
            } else {
                let update_pan = !p.random_pan || delta.x.abs() > 0.0;
                if update_pan {
                    f_pan = (f_pan + (delta.x / pan_w) * 126.0 * scale).clamp(1.0, 127.0);
                }
                f_send = (f_send - (delta.y / inner.height()) * 127.0 * scale).clamp(0.0, 127.0);
                ui.ctx()
                    .data_mut(|d| d.insert_temp(resp.id, (f_pan, f_send, f_lvl)));
                let new_pan = f_pan.round() as u8;
                let new_send = f_send.round() as u8;
                if update_pan && (new_pan != pan_clamped || p.random_pan) {
                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                        id: pan_id,
                        value: new_pan,
                    });
                    ctx.unlatch_param(device, &pan_id);
                }
                if new_send != send_val {
                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                        id: send_param_id,
                        value: new_send,
                    });
                    ctx.unlatch_param(device, &send_param_id);
                }
            }
        } else if resp.drag_stopped() {
            ui.ctx()
                .data_mut(|d| d.remove_temp::<(f32, f32, f32)>(resp.id));
        } else if resp.hovered() {
            let wheel_y = ui.input(|i| i.smooth_scroll_delta.y);
            if wheel_y.abs() > 0.5 {
                let step = if wheel_y > 0.0 { 2i16 } else { -2i16 };
                let new_lvl = (i16::from(p.level) + step).clamp(0, 127) as u8;
                if new_lvl != p.level {
                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                        id: level_id,
                        value: new_lvl,
                    });
                    ctx.unlatch_param(device, &level_id);
                }
            }
        }

        let voice_lbl = current_part_voice_label(state, part_idx);
        let resp = resp.on_hover_text(format!(
            "Part {:02}: {voice_lbl}\nPan: {} | {}: {} | Level: {}{}{}",
            part_idx + 1,
            format_pan_gs(p.effective_pan_byte()),
            y_axis.label(),
            send_val,
            p.level,
            if p.eq_enabled { " | EQ" } else { "" },
            if p.efx_enabled { " | EFX ON" } else { "" }
        ));

        let send_def = if matches!(send_param_id, Sc88ProParamId::PartReverbSend(_)) {
            40
        } else {
            0
        };
        let mut extra_learn_param: Option<Sc88ProParamId> = None;
        let mut reset_send_clicked = false;
        let mut toggle_rnd_clicked = false;
        if ctx.attach_learn_context_menu(
            device,
            &resp,
            &pan_id,
            Some(&format!("Part {:02} Pan", part_idx + 1)),
            |ui| {
                ui.separator();
                if ui
                    .button(if p.random_pan {
                        "Disable Random Pan"
                    } else {
                        "Enable Random Pan"
                    })
                    .clicked()
                {
                    toggle_rnd_clicked = true;
                    ui.close();
                }
                if ui
                    .button(format!("Learn {} Send MIDI", y_axis.label()))
                    .clicked()
                {
                    extra_learn_param = Some(send_param_id);
                    ui.close();
                }
                if ui.button("Learn Level MIDI").clicked() {
                    extra_learn_param = Some(level_id);
                    ui.close();
                }
                if ui
                    .button(format!("Reset {} Send", y_axis.label()))
                    .clicked()
                {
                    reset_send_clicked = true;
                    ui.close();
                }
            },
        ) {
            ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                id: pan_id,
                value: 64,
            });
        }
        if toggle_rnd_clicked {
            ctx.push_cmd(Sc88ProCmd::SetPartRandomPan {
                part: part_idx,
                enabled: !p.random_pan,
            });
        }
        if let Some(p_id) = extra_learn_param {
            ctx.learn.arm_learn(p_id);
        }
        if reset_send_clicked {
            ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                id: send_param_id,
                value: send_def,
            });
        }

        let fill = if silenced {
            Color32::from_rgb(56, 63, 72)
        } else if is_sel {
            COLOR_PRIMARY_BLUE
        } else {
            Color32::from_rgb(38, 86, 138)
        };
        let border = if is_sel {
            Stroke::new(2.0, Color32::WHITE)
        } else if p.efx_enabled {
            Stroke::new(2.0, COLOR_SECONDARY_AMBER)
        } else {
            Stroke::new(1.0, Color32::from_gray(195))
        };

        if p.effective_rhythm_mode().is_drum() {
            let pts = vec![
                Pos2::new(center.x, center.y - radius),
                Pos2::new(center.x + radius, center.y),
                Pos2::new(center.x, center.y + radius),
                Pos2::new(center.x - radius, center.y),
            ];
            painter.add(Shape::convex_polygon(pts, fill, border));
            if is_sel && p.efx_enabled {
                let outer = radius + 2.5;
                let opts = vec![
                    Pos2::new(center.x, center.y - outer),
                    Pos2::new(center.x + outer, center.y),
                    Pos2::new(center.x, center.y + outer),
                    Pos2::new(center.x - outer, center.y),
                ];
                painter.add(Shape::closed_line(
                    opts,
                    Stroke::new(1.3, COLOR_SECONDARY_AMBER),
                ));
            }
        } else {
            painter.circle(center, radius, fill, border);
            if is_sel && p.efx_enabled {
                painter.circle_stroke(
                    center,
                    radius + 2.5,
                    Stroke::new(1.3, COLOR_SECONDARY_AMBER),
                );
            }
        }

        painter.text(
            center,
            egui::Align2::CENTER_CENTER,
            format!("{}", part_idx + 1),
            egui::FontId::monospace(8.5),
            Color32::WHITE,
        );
    }
}
