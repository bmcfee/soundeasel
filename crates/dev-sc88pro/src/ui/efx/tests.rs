//! Unit tests for the EFX pedalboard & formatters.

use egui::{CursorIcon, Pos2, Rect, Vec2};
use midi_host_core::{HostPersistedState, MidiLearnEngine};
use midi_host_ui::{HostUiContext, SynthUi};

use crate::data::catalog;
use crate::driver::{Sc88Pro, Sc88ProParamId};
use crate::state::Sc88ProState;

use super::controls::group_params_by_module_prefix;
use super::format::{format_efx_value, short_efx_group};
use super::{AlgoBoardState, EFX_FAMILIES};
use crate::ui::Sc88ProUi;

#[test]
fn efx_value_formatter_uses_tables_and_formulas() {
    let cat = catalog();
    let phaser = cat.find_efx_by_type(0x01, 0x20).unwrap();
    let manual = &phaser.parameters[0];
    assert_eq!(format_efx_value(manual, manual.default), "620 Hz");

    let eq = cat.find_efx_by_type(0x01, 0x00).unwrap();
    let low_gain = &eq.parameters[1];
    assert_eq!(format_efx_value(low_gain, low_gain.default), "+5 dB");
}

#[test]
fn every_efx_algorithm_belongs_to_ui_family_and_preserves_all_params() {
    let cat = catalog();
    for algo in &cat.efx.algorithms {
        let fam = short_efx_group(algo);
        assert!(
            EFX_FAMILIES.contains(&fam),
            "EFX {} ({}) mapped to unlisted family {fam:?}",
            algo.index,
            algo.name
        );
        let grouped = group_params_by_module_prefix(&algo.parameters);
        let grouped_count: usize = grouped.iter().map(|(_, ps)| ps.len()).sum();
        assert_eq!(
            grouped_count,
            algo.parameters.len(),
            "EFX {} ({}) lost parameters during module grouping",
            algo.index,
            algo.name
        );
    }
}

#[test]
fn algo_board_auto_layout_produces_strictly_non_overlapping_rects() {
    let sizes = vec![
        Vec2::new(134.0, 154.0),
        Vec2::new(194.0, 154.0),
        Vec2::new(194.0, 154.0),
        Vec2::new(134.0, 154.0),
        Vec2::new(108.0, 154.0),
    ];

    for max_w in [900.0, 620.0, 400.0, 220.0] {
        let mut board = AlgoBoardState::default();
        board.ensure_panels(sizes.len(), &sizes, max_w, 10.0);
        for i in 0..sizes.len() {
            let ri = Rect::from_min_size(board.positions[i], board.measured_sizes[i]);
            for j in (i + 1)..sizes.len() {
                let rj = Rect::from_min_size(board.positions[j], board.measured_sizes[j]);
                assert!(
                    !ri.intersects(rj),
                    "panels {i} ({ri:?}) and {j} ({rj:?}) overlapped at max_w={max_w}"
                );
            }
        }
    }
}

struct EfxDragHarness {
    egui_ctx: egui::Context,
    vp: Vec2,
    device: Sc88Pro,
    dev_ui: Sc88ProUi,
    persisted: HostPersistedState<Sc88Pro>,
    learn: MidiLearnEngine<Sc88ProParamId>,
    status: String,
}

impl EfxDragHarness {
    fn step(&mut self, events: Vec<egui::Event>, time: f64) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.vp)),
            events,
            time: Some(time),
            ..Default::default()
        };
        let mut out = self.egui_ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let mut hctx =
                    HostUiContext::new(&mut self.persisted, &mut self.learn, 3, &mut self.status);
                self.dev_ui.ui(ui, &self.device, &mut hctx);
            });
        });
        out.textures_delta.clear();
        out
    }
}

#[test]
fn dragging_efx_panel_header_moves_panel_and_snaps() {
    let device = Sc88Pro::new();
    let mut persisted = HostPersistedState::for_device(&device, Sc88ProState::default());
    persisted.device_state.efx.type_msb = 0x01;
    persisted.device_state.efx.type_lsb = 0x00;

    let mut h = EfxDragHarness {
        egui_ctx: egui::Context::default(),
        vp: Vec2::new(1100.0, 760.0),
        device,
        dev_ui: Sc88ProUi {
            active_tab: crate::ui::Sc88ProTab::Efx,
            ..Default::default()
        },
        persisted,
        learn: MidiLearnEngine::default(),
        status: String::new(),
    };

    for i in 0..3 {
        let _ = h.step(vec![], i as f64 * 0.016);
    }

    let key = (0x01, 0x00);
    let initial_pos = h.dev_ui.efx_board.layouts[&key].positions[0];

    let mut found_grab = None;
    for y in (150..500).step_by(6) {
        for x in (10..200).step_by(6) {
            let p = Pos2::new(x as f32, y as f32);
            let out = h.step(vec![egui::Event::PointerMoved(p)], 0.1);
            if out.platform_output.cursor_icon == CursorIcon::Grab {
                found_grab = Some(p);
                break;
            }
        }
        if found_grab.is_some() {
            break;
        }
    }
    let start = found_grab.expect("should find Grab cursor on panel 0 header");

    let _ = h.step(
        vec![
            egui::Event::PointerMoved(start),
            egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        0.20,
    );
    for step_i in 1..=4 {
        let p = start + Vec2::new(15.0 * step_i as f32, 20.0 * step_i as f32);
        let _ = h.step(
            vec![egui::Event::PointerMoved(p)],
            0.20 + step_i as f64 * 0.016,
        );
    }
    let end = start + Vec2::new(60.0, 80.0);
    let _ = h.step(
        vec![egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
        0.30,
    );

    let board = &h.dev_ui.efx_board.layouts[&key];
    let final_pos = board.positions[0];
    assert!(
        board.user_arranged,
        "dragging should mark board user_arranged"
    );
    assert_eq!(
        board.z_order.last(),
        Some(&0),
        "dragged panel should remain brought to front"
    );
    assert!(
        (final_pos.x - (initial_pos.x + 60.0)).abs() <= 8.5
            && (final_pos.y - (initial_pos.y + 80.0)).abs() <= 8.5,
        "panel 0 failed to move from {initial_pos:?} by (60,80); ended at {final_pos:?}"
    );
}
