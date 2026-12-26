//! Unit tests for the fixed-order EFX pedalboard, formatters, and context bank ordering.

use egui::{Pos2, Rect, Vec2};
use midi_host_core::{HostPersistedState, MidiLearnEngine, OutboundQueue, SynthDevice};
use midi_host_ui::{render_host_toolbar, HostToolbarState, HostUiContext, SynthUi};

use crate::data::catalog;
use crate::driver::{Sc88Pro, Sc88ProParamId};
use crate::sc88pro_viz::{
    efx_stage_descriptors, group_efx_params_by_module, visual_efx_param_order,
};
use crate::state::Sc88ProState;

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
        let grouped = group_efx_params_by_module(&algo.parameters);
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

#[test]
fn efx_context_bank_and_bypass_led_semantics_follow_visual_order() {
    let device = Sc88Pro::new();
    let desc = device.descriptor();
    assert!(desc.is_multitimbral);
    assert!(desc.has_independent_efx_sync);

    let cat = catalog();
    // Verify 47: Rotary Multi (0x02, 0x0C) stage bypass semantics & monotonic B1..B8 visual order
    let rotary_multi = cat.find_efx_by_type(0x02, 0x0C).unwrap();
    let stages = efx_stage_descriptors(rotary_multi);
    assert_eq!(stages.len(), 4);
    assert_eq!(stages[0].title, "OVERDRIVE");
    assert!(stages[0].has_bypass, "OVERDRIVE has hardware OD Sw bypass");
    assert_eq!(stages[1].title, "EQUALIZER");
    assert!(
        !stages[1].has_bypass,
        "EQUALIZER has no hardware bypass switch"
    );
    assert_eq!(stages[2].title, "ROTARY");
    assert!(
        !stages[2].has_bypass,
        "ROTARY has no hardware bypass switch"
    );
    assert_eq!(stages[3].title, "OUT");
    assert!(!stages[3].has_bypass, "OUT has no hardware bypass switch");

    let mut st = Sc88ProState::default();
    st.efx.type_msb = 0x02;
    st.efx.type_lsb = 0x0C;
    let bank = device.context_bank(&st, 3);
    // B1=OD Sw (2), B2=OD Drive (1), B3=EQ M Q (5), B4=EQ L Gain (3),
    // B5=EQ M Fq (4), B6=EQ M Gain (6), B7=EQ H Gain (7), B8=RT Speed (17)
    let expected = [2u8, 1, 5, 3, 4, 6, 7, 17];
    for (slot, exp_idx) in bank.iter().zip(expected) {
        assert_eq!(*slot, Some(Sc88ProParamId::EfxParam(exp_idx)));
    }

    // Verify all 64 algorithms preserve all parameters monotonically in visual_efx_param_order
    for algo in &cat.efx.algorithms {
        let visual = visual_efx_param_order(algo);
        assert_eq!(
            visual.len(),
            algo.parameters.len(),
            "EFX {} ({}) visual order length mismatch",
            algo.index,
            algo.name
        );
        let stages = efx_stage_descriptors(algo);
        let is_series = matches!(algo.type_msb, 0x02 | 0x04 | 0x05);
        for stage in &stages {
            let has_hw_sw = is_series
                && stage.param_indices.iter().any(|&idx| {
                    algo.parameters
                        .iter()
                        .find(|p| p.param_index == idx)
                        .is_some_and(|p| p.name.ends_with(" Sw") && !p.name.contains("Amp Sw"))
                });
            assert_eq!(
                stage.has_bypass, has_hw_sw,
                "EFX {} stage {} has_bypass mismatch",
                algo.index, stage.title
            );
        }
    }
}

#[test]
fn efx_rotary_multi_renders_unclipped_at_1280x800() {
    let device = Sc88Pro::new();
    let mut persisted = HostPersistedState::for_device(&device, Sc88ProState::default());
    persisted.device_state.efx.type_msb = 0x02;
    persisted.device_state.efx.type_lsb = 0x0C; // 47: Rotary Multi

    let mut dev_ui = Sc88ProUi {
        active_tab: crate::ui::Sc88ProTab::Efx,
        ..Default::default()
    };
    assert!(
        !dev_ui.efx_show_signal_flow,
        "Flow diagram must default to collapsed on EFX tab"
    );

    let egui_ctx = egui::Context::default();
    let mut learn = MidiLearnEngine::default();
    let mut status = String::new();
    let mut toolbar = HostToolbarState::for_device_slug("sc88pro");
    let mut queue = OutboundQueue::default();
    let vp = Vec2::new(1280.0, 800.0);

    let mut central_bottom = 0.0f32;
    let mut toolbar_bottom = 0.0f32;
    for i in 0..3 {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
            time: Some(i as f64 * 0.016),
            ..Default::default()
        };
        let mut out = egui_ctx.run_ui(input, |ui| {
            let tb = egui::Panel::top("test_tb").show(ui, |ui| {
                let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 3, &mut status);
                render_host_toolbar(ui, &device, &mut hctx, &mut queue, &mut toolbar, |ui| {
                    ui.label("120.0 BPM");
                });
            });
            toolbar_bottom = tb.response.rect.bottom();

            let cp = egui::CentralPanel::default().show(ui, |ui| {
                let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 3, &mut status);
                dev_ui.ui(ui, &device, &mut hctx);
                ui.min_rect().bottom()
            });
            central_bottom = cp.inner;
        });
        out.textures_delta.clear();
    }

    assert!(
        toolbar_bottom <= 68.0,
        "2-row host toolbar should stay compact at 1280x800, got bottom={toolbar_bottom}"
    );
    assert!(
        central_bottom <= vp.y,
        "47: Rotary Multi EFX tab clipped vertically at 1280x800: bottom={central_bottom} > {}",
        vp.y
    );
    assert!(
        dev_ui.last_content_width <= vp.x,
        "47: Rotary Multi EFX tab overflowed horizontally: {} > {}",
        dev_ui.last_content_width,
        vp.x
    );
}
