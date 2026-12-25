//! Protocol golden-byte, SysEx round-trip, mod matrix, and multi-kit drum tests.

use midi_host_core::{drain_syx_bytes, IngestOutcome, OutboundQueue, SyncScope, SynthDevice};

use crate::data::{catalog, GsDefaultValue, ToneMap};
use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId, Sc88ProPullScope};
use crate::protocol::{
    encode_gs_dt1, encode_gs_rq1, encode_master_tune, encode_patch_name,
    master_tune_nibbles_to_tenths, master_tune_tenths_to_nibbles, part_ctrl_addr_mid,
    part_patch_addr_mid, sanitize_patch_name_bytes, SystemMode,
};
use crate::scale_tuning::{encode_part_scale_tuning, TemperamentPreset};
use crate::state::{DrumNoteField, ModDest, ModSource, PartModMatrix, RhythmMode, Sc88ProState};

use super::drain_all_packets;

#[test]
fn golden_gs_reset_bytes_and_no_coalesce_key() {
    let dev = Sc88Pro;
    let state = Sc88ProState::default();
    let mut q = OutboundQueue::default();

    dev.reset_messages(&state, &mut q);
    let pkt = q.pop_ready().unwrap();
    assert!(pkt.is_sysex);
    assert_eq!(pkt.coalesce_key, None);
    assert_eq!(
        pkt.as_slice(),
        &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x00, 0x7F, 0x00, 0x41, 0xF7]
    );
}

#[test]
fn golden_all_16_part_address_mappings() {
    let expected_mid: [u8; 16] = [
        0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x10, 0x1A, 0x1B, 0x1C, 0x1D, 0x1E,
        0x1F,
    ];
    let dev = Sc88Pro;
    let mut state = Sc88ProState::default();

    for (part_idx, &exp_mid) in expected_mid.iter().enumerate() {
        let p = part_idx as u8;
        assert_eq!(part_patch_addr_mid(p), exp_mid);

        let mut q = OutboundQueue::default();
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::PartLevel(p),
                value: 0x50,
            },
            &mut q,
        );
        let pkt = q.pop_ready().unwrap();
        let sum = (0x40u32 + u32::from(exp_mid) + 0x19 + 0x50) % 128;
        let csum = ((128 - sum) % 128) as u8;
        assert_eq!(
            pkt.as_slice(),
            &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, exp_mid, 0x19, 0x50, csum, 0xF7]
        );
        assert_eq!(pkt.coalesce_key, Some([0, 0x40, exp_mid, 0x19]));
    }
}

#[test]
fn golden_bank_and_program_across_all_three_maps() {
    let dev = Sc88Pro;
    let mut state = Sc88ProState::default();
    let mut q = OutboundQueue::default();

    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SelectTone {
            part: 0,
            map: ToneMap::Sc88Pro,
            bank_msb: 16,
            program: 0,
        },
        &mut q,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SelectTone {
            part: 0,
            map: ToneMap::Sc88,
            bank_msb: 16,
            program: 0,
        },
        &mut q,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SelectTone {
            part: 0,
            map: ToneMap::Sc55,
            bank_msb: 0,
            program: 0,
        },
        &mut q,
    );

    let pkts = drain_all_packets(&mut q);
    let slices: Vec<&[u8]> = pkts.iter().map(|p| p.as_slice()).collect();
    assert_eq!(
        slices,
        vec![
            &[0xB0, 0x00, 16][..],
            &[0xB0, 0x20, 3][..],
            &[0xC0, 0][..],
            &[0xB0, 0x00, 16][..],
            &[0xB0, 0x20, 2][..],
            &[0xC0, 0][..],
            &[0xB0, 0x00, 0][..],
            &[0xB0, 0x20, 1][..],
            &[0xC0, 0][..],
        ]
    );
}

#[test]
fn golden_efx_control_source_and_depth_40_03_1b_to_1e() {
    let dev = Sc88Pro;
    let mut state = Sc88ProState::default();
    let mut q = OutboundQueue::default();

    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::EfxControlSource1,
            value: 0x10,
        },
        &mut q,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::EfxControlDepth1,
            value: 0x7F,
        },
        &mut q,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::EfxControlSource2,
            value: 0x11,
        },
        &mut q,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::EfxControlDepth2,
            value: 0x00,
        },
        &mut q,
    );

    let pkts = drain_all_packets(&mut q);
    assert_eq!(pkts.len(), 4);
    assert_eq!(
        pkts[0].as_slice(),
        &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x03, 0x1B, 0x10, 0x12, 0xF7]
    );
    assert_eq!(
        pkts[1].as_slice(),
        &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x03, 0x1C, 0x7F, 0x22, 0xF7]
    );
    assert_eq!(
        pkts[2].as_slice(),
        &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x03, 0x1D, 0x11, 0x0F, 0xF7]
    );
    assert_eq!(
        pkts[3].as_slice(),
        &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x03, 0x1E, 0x00, 0x1F, 0xF7]
    );
}

#[test]
fn golden_sync_diff_emits_only_changes_in_hardware_safe_order() {
    let dev = Sc88Pro;
    let mut state = Sc88ProState::default();
    let mut scratch = OutboundQueue::default();

    dev.sync_diff(&state, &mut scratch);
    assert!(scratch.is_empty());

    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetEfxType {
            type_msb: 0x01,
            type_lsb: 0x11,
        },
        &mut scratch,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetEfxParam {
            param_index: 1,
            value: 0x00,
        },
        &mut scratch,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetPartEfxEnabled {
            part: 0,
            enabled: true,
        },
        &mut scratch,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::EfxControlSource1,
            value: 0x10,
        },
        &mut scratch,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::EfxControlDepth1,
            value: 0x7F,
        },
        &mut scratch,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SelectTone {
            part: 0,
            map: ToneMap::Sc88Pro,
            bank_msb: 16,
            program: 0,
        },
        &mut scratch,
    );

    let mut sync_q = OutboundQueue::default();
    dev.sync_diff(&state, &mut sync_q);
    assert_eq!(sync_q.channel_len(), 0);

    let syx_bytes = drain_syx_bytes(&mut sync_q);
    let mut expected = Vec::new();
    expected.extend_from_slice(&[
        0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x03, 0x00, 0x01, 0x11, 0x2B, 0xF7,
    ]);
    expected.extend_from_slice(&[
        0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x03, 0x03, 0x00, 0x3A, 0xF7,
    ]);
    expected.extend_from_slice(&[
        0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x03, 0x1B, 0x10, 0x12, 0xF7,
    ]);
    expected.extend_from_slice(&[
        0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x03, 0x1C, 0x7F, 0x22, 0xF7,
    ]);
    expected.extend_from_slice(&[
        0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x11, 0x00, 0x10, 0x00, 0x1F, 0xF7,
    ]);
    expected.extend_from_slice(&[
        0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x41, 0x22, 0x01, 0x5C, 0xF7,
    ]);
    assert_eq!(syx_bytes, expected);
}

#[test]
fn off_channel_select_tone_and_sparse_efx_toggles_are_safe() {
    let dev = Sc88Pro;
    let mut state = Sc88ProState::default();
    let mut q = OutboundQueue::default();

    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::PartRxChannel(1),
            value: 16,
        },
        &mut q,
    );
    q.clear();
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SelectTone {
            part: 1,
            map: ToneMap::Sc88,
            bank_msb: 8,
            program: 5,
        },
        &mut q,
    );
    assert_eq!(q.channel_len(), 0);
    assert_eq!(q.sysex_len(), 2);

    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetEfxType {
            type_msb: 0x01,
            type_lsb: 0x22,
        },
        &mut q,
    );
    q.clear();
    dev.set_param_norm(&mut state, &Sc88ProParamId::EfxParam(11), 0.6, &mut q);
    assert_eq!(state.efx.params[10], 127);
    dev.set_param_norm(&mut state, &Sc88ProParamId::EfxParam(11), 0.4, &mut q);
    assert_eq!(state.efx.params[10], 0);

    dev.set_param_norm(&mut state, &Sc88ProParamId::EfxControlSource1, 1.0, &mut q);
    assert_eq!(state.efx.control_source_1, 97);
    assert_eq!(
        Sc88Pro::param_bounds(&state, &Sc88ProParamId::EfxParam(10)),
        None
    );
}

#[test]
fn norm_roundtrip_and_context_bank() {
    let dev = Sc88Pro;
    let mut state = Sc88ProState::default();
    let mut q = OutboundQueue::default();

    assert!(
        (dev.get_param_norm(&state, &Sc88ProParamId::EqLowGain)
            .unwrap()
            - 0.5)
            .abs()
            < 1e-6
    );
    dev.set_param_norm(&mut state, &Sc88ProParamId::EqLowGain, 1.0, &mut q);
    assert_eq!(state.eq.low_gain, 0x4C);
    assert!(
        (dev.get_param_norm(&state, &Sc88ProParamId::EqLowGain)
            .unwrap()
            - 1.0)
            .abs()
            < 1e-6
    );

    let synth_bank = dev.context_bank(&state, 2);
    assert_eq!(
        synth_bank,
        [
            Some(Sc88ProParamId::PartCutoff(0)),
            Some(Sc88ProParamId::PartResonance(0)),
            Some(Sc88ProParamId::PartAttack(0)),
            Some(Sc88ProParamId::PartDecay(0)),
            Some(Sc88ProParamId::PartRelease(0)),
            Some(Sc88ProParamId::PartReverbSend(0)),
            Some(Sc88ProParamId::PartChorusSend(0)),
            Some(Sc88ProParamId::PartDelaySend(0)),
        ]
    );

    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetEfxType {
            type_msb: 0x01,
            type_lsb: 0x20,
        },
        &mut q,
    );
    let bank = dev.context_bank(&state, 3);
    assert_eq!(bank[0], Some(Sc88ProParamId::EfxParam(1)));
    assert_eq!(bank[7], Some(Sc88ProParamId::EfxParam(20)));
}

#[test]
fn mute_solo_and_part_synth_params_emit_expected_messages() {
    let dev = Sc88Pro::new();
    let mut state = Sc88ProState::default();
    let mut q = OutboundQueue::default();

    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetPartMute {
            part: 0,
            muted: true,
        },
        &mut q,
    );
    assert_eq!(state.parts[0].level, 100);
    let pkt = q.pop_ready().unwrap();
    assert_eq!(pkt.as_slice()[5..9], [0x40, 0x11, 0x19, 0x00]);

    q.advance_ms(30);
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetPartMute {
            part: 0,
            muted: false,
        },
        &mut q,
    );
    let pkt = q.pop_ready().unwrap();
    assert_eq!(pkt.as_slice()[5..9], [0x40, 0x11, 0x19, 0x64]);

    q.advance_ms(30);
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::PartPitchBendRange(0),
            value: 0x4C,
        },
        &mut q,
    );
    let pkt = q.pop_ready().unwrap();
    assert_eq!(pkt.as_slice()[5..9], [0x40, 0x21, 0x10, 0x4C]);

    q.advance_ms(30);
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::PartFineTune(0),
            value: 0x48,
        },
        &mut q,
    );
    let pkt = q.pop_ready().unwrap();
    assert_eq!(pkt.as_slice()[5..10], [0x40, 0x11, 0x2A, 0x48, 0x00]);

    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::PartPortamentoOn(0),
            value: 1,
        },
        &mut q,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::PartPortamentoTime(0),
            value: 42,
        },
        &mut q,
    );
    let p_on = q.pop_ready().unwrap();
    let p_tm = q.pop_ready().unwrap();
    assert_eq!(p_on.as_slice(), &[0xB0, 65, 127]);
    assert_eq!(p_tm.as_slice(), &[0xB0, 5, 42]);
}

#[test]
fn diff_states_emits_only_changed_global_efx_and_part_messages() {
    let dev = Sc88Pro::new();
    let mut from = Sc88ProState::default();
    let mut discard = OutboundQueue::default();

    dev.apply_edit(
        &mut from,
        Sc88ProCmd::SetEfxType {
            type_msb: 0x01,
            type_lsb: 0x11,
        },
        &mut discard,
    );
    dev.apply_edit(
        &mut from,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::PartCutoff(0),
            value: 80,
        },
        &mut discard,
    );
    dev.apply_edit(
        &mut from,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::ReverbLevel,
            value: 90,
        },
        &mut discard,
    );

    let mut q = OutboundQueue::default();
    dev.diff_states(&from, &from, &mut q);
    assert!(q.is_empty());

    let mut to = from.clone();
    to.reverb.time = 100;
    to.efx.params[0] = to.efx.params[0].wrapping_add(5) & 0x7F;
    to.parts[1].pan = 0x20;

    dev.diff_states(&from, &to, &mut q);
    let pkts = drain_all_packets(&mut q);
    let addrs: Vec<[u8; 3]> = pkts
        .iter()
        .filter(|p| p.is_sysex)
        .map(|p| [p.as_slice()[5], p.as_slice()[6], p.as_slice()[7]])
        .collect();
    assert_eq!(
        addrs,
        vec![[0x40, 0x01, 0x34], [0x40, 0x03, 0x03], [0x40, 0x12, 0x1C],]
    );
}

#[test]
fn sync_scope_active_part_and_efx_only_are_strictly_scoped() {
    let dev = Sc88Pro::new();
    let mut state = Sc88ProState::default();
    let mut discard = OutboundQueue::default();

    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::ReverbLevel,
            value: 110,
        },
        &mut discard,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetEfxType {
            type_msb: 0x01,
            type_lsb: 0x11,
        },
        &mut discard,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::EfxControlSource1,
            value: 1,
        },
        &mut discard,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::EfxControlDepth1,
            value: 100,
        },
        &mut discard,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::PartCutoff(0),
            value: 95,
        },
        &mut discard,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::PartCutoff(2),
            value: 40,
        },
        &mut discard,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetPartEfxEnabled {
            part: 2,
            enabled: true,
        },
        &mut discard,
    );
    state.selected_part = 2;

    let mut q_part = OutboundQueue::default();
    dev.sync_scope(&state, SyncScope::ActivePart, &mut q_part);
    let part_pkts = drain_all_packets(&mut q_part);
    let part_addrs: Vec<[u8; 3]> = part_pkts
        .iter()
        .map(|p| [p.as_slice()[5], p.as_slice()[6], p.as_slice()[7]])
        .collect();
    assert!(part_addrs.contains(&[0x40, 0x43, 0x00]));
    assert!(part_addrs.contains(&[0x40, 0x13, 0x00]));
    assert!(part_addrs.contains(&[0x40, 0x13, 0x32]));
    assert!(part_addrs.contains(&[0x40, 0x43, 0x22]));
    assert!(part_addrs
        .iter()
        .all(|a| a[1] == 0x13 || a[1] == 0x23 || a[1] == 0x43));

    let mut q_efx = OutboundQueue::default();
    dev.sync_scope(&state, SyncScope::EfxOnly, &mut q_efx);
    let efx_pkts = drain_all_packets(&mut q_efx);
    let efx_addrs: Vec<[u8; 3]> = efx_pkts
        .iter()
        .map(|p| [p.as_slice()[5], p.as_slice()[6], p.as_slice()[7]])
        .collect();
    assert_eq!(efx_addrs[0], [0x40, 0x03, 0x00]);
    assert!(efx_addrs.contains(&[0x40, 0x03, 0x1B]));
    assert!(efx_addrs.contains(&[0x40, 0x03, 0x1C]));
    assert!(efx_addrs.contains(&[0x40, 0x03, 0x1D]));
    assert!(efx_addrs.contains(&[0x40, 0x03, 0x1E]));
    assert!(efx_addrs.contains(&[0x40, 0x43, 0x22]));
    assert!(efx_addrs
        .iter()
        .all(|a| a[1] == 0x03 || ((0x40..=0x4F).contains(&a[1]) && a[2] == 0x22)));
}

#[test]
fn golden_rq1_all_and_bulk_scopes() {
    let all_pkt = encode_gs_rq1(0x10, [0x0C, 0x00, 0x00], [0x00, 0x00, 0x00]);
    assert_eq!(all_pkt.coalesce_key, None);
    assert_eq!(
        all_pkt.as_slice(),
        &[0xF0, 0x41, 0x10, 0x42, 0x11, 0x0C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x74, 0xF7]
    );

    let expected_scopes: &[(Sc88ProPullScope, [u8; 3], u8)] = &[
        (Sc88ProPullScope::All, [0x00, 0x00, 0x00], 0x74),
        (Sc88ProPullScope::All1, [0x00, 0x00, 0x01], 0x73),
        (Sc88ProPullScope::All2, [0x00, 0x00, 0x02], 0x72),
        (Sc88ProPullScope::PartGroupA, [0x00, 0x00, 0x10], 0x64),
        (Sc88ProPullScope::ActiveSession, [0x00, 0x00, 0x11], 0x63),
        (Sc88ProPullScope::UserInstruments, [0x00, 0x01, 0x00], 0x73),
        (
            Sc88ProPullScope::UserInstruments64,
            [0x00, 0x01, 0x40],
            0x33,
        ),
        (
            Sc88ProPullScope::UserInstruments65,
            [0x00, 0x01, 0x41],
            0x32,
        ),
        (Sc88ProPullScope::UserDrumSets, [0x00, 0x02, 0x00], 0x72),
        (Sc88ProPullScope::UserDrumSet65, [0x00, 0x02, 0x40], 0x32),
        (Sc88ProPullScope::UserDrumSet66, [0x00, 0x02, 0x41], 0x31),
        (Sc88ProPullScope::UserEffects, [0x00, 0x03, 0x00], 0x71),
        (Sc88ProPullScope::UserPatches, [0x00, 0x04, 0x00], 0x70),
    ];

    for &(scope, size, csum) in expected_scopes {
        assert_eq!(scope.bulk_size_bytes(), Some(size));
        let pkt = encode_gs_rq1(0x10, [0x0C, 0x00, 0x00], size);
        assert_eq!(
            pkt.as_slice(),
            &[
                0xF0, 0x41, 0x10, 0x42, 0x11, 0x0C, 0x00, 0x00, size[0], size[1], size[2], csum,
                0xF7
            ]
        );
    }

    let dev = Sc88Pro::new();
    let state = Sc88ProState::default();
    let mut q = OutboundQueue::default();
    dev.request_hardware_state(&state, &mut q);
    let pkts = drain_all_packets(&mut q);
    assert!(!pkts.is_empty());
    assert!(!pkts.iter().any(|p| p.as_slice() == all_pkt.as_slice()));
}

#[test]
fn multibyte_dt1_ingestion_part_remapping_and_checksum_validation() {
    let dev = Sc88Pro::new();
    let mut state = Sc88ProState::default();

    for rt in 0xF8u8..=0xFFu8 {
        assert_eq!(
            dev.ingest_hardware_midi(&mut state, 0, &[rt]),
            IngestOutcome::Ignored
        );
    }

    let mut bad_eq = encode_gs_dt1(0, 0x10, [0x40, 0x02, 0x00], &[1, 0x4A, 1, 0x3A], false);
    let len = bad_eq.as_slice().len();
    bad_eq.bytes[len - 2] ^= 0x01;
    let before = state.clone();
    assert_eq!(
        dev.ingest_hardware_midi(&mut state, 0, bad_eq.as_slice()),
        IngestOutcome::Ignored
    );
    assert_eq!(state, before);

    let eq_pkt = encode_gs_dt1(0, 0x10, [0x40, 0x02, 0x00], &[1, 0x4A, 1, 0x3A], false);
    let out = dev.ingest_hardware_midi(&mut state, 0, eq_pkt.as_slice());
    assert!(out.is_state_changed());
    assert_eq!(state.eq.low_freq, 1);
    assert_eq!(state.eq.low_gain, 0x4A);
    assert_eq!(state.eq.high_freq, 1);
    assert_eq!(state.eq.high_gain, 0x3A);

    for (mid, expected_idx, level_val) in [(0x10u8, 9usize, 77u8), (0x11, 0, 88), (0x1F, 15, 99)] {
        let pkt = encode_gs_dt1(0, 0x10, [0x40, mid, 0x19], &[level_val], false);
        let res = dev.ingest_hardware_midi(&mut state, 0, pkt.as_slice());
        assert_eq!(
            res,
            IngestOutcome::StateChanged {
                touched_param: Some(Sc88ProParamId::PartLevel(expected_idx as u8)),
                request_pull: false,
            }
        );
        assert_eq!(state.parts[expected_idx].level, level_val);
    }
}

#[test]
fn full_syx_export_and_ingest_roundtrip_and_raw_archive_capture() {
    use midi_host_core::split_syx_frames;

    let dev = Sc88Pro::new();
    let mut src = Sc88ProState::default();
    let mut discard = OutboundQueue::default();

    src.reverb.r#macro = 5;
    src.reverb.level = 82;
    src.reverb.predelay_time = 24;
    src.chorus.r#macro = 4;
    src.chorus.send_to_reverb = 35;
    src.chorus.send_to_delay = 18;
    src.delay.r#macro = 6;
    src.delay.time_center = 0x5A;
    src.delay.time_ratio_left = 18;
    src.delay.time_ratio_right = 30;
    src.delay.level_left = 90;
    src.delay.level_right = 75;
    src.delay.feedback = 44;
    src.delay.send_to_reverb = 22;
    src.eq.low_freq = 1;
    src.eq.low_gain = 0x48;
    src.eq.high_freq = 1;
    src.eq.high_gain = 0x3A;

    dev.apply_edit(
        &mut src,
        Sc88ProCmd::SetEfxType {
            type_msb: 0x01,
            type_lsb: 0x00,
        },
        &mut discard,
    );
    dev.apply_edit(
        &mut src,
        Sc88ProCmd::SetEfxParam {
            param_index: 5,
            value: 84,
        },
        &mut discard,
    );
    src.efx.send_to_reverb = 55;
    src.efx.send_to_chorus = 25;
    src.efx.send_to_delay = 15;
    src.efx.control_source_1 = 16;
    src.efx.control_depth_1 = 110;
    src.efx.send_eq_switch = false;

    src.parts[0].map = ToneMap::Sc88;
    src.parts[0].bank_msb = 8;
    src.parts[0].program = 24;
    src.parts[0].level = 112;
    src.parts[0].pan = 32;
    src.parts[0].cutoff = 82;
    src.parts[0].resonance = 76;
    src.parts[0].attack = 54;
    src.parts[0].decay = 70;
    src.parts[0].release = 78;
    src.parts[0].fine_tune = 72;
    src.parts[0].pitch_bend_range = 0x4C;
    src.parts[0].efx_enabled = true;
    src.parts[0].eq_enabled = false;
    src.parts[0].output_assign = 2;

    src.parts[9].map = ToneMap::Sc55;
    src.parts[9].program = 16;
    src.parts[9].delay_send = 45;

    src.parts[15].midi_channel = 12;
    src.parts[15].set_rhythm_mode(RhythmMode::DrumMap2);
    src.parts[15].reverb_send = 95;
    src.parts[15].chorus_send = 50;

    let syx = Sc88Pro::export_syx(&src, false);
    assert!(!syx.is_empty());

    let mut dst = Sc88ProState::default();
    for frame in split_syx_frames(&syx) {
        let outcome = dev.ingest_hardware_midi(&mut dst, 0, frame);
        assert!(outcome.is_state_changed());
    }

    assert_eq!(dst.double_module_mode, src.double_module_mode);
    assert_eq!(dst.reverb, src.reverb);
    assert_eq!(dst.chorus, src.chorus);
    assert_eq!(dst.delay, src.delay);
    assert_eq!(dst.eq, src.eq);
    assert_eq!(dst.efx, src.efx);
    assert_eq!(dst.parts[0].map, src.parts[0].map);
    assert_eq!(dst.parts[0].bank_msb, src.parts[0].bank_msb);
    assert_eq!(dst.parts[0].program, src.parts[0].program);
    assert_eq!(dst.parts[0].level, src.parts[0].level);
    assert_eq!(dst.parts[0].pan, src.parts[0].pan);
    assert_eq!(dst.parts[0].cutoff, src.parts[0].cutoff);
    assert_eq!(dst.parts[0].resonance, src.parts[0].resonance);
    assert_eq!(dst.parts[0].attack, src.parts[0].attack);
    assert_eq!(dst.parts[0].decay, src.parts[0].decay);
    assert_eq!(dst.parts[0].release, src.parts[0].release);
    assert_eq!(dst.parts[0].fine_tune, src.parts[0].fine_tune);
    assert_eq!(dst.parts[0].pitch_bend_range, src.parts[0].pitch_bend_range);
    assert_eq!(dst.parts[0].efx_enabled, src.parts[0].efx_enabled);
    assert_eq!(dst.parts[0].eq_enabled, src.parts[0].eq_enabled);
    assert_eq!(dst.parts[0].output_assign, src.parts[0].output_assign);
    assert_eq!(dst.parts[9], src.parts[9]);
    assert_eq!(dst.parts[15], src.parts[15]);

    let mut archive_state = Sc88ProState::default();
    let mut req_q = OutboundQueue::default();
    dev.apply_edit(
        &mut archive_state,
        Sc88ProCmd::StartRawSyxArchive(Sc88ProPullScope::All),
        &mut req_q,
    );
    let bulk1 = encode_gs_dt1(0, 0x10, [0x08, 0x00, 0x00], &[1, 2, 3, 4], false);
    let bulk2 = encode_gs_dt1(0, 0x10, [0x2A, 0x00, 0x00], &[5, 6, 7, 8], false);
    assert_eq!(
        dev.ingest_hardware_midi(&mut archive_state, 0, bulk1.as_slice()),
        IngestOutcome::Partial
    );
    assert_eq!(
        dev.ingest_hardware_midi(&mut archive_state, 0, bulk2.as_slice()),
        IngestOutcome::Partial
    );
    let snap = archive_state.syx_capture.snapshot();
    assert_eq!(snap.packet_count, 2);
    let mut expected_archive = Vec::new();
    expected_archive.extend_from_slice(bulk1.as_slice());
    expected_archive.extend_from_slice(bulk2.as_slice());
    assert_eq!(archive_state.syx_capture.bytes(), expected_archive);
}

#[test]
fn golden_mod_matrix_cc1_cc2_eq_and_random_pan_across_parts_1_10_16() {
    let dev = Sc88Pro::new();
    let mut state = Sc88ProState::default();
    let mut q = OutboundQueue::default();

    for (part, exp_mid, src, dst, val) in [
        (0u8, 0x21u8, ModSource::Mod, ModDest::TvfCutoff, 0x60u8),
        (9u8, 0x20u8, ModSource::Cc1, ModDest::Lfo1TvaDepth, 0x55u8),
        (15u8, 0x2Fu8, ModSource::Cc2, ModDest::Pitch, 0x4Cu8),
    ] {
        q.clear();
        let lsb = PartModMatrix::addr_lsb(src, dst);
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::PartModDepth {
                    part,
                    source: src,
                    dest: dst,
                },
                value: val,
            },
            &mut q,
        );
        let pkt = q.pop_ready().unwrap();
        let sum = (0x40u32 + u32::from(exp_mid) + u32::from(lsb) + u32::from(val)) % 128;
        let csum = ((128 - sum) % 128) as u8;
        assert_eq!(
            pkt.as_slice(),
            &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, exp_mid, lsb, val, csum, 0xF7]
        );
    }

    for (part, exp_mid) in [(0u8, 0x11u8), (9u8, 0x10u8), (15u8, 0x1Fu8)] {
        q.clear();
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::PartCc1Controller(part),
                value: 74,
            },
            &mut q,
        );
        let p1 = q.pop_ready().unwrap();
        let sum1 = (0x40u32 + u32::from(exp_mid) + 0x1F + 74) % 128;
        let cs1 = ((128 - sum1) % 128) as u8;
        assert_eq!(
            p1.as_slice(),
            &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, exp_mid, 0x1F, 74, cs1, 0xF7]
        );

        q.advance_ms(30);
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::PartCc2Controller(part),
                value: 71,
            },
            &mut q,
        );
        let p2 = q.pop_ready().unwrap();
        let sum2 = (0x40u32 + u32::from(exp_mid) + 0x20 + 71) % 128;
        let cs2 = ((128 - sum2) % 128) as u8;
        assert_eq!(
            p2.as_slice(),
            &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, exp_mid, 0x20, 71, cs2, 0xF7]
        );
    }

    for (part, exp_mid) in [(0u8, 0x41u8), (9u8, 0x40u8), (15u8, 0x4Fu8)] {
        q.clear();
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetPartEqEnabled {
                part,
                enabled: false,
            },
            &mut q,
        );
        let pkt = q.pop_ready().unwrap();
        let sum = (0x40u32 + u32::from(exp_mid) + 0x20) % 128;
        let cs = ((128 - sum) % 128) as u8;
        assert_eq!(
            pkt.as_slice(),
            &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, exp_mid, 0x20, 0x00, cs, 0xF7]
        );
    }

    q.clear();
    dev.set_param_norm(&mut state, &Sc88ProParamId::PartPan(0), 0.0, &mut q);
    assert_eq!(state.parts[0].pan, 1);
    assert!(!state.parts[0].random_pan);
    let p_left = q.pop_ready().unwrap();
    assert_eq!(
        p_left.as_slice(),
        &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x11, 0x1C, 0x01, 0x12, 0xF7]
    );

    q.advance_ms(30);
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetPartRandomPan {
            part: 0,
            enabled: true,
        },
        &mut q,
    );
    assert!(state.parts[0].random_pan);
    assert_eq!(state.parts[0].pan, 1);
    let p_rnd = q.pop_ready().unwrap();
    assert_eq!(
        p_rnd.as_slice(),
        &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x11, 0x1C, 0x00, 0x13, 0xF7]
    );

    q.advance_ms(30);
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetPartRandomPan {
            part: 0,
            enabled: false,
        },
        &mut q,
    );
    assert!(!state.parts[0].random_pan);
    let p_restored = q.pop_ready().unwrap();
    assert_eq!(
        p_restored.as_slice(),
        &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x11, 0x1C, 0x01, 0x12, 0xF7]
    );
}

#[test]
fn multibyte_dt1_roundtrip_all_mod_matrix_slots_cc1_cc2_eq_and_random_pan() {
    let dev = Sc88Pro::new();

    for part_idx in [0u8, 9u8, 15u8] {
        let mut src = Sc88ProState::default();
        let p = &mut src.parts[usize::from(part_idx)];
        p.mod_matrix.cc1_num = 74;
        p.mod_matrix.cc2_num = 71;
        p.eq_enabled = false;
        p.pan = 1;
        p.random_pan = true;

        for (r, &src_kind) in ModSource::ALL.iter().enumerate() {
            for (c, &dst_kind) in ModDest::ALL.iter().enumerate() {
                let (min_v, max_v) = PartModMatrix::bounds(src_kind, dst_kind);
                let mut val = min_v + (((r * 13 + c * 7 + 5) as u8) % (max_v - min_v + 1));
                if val == PartModMatrix::default_raw(src_kind, dst_kind) {
                    val = if val < max_v { val + 1 } else { val - 1 };
                }
                p.mod_matrix.set(src_kind, dst_kind, val);
                if src_kind == ModSource::Bend && dst_kind == ModDest::Pitch {
                    p.pitch_bend_range = val;
                }
            }
        }

        let mut q = OutboundQueue::default();
        dev.sync_hardware(&src, &mut q);
        let syx = midi_host_core::drain_syx_bytes(&mut q);
        let mut dst = Sc88ProState::default();
        for frame in midi_host_core::split_syx_frames(&syx) {
            let out = dev.ingest_hardware_midi(&mut dst, 0, frame);
            assert!(out.is_state_changed());
        }

        let dp = &dst.parts[usize::from(part_idx)];
        assert_eq!(dp.mod_matrix, src.parts[usize::from(part_idx)].mod_matrix);
        assert_eq!(
            dp.pitch_bend_range,
            src.parts[usize::from(part_idx)].pitch_bend_range
        );
        assert_eq!(dp.mod_matrix.cc1_num, 74);
        assert_eq!(dp.mod_matrix.cc2_num, 71);
        assert!(!dp.eq_enabled);
        assert!(dp.random_pan);

        let mut block_bytes = [0u8; 0x5B];
        for src_kind in ModSource::ALL {
            for dst_kind in ModDest::ALL {
                let lsb = PartModMatrix::addr_lsb(src_kind, dst_kind);
                block_bytes[usize::from(lsb)] = src.parts[usize::from(part_idx)]
                    .mod_matrix
                    .get(src_kind, dst_kind);
            }
        }
        let bulk_mod = encode_gs_dt1(
            0,
            0x10,
            [0x40, part_ctrl_addr_mid(part_idx), 0x00],
            &block_bytes,
            false,
        );
        let mut dst_bulk = Sc88ProState::default();
        let out_bulk = dev.ingest_hardware_midi(&mut dst_bulk, 0, bulk_mod.as_slice());
        assert!(out_bulk.is_state_changed());
        assert_eq!(
            dst_bulk.parts[usize::from(part_idx)].mod_matrix.cells,
            src.parts[usize::from(part_idx)].mod_matrix.cells
        );
        assert_eq!(
            dst_bulk.parts[usize::from(part_idx)].pitch_bend_range,
            src.parts[usize::from(part_idx)].pitch_bend_range
        );
    }

    let mut s = Sc88ProState::default();
    let cc_pkt = encode_gs_dt1(0, 0x10, [0x40, 0x11, 0x1F], &[80, 81], false);
    assert!(dev
        .ingest_hardware_midi(&mut s, 0, cc_pkt.as_slice())
        .is_state_changed());
    assert_eq!(s.parts[0].mod_matrix.cc1_num, 80);
    assert_eq!(s.parts[0].mod_matrix.cc2_num, 81);

    let ext_pkt = encode_gs_dt1(0, 0x10, [0x40, 0x41, 0x20], &[0x00, 0x02, 0x01], false);
    assert!(dev
        .ingest_hardware_midi(&mut s, 0, ext_pkt.as_slice())
        .is_state_changed());
    assert!(!s.parts[0].eq_enabled);
    assert_eq!(s.parts[0].output_assign, 2);
    assert!(s.parts[0].efx_enabled);

    let rnd_pkt = encode_gs_dt1(0, 0x10, [0x40, 0x11, 0x1C], &[0x00], false);
    assert_eq!(
        dev.ingest_hardware_midi(&mut s, 0, rnd_pkt.as_slice()),
        IngestOutcome::StateChanged {
            touched_param: Some(Sc88ProParamId::PartRandomPan(0)),
            request_pull: false,
        }
    );
    assert!(s.parts[0].random_pan);
    assert_eq!(s.parts[0].pan, 64);

    assert!(dev
        .ingest_hardware_midi(&mut s, 0, &[0xB0, 10, 0])
        .is_state_changed());
    assert!(!s.parts[0].random_pan);
    assert_eq!(s.parts[0].pan, 1);
}

#[test]
fn gs_params_schema_parity_and_param_formatters() {
    let cat = catalog();
    let dev = Sc88Pro::new();
    let state = Sc88ProState::default();

    assert_eq!(cat.gs_params.sections.patch_part_controllers.len(), 66);
    for entry in &cat.gs_params.sections.patch_part_controllers {
        let lsb = entry.address_bytes[2];
        let (src, dst) = PartModMatrix::decode_addr_lsb(lsb)
            .expect("every gs_params controller entry must map to (ModSource, ModDest)");
        assert_eq!(
            PartModMatrix::bounds(src, dst),
            (entry.min, entry.max),
            "bounds mismatch for {}",
            entry.address_hex
        );
        let Some(GsDefaultValue::Single(exp_def)) = entry.default else {
            panic!("expected single default for {}", entry.address_hex);
        };
        assert_eq!(
            PartModMatrix::default_raw(src, dst),
            exp_def,
            "default mismatch for {}",
            entry.address_hex
        );
        assert_eq!(
            PartModMatrix::bipolar_center(src, dst),
            entry.bipolar_center,
            "bipolar_center mismatch for {}",
            entry.address_hex
        );
    }

    assert_eq!(
        dev.default_param_norm(&Sc88ProParamId::PartModDepth {
            part: 0,
            source: ModSource::Mod,
            dest: ModDest::Lfo1PitchDepth,
        })
        .map(|n| (n * 127.0).round() as u8),
        Some(10)
    );
    assert_eq!(
        dev.format_param_value(
            &state,
            &Sc88ProParamId::PartModDepth {
                part: 0,
                source: ModSource::Bend,
                dest: ModDest::Pitch,
            }
        ),
        Some("2 st".to_string())
    );
    assert_eq!(
        dev.format_param_value(&state, &Sc88ProParamId::PartCc1Controller(0)),
        Some("CC#16".to_string())
    );
    assert_eq!(
        dev.format_param_value(&state, &Sc88ProParamId::PartCc2Controller(0)),
        Some("CC#17".to_string())
    );
    assert_eq!(
        dev.format_param_value(&state, &Sc88ProParamId::PartEqEnabled(0)),
        Some("ON".to_string())
    );
    assert_eq!(
        dev.format_param_value(&state, &Sc88ProParamId::PartPan(0)),
        Some("C".to_string())
    );
    assert_eq!(
        dev.format_param_value(&state, &Sc88ProParamId::PartRandomPan(0)),
        Some("Normal".to_string())
    );
}

#[test]
fn golden_rhythm_mode_and_all_drum_setup_41_m1_to_m9_bytes() {
    let dev = Sc88Pro::new();
    let mut state = Sc88ProState::default();
    let mut q = OutboundQueue::default();

    for (part, exp_mid, mode) in [
        (0u8, 0x11u8, RhythmMode::DrumMap2),
        (9u8, 0x10u8, RhythmMode::Normal),
        (15u8, 0x1Fu8, RhythmMode::DrumMap1),
    ] {
        q.clear();
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetPartRhythmMode { part, mode },
            &mut q,
        );
        let pkt = q.pop_ready().unwrap();
        let val = mode.as_u8();
        let sum = (0x40u32 + u32::from(exp_mid) + 0x15 + u32::from(val)) % 128;
        let csum = ((128 - sum) % 128) as u8;
        assert_eq!(
            pkt.as_slice(),
            &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, exp_mid, 0x15, val, csum, 0xF7]
        );
        assert_eq!(pkt.coalesce_key, None);
    }

    let test_vals: [(DrumNoteField, u8, u8); 9] = [
        (DrumNoteField::PitchCoarse, 1, 48),
        (DrumNoteField::Level, 2, 110),
        (DrumNoteField::AssignGroup, 3, 7),
        (DrumNoteField::Pan, 4, 0x00),
        (DrumNoteField::ReverbSend, 5, 80),
        (DrumNoteField::ChorusSend, 6, 32),
        (DrumNoteField::RxNoteOff, 7, 1),
        (DrumNoteField::RxNoteOn, 8, 0),
        (DrumNoteField::DelaySend, 9, 45),
    ];
    let note = 36u8;
    for map in [0u8, 1u8] {
        for (field, nibble, val) in test_vals {
            q.clear();
            dev.apply_edit(
                &mut state,
                Sc88ProCmd::SetParamRaw {
                    id: Sc88ProParamId::DrumNote { map, note, field },
                    value: val,
                },
                &mut q,
            );
            let pkt = q.pop_ready().unwrap();
            let mid = (map << 4) | nibble;
            let sum = (0x41u32 + u32::from(mid) + u32::from(note) + u32::from(val)) % 128;
            let csum = ((128 - sum) % 128) as u8;
            assert_eq!(
                pkt.as_slice(),
                &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x41, mid, note, val, csum, 0xF7]
            );
        }
    }
}

#[test]
fn sparse_drum_diff_reset_sync_scope_and_context_bank() {
    let dev = Sc88Pro::new();
    let mut state = Sc88ProState::default();
    let mut q = OutboundQueue::default();

    dev.sync_hardware(&state, &mut q);
    let pkts = drain_all_packets(&mut q);
    assert!(!pkts.iter().any(|p| p.is_sysex && p.as_slice()[5] == 0x41));

    let mut discard = OutboundQueue::default();
    let id_pitch = Sc88ProParamId::DrumNote {
        map: 0,
        note: 36,
        field: DrumNoteField::PitchCoarse,
    };
    let id_level = Sc88ProParamId::DrumNote {
        map: 0,
        note: 36,
        field: DrumNoteField::Level,
    };
    let id_rev = Sc88ProParamId::DrumNote {
        map: 0,
        note: 36,
        field: DrumNoteField::ReverbSend,
    };
    assert!(!dev.is_param_dirty(&state, &id_pitch));

    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: id_pitch,
            value: 40,
        },
        &mut discard,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: id_level,
            value: 105,
        },
        &mut discard,
    );
    assert!(dev.is_param_dirty(&state, &id_pitch));
    assert!(dev.is_param_dirty(&state, &id_level));
    assert!(!dev.is_param_dirty(&state, &id_rev));

    q.clear();
    dev.sync_hardware(&state, &mut q);
    let drum_addrs: Vec<[u8; 3]> = drain_all_packets(&mut q)
        .into_iter()
        .filter(|p| p.is_sysex && p.as_slice()[5] == 0x41)
        .map(|p| [p.as_slice()[5], p.as_slice()[6], p.as_slice()[7]])
        .collect();
    assert_eq!(drum_addrs, vec![[0x41, 0x01, 36], [0x41, 0x02, 36]]);

    state.selected_part = 9;
    q.clear();
    dev.sync_scope(&state, SyncScope::ActivePart, &mut q);
    let scope_addrs: Vec<[u8; 3]> = drain_all_packets(&mut q)
        .into_iter()
        .filter(|p| p.is_sysex)
        .map(|p| [p.as_slice()[5], p.as_slice()[6], p.as_slice()[7]])
        .collect();
    assert!(scope_addrs.contains(&[0x41, 0x01, 36]));
    assert!(scope_addrs.contains(&[0x41, 0x02, 36]));

    q.clear();
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::ResetDrumNote { map: 0, note: 36 },
        &mut q,
    );
    assert!(!state.drum_maps[0].contains_key(&36));
    assert!(!dev.is_param_dirty(&state, &id_pitch));
    let reset_addrs: Vec<[u8; 3]> = drain_all_packets(&mut q)
        .into_iter()
        .map(|p| [p.as_slice()[5], p.as_slice()[6], p.as_slice()[7]])
        .collect();
    assert_eq!(reset_addrs, vec![[0x41, 0x01, 36], [0x41, 0x02, 36]]);

    q.clear();
    dev.sync_hardware(&state, &mut q);
    assert!(!drain_all_packets(&mut q)
        .iter()
        .any(|p| p.is_sysex && p.as_slice()[5] == 0x41));

    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::DrumNote {
                map: 1,
                note: 38,
                field: DrumNoteField::Pan,
            },
            value: 20,
        },
        &mut discard,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::DrumNote {
                map: 1,
                note: 42,
                field: DrumNoteField::DelaySend,
            },
            value: 55,
        },
        &mut discard,
    );
    assert_eq!(state.drum_maps[1].len(), 2);
    q.clear();
    dev.apply_edit(&mut state, Sc88ProCmd::ResetDrumMap(1), &mut q);
    assert!(state.drum_maps[1].is_empty());
    assert_eq!(drain_all_packets(&mut q).len(), 2);

    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SelectDrumNote { map: 1, note: 42 },
        &mut discard,
    );
    let bank = dev.context_bank(&state, 6);
    assert_eq!(
        bank,
        [
            Some(Sc88ProParamId::DrumNote {
                map: 1,
                note: 42,
                field: DrumNoteField::PitchCoarse
            }),
            Some(Sc88ProParamId::DrumNote {
                map: 1,
                note: 42,
                field: DrumNoteField::Level
            }),
            Some(Sc88ProParamId::DrumNote {
                map: 1,
                note: 42,
                field: DrumNoteField::Pan
            }),
            Some(Sc88ProParamId::DrumNote {
                map: 1,
                note: 42,
                field: DrumNoteField::ReverbSend
            }),
            Some(Sc88ProParamId::DrumNote {
                map: 1,
                note: 42,
                field: DrumNoteField::ChorusSend
            }),
            Some(Sc88ProParamId::DrumNote {
                map: 1,
                note: 42,
                field: DrumNoteField::DelaySend
            }),
            Some(Sc88ProParamId::DrumNote {
                map: 1,
                note: 42,
                field: DrumNoteField::AssignGroup
            }),
            Some(Sc88ProParamId::DrumNote {
                map: 1,
                note: 42,
                field: DrumNoteField::RxNoteOff
            }),
        ]
    );
}

#[test]
fn multibyte_drum_dt1_ingest_syx_roundtrip_and_gs_params_parity() {
    let dev = Sc88Pro::new();
    let mut src = Sc88ProState::default();
    let mut discard = OutboundQueue::default();

    dev.apply_edit(
        &mut src,
        Sc88ProCmd::SetPartRhythmMode {
            part: 10,
            mode: RhythmMode::DrumMap2,
        },
        &mut discard,
    );
    dev.apply_edit(
        &mut src,
        Sc88ProCmd::SelectDrumSet {
            part: 10,
            map: ToneMap::Sc88Pro,
            program: 25,
        },
        &mut discard,
    );

    let multi1 = encode_gs_dt1(0, 0x10, [0x41, 0x02, 35], &[90, 120, 85, 115], false);
    let multi2 = encode_gs_dt1(0, 0x10, [0x41, 0x19, 36], &[40, 0, 55], false);
    let mut ing = Sc88ProState::default();
    assert!(dev
        .ingest_hardware_midi(&mut ing, 0, multi1.as_slice())
        .is_state_changed());
    assert!(dev
        .ingest_hardware_midi(&mut ing, 0, multi2.as_slice())
        .is_state_changed());
    assert_eq!(ing.drum_maps[0].get(&35).and_then(|d| d.level), Some(90));
    assert_eq!(ing.drum_maps[0].get(&36).and_then(|d| d.level), Some(120));
    assert_eq!(ing.drum_maps[0].get(&37).and_then(|d| d.level), Some(85));
    assert_eq!(ing.drum_maps[0].get(&38).and_then(|d| d.level), Some(115));
    assert_eq!(
        ing.drum_maps[1].get(&36).and_then(|d| d.delay_send),
        Some(40)
    );
    assert_eq!(
        ing.drum_maps[1].get(&37).and_then(|d| d.delay_send),
        Some(0)
    );
    assert_eq!(
        ing.drum_maps[1].get(&38).and_then(|d| d.delay_send),
        Some(55)
    );

    for (map, note, field, val) in [
        (0u8, 36u8, DrumNoteField::PitchCoarse, 42u8),
        (0, 36, DrumNoteField::Pan, 0),
        (0, 38, DrumNoteField::RxNoteOff, 1),
        (0, 42, DrumNoteField::AssignGroup, 9),
        (1, 36, DrumNoteField::Level, 118),
        (1, 39, DrumNoteField::DelaySend, 64),
        (1, 40, DrumNoteField::RxNoteOn, 0),
    ] {
        dev.apply_edit(
            &mut src,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::DrumNote { map, note, field },
                value: val,
            },
            &mut discard,
        );
    }

    let syx = Sc88Pro::export_syx(&src, false);
    let mut dst = Sc88ProState::default();
    for frame in midi_host_core::split_syx_frames(&syx) {
        assert!(dev
            .ingest_hardware_midi(&mut dst, 0, frame)
            .is_state_changed());
    }
    assert_eq!(dst.parts[9].effective_rhythm_mode(), RhythmMode::DrumMap1);
    assert_eq!(dst.parts[10].effective_rhythm_mode(), RhythmMode::DrumMap2);
    assert_eq!(dst.parts[10].program, 25);
    assert_eq!(dst.drum_maps, src.drum_maps);

    let cat = catalog();
    for entry in &cat.gs_params.sections.drum_part {
        let nibble = entry.address_bytes[1] & 0x0F;
        if nibble == 0 {
            continue;
        }
        let field = DrumNoteField::from_addr_nibble(nibble)
            .expect("every 41 m1..m9 entry must decode to DrumNoteField");
        assert_eq!(
            field.bounds(),
            (entry.min, entry.max),
            "drum_part bounds mismatch for {}",
            entry.address_hex
        );
    }
}

#[test]
fn golden_scale_tuning_40_1x_40_arabian_manual_bytes_and_roundtrip() {
    let dev = Sc88Pro::new();
    // SC-88Pro Owner's Manual p.208 Arabian Scale example on Part 1 (`40 11 40`):
    // C=-6, C#=+45, D=-2, D#=-12, E=-51, F=-8, F#=+43, G=-4, G#=+47, A=0, A#=-10, B=-49
    let arabian: [i8; 12] = [-6, 45, -2, -12, -51, -8, 43, -4, 47, 0, -10, -49];
    let pkt = encode_part_scale_tuning(0, 0x10, 0, &arabian);
    assert_eq!(pkt.coalesce_key, Some([0, 0x40, 0x11, 0x40]));
    assert_eq!(
        pkt.as_slice(),
        &[
            0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x11, 0x40, 0x3A, 0x6D, 0x3E, 0x34, 0x0D, 0x38,
            0x6B, 0x3C, 0x6F, 0x40, 0x36, 0x0F, 0x76, 0xF7
        ]
    );

    // Part 10 (index 9 -> 40 10 40) & Part 16 (index 15 -> 40 1F 40)
    let p10 = encode_part_scale_tuning(0, 0x10, 9, &arabian);
    assert_eq!(p10.coalesce_key, Some([0, 0x40, 0x10, 0x40]));
    assert_eq!(&p10.as_slice()[5..8], &[0x40, 0x10, 0x40]);

    let p16 = encode_part_scale_tuning(0, 0x10, 15, &arabian);
    assert_eq!(p16.coalesce_key, Some([0, 0x40, 0x1F, 0x40]));
    assert_eq!(&p16.as_slice()[5..8], &[0x40, 0x1F, 0x40]);

    // `diff_states` emits a SINGLE 12-byte multi-byte DT1 at 40 1x 40 for non-default scale_tuning
    let def = Sc88ProState::default();
    let mut target = Sc88ProState::default();
    target.parts[0].scale_tuning = arabian;
    let mut q = OutboundQueue::default();
    dev.diff_states(&def, &target, &mut q);
    let pkts = drain_all_packets(&mut q);
    assert_eq!(pkts.len(), 1);
    assert_eq!(pkts[0].as_slice(), pkt.as_slice());

    // Multi-byte DT1 decode into fresh state
    let mut ing = Sc88ProState::default();
    assert!(dev
        .ingest_hardware_midi(&mut ing, 0, pkt.as_slice())
        .is_state_changed());
    assert_eq!(ing.parts[0].scale_tuning, arabian);

    // Single-note edit (40 11 44 -> E = -14c = 50 = 0x32)
    let mut single_q = OutboundQueue::default();
    dev.apply_edit(
        &mut ing,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::PartScaleTuning { part: 0, note: 4 },
            value: 50,
        },
        &mut single_q,
    );
    let single_pkt = single_q.pop_ready().unwrap();
    assert_eq!(&single_pkt.as_slice()[5..9], &[0x40, 0x11, 0x44, 0x32]);
    let mut ing2 = Sc88ProState::default();
    assert_eq!(
        dev.ingest_hardware_midi(&mut ing2, 0, single_pkt.as_slice()),
        IngestOutcome::StateChanged {
            touched_param: Some(Sc88ProParamId::PartScaleTuning { part: 0, note: 4 }),
            request_pull: false,
        }
    );
    assert_eq!(ing2.parts[0].scale_tuning[4], -14);

    // ApplyScaleTuningToAllParts emits 16 single-12-byte packets
    let mut all_state = Sc88ProState::default();
    let just = TemperamentPreset::JustMajor.offsets_for_root(2);
    let mut all_q = OutboundQueue::default();
    dev.apply_edit(
        &mut all_state,
        Sc88ProCmd::ApplyScaleTuningToAllParts { offsets: just },
        &mut all_q,
    );
    let all_pkts = drain_all_packets(&mut all_q);
    assert_eq!(all_pkts.len(), 16);
    for (p, pkt) in all_pkts.iter().enumerate() {
        assert_eq!(all_state.parts[p].scale_tuning, just);
        assert_eq!(pkt.as_slice().len(), 22);
    }
}

#[test]
fn golden_system_controls_patch_name_and_scene_lcd_roundtrip() {
    let dev = Sc88Pro::new();

    // 1. 4-byte nibblized Master Tune (40 00 00..03): -100.0c, 0.0c, +100.0c + manual p.208 points
    assert_eq!(
        master_tune_tenths_to_nibbles(-1000),
        [0x00, 0x00, 0x01, 0x08]
    );
    assert_eq!(master_tune_tenths_to_nibbles(0), [0x00, 0x04, 0x00, 0x00]);
    assert_eq!(
        master_tune_tenths_to_nibbles(1000),
        [0x00, 0x07, 0x0E, 0x08]
    );
    assert_eq!(master_tune_tenths_to_nibbles(196), [0x00, 0x04, 0x0C, 0x04]);
    assert_eq!(master_tune_tenths_to_nibbles(-39), [0x00, 0x03, 0x0D, 0x09]);
    for &t in &[-1000i16, -39, 0, 196, 1000] {
        assert_eq!(
            master_tune_nibbles_to_tenths(master_tune_tenths_to_nibbles(t)),
            t
        );
    }
    let mt_max = encode_master_tune(0, 0x10, 1000);
    assert_eq!(
        mt_max.as_slice(),
        &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x00, 0x00, 0x00, 0x07, 0x0E, 0x08, 0x23, 0xF7]
    );
    let mut ing = Sc88ProState::default();
    assert!(dev
        .ingest_hardware_midi(&mut ing, 0, mt_max.as_slice())
        .is_state_changed());
    assert_eq!(ing.system.master_tune_tenths, 1000);

    // 2. Master Volume (40 00 04), Master Key-Shift (40 00 05: -24/0/+24), Master Pan (40 00 06)
    let mut s = Sc88ProState::default();
    let mut q = OutboundQueue::default();
    dev.apply_edit(
        &mut s,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::MasterVolume,
            value: 96,
        },
        &mut q,
    );
    dev.apply_edit(
        &mut s,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::MasterKeyShift,
            value: 0x28,
        },
        &mut q,
    );
    dev.apply_edit(
        &mut s,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::MasterKeyShift,
            value: 0x58,
        },
        &mut q,
    );
    dev.apply_edit(
        &mut s,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::MasterPan,
            value: 1,
        },
        &mut q,
    );
    let pkts = drain_all_packets(&mut q);
    assert_eq!(pkts[0].as_slice()[5..9], [0x40, 0x00, 0x04, 96]);
    assert_eq!(pkts[1].as_slice()[5..9], [0x40, 0x00, 0x05, 0x58]); // Coalesced Key-Shift (+24 st)
    assert_eq!(pkts[2].as_slice()[5..9], [0x40, 0x00, 0x06, 0x01]);

    let mut ing_sys = Sc88ProState::default();
    for pkt in &pkts {
        assert!(dev
            .ingest_hardware_midi(&mut ing_sys, 0, pkt.as_slice())
            .is_state_changed());
    }
    assert_eq!(ing_sys.system.master_volume, 96);
    assert_eq!(ing_sys.system.master_key_shift, 0x58);
    assert_eq!(ing_sys.system.master_pan, 1);

    // 3. 16-byte ASCII GS Patch Name (40 01 00, Model ID 0x42): padding, truncation, sanitization
    assert_eq!(&sanitize_patch_name_bytes("Hi"), b"Hi              ");
    assert_eq!(
        &sanitize_patch_name_bytes("LongerThanSixteenChars"),
        b"LongerThanSixtee"
    );
    assert_eq!(&sanitize_patch_name_bytes("Café\tMix"), b"Caf  Mix        ");
    let pn_pkt = encode_patch_name(0, 0x10, "Verse 1");
    assert_eq!(
        pn_pkt.as_slice()[1..8],
        [0x41, 0x10, 0x42, 0x12, 0x40, 0x01, 0x00]
    );
    assert_eq!(pn_pkt.as_slice().len(), 26); // 8 hdr/addr + 16 ASCII + checksum + F7
    let mut ing_pn = Sc88ProState::default();
    assert!(dev
        .ingest_hardware_midi(&mut ing_pn, 0, pn_pkt.as_slice())
        .is_state_changed());
    assert_eq!(ing_pn.system.patch_name, "Verse 1");

    // 4. "Sync Scene Name to Hardware LCD" writes 40 01 00 on HostPersistedState::recall_scene
    let mut persisted =
        midi_host_core::HostPersistedState::for_device(&dev, Sc88ProState::default());
    persisted.device_state.system.sync_scene_name_to_lcd = true;
    persisted.capture_scene(0, Some("Chorus Café Pad!!".to_string()));
    persisted.device_state.system.patch_name.clear();
    let mut rq = OutboundQueue::default();
    assert!(persisted.recall_scene(&dev, 0, &mut rq).is_some());
    assert_eq!(persisted.device_state.system.patch_name, "Chorus Caf  Pad!");
    let r_pkts = drain_all_packets(&mut rq);
    assert!(r_pkts
        .iter()
        .any(|p| p.as_slice().len() == 26 && p.as_slice()[5..8] == [0x40, 0x01, 0x00]));
}

#[test]
fn golden_reverb_chorus_deep_params_and_dual_output_assign_roundtrip() {
    let dev = Sc88Pro::new();
    let mut state = Sc88ProState::default();
    let mut q = OutboundQueue::default();

    // Reverb Predelay (40 01 37) + Chorus Send to Reverb (40 01 3F) & Delay (40 01 40)
    for (id, val) in [
        (Sc88ProParamId::ReverbPredelayTime, 42u8),
        (Sc88ProParamId::ChorusSendToReverb, 64u8),
        (Sc88ProParamId::ChorusSendToDelay, 48u8),
    ] {
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw { id, value: val },
            &mut q,
        );
    }
    let fx_pkts = drain_all_packets(&mut q);
    assert_eq!(fx_pkts[0].as_slice()[5..9], [0x40, 0x01, 0x37, 42]);
    assert_eq!(fx_pkts[1].as_slice()[5..9], [0x40, 0x01, 0x3F, 64]);
    assert_eq!(fx_pkts[2].as_slice()[5..9], [0x40, 0x01, 0x40, 48]);

    let mut ing_fx = Sc88ProState::default();
    for pkt in &fx_pkts {
        assert!(dev
            .ingest_hardware_midi(&mut ing_fx, 0, pkt.as_slice())
            .is_state_changed());
    }
    assert_eq!(ing_fx.reverb.predelay_time, 42);
    assert_eq!(ing_fx.chorus.send_to_reverb, 64);
    assert_eq!(ing_fx.chorus.send_to_delay, 48);

    // Output Assign (40 4x 21): Part 1 (41), Part 10 (40), Part 16 (4F)
    q.clear();
    for (part, val) in [(0u8, 1u8), (9u8, 2u8), (15u8, 3u8)] {
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::PartOutputAssign(part),
                value: val,
            },
            &mut q,
        );
    }
    let out_pkts = drain_all_packets(&mut q);
    assert_eq!(out_pkts[0].as_slice()[5..9], [0x40, 0x41, 0x21, 0x01]);
    assert_eq!(out_pkts[1].as_slice()[5..9], [0x40, 0x40, 0x21, 0x02]);
    assert_eq!(out_pkts[2].as_slice()[5..9], [0x40, 0x4F, 0x21, 0x03]);

    let mut ing_out = Sc88ProState::default();
    for pkt in &out_pkts {
        assert!(dev
            .ingest_hardware_midi(&mut ing_out, 0, pkt.as_slice())
            .is_state_changed());
    }
    assert_eq!(ing_out.parts[0].output_assign, 1);
    assert_eq!(ing_out.parts[9].output_assign, 2);
    assert_eq!(ing_out.parts[15].output_assign, 3);
}

#[test]
fn golden_pitch_offset_fine_voice_reserve_tone_map0_and_rx_switches() {
    let dev = Sc88Pro::new();
    let mut state = Sc88ProState::default();
    let mut q = OutboundQueue::default();

    // 1. Pitch Offset Fine (40 1x 17..18): 2-byte nibblized -12.0 Hz (00 08), 0.0 Hz (08 00), +12.0 Hz (0F 08)
    for (part, tenths, expected_mid, expected_nibbles) in [
        (0u8, -120i16, 0x11u8, [0x00u8, 0x08u8]),
        (9u8, 0i16, 0x10u8, [0x08u8, 0x00u8]),
        (15u8, 120i16, 0x1Fu8, [0x0Fu8, 0x08u8]),
    ] {
        q.clear();
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetPartPitchOffsetFineTenths { part, tenths },
            &mut q,
        );
        let pkts = drain_all_packets(&mut q);
        assert_eq!(pkts.len(), 1);
        let bytes = pkts[0].as_slice();
        assert_eq!(
            bytes[5..10],
            [
                0x40,
                expected_mid,
                0x17,
                expected_nibbles[0],
                expected_nibbles[1]
            ]
        );

        let mut ing = Sc88ProState::default();
        ing.parts[usize::from(part)].pitch_offset_fine_tenths = 45;
        let out = dev.ingest_hardware_midi(&mut ing, 0, bytes);
        assert!(out.is_state_changed());
        assert_eq!(
            ing.parts[usize::from(part)].pitch_offset_fine_tenths,
            tenths
        );
    }

    // 2. Voice Reserve (40 01 10..1F): Part 10 at index 0, Part 1 at 1, Part 16 at 15, sum <= 64
    q.clear();
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetVoiceReserve {
            part: 9,
            voices: 24,
        },
        &mut q,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetVoiceReserve {
            part: 0,
            voices: 16,
        },
        &mut q,
    );
    // Requesting 40 when 40 already used (24+16) clamps strictly to 24 (64 - 40 = 24)
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetVoiceReserve {
            part: 15,
            voices: 40,
        },
        &mut q,
    );
    assert_eq!(state.system.voice_reserve[9], 24);
    assert_eq!(state.system.voice_reserve[0], 16);
    assert_eq!(state.system.voice_reserve[15], 24);
    let vr_pkts = drain_all_packets(&mut q);
    let last_vr = vr_pkts.last().unwrap().as_slice();
    assert_eq!(last_vr.len(), 26); // F0 41 10 42 12 [40 01 10] [16 bytes] CS F7
    assert_eq!(last_vr[5..8], [0x40, 0x01, 0x10]);
    assert_eq!(last_vr[8], 24); // Part 10 at GS wire byte 0
    assert_eq!(last_vr[9], 16); // Part 1 at GS wire byte 1
    assert_eq!(last_vr[23], 24); // Part 16 at GS wire byte 15

    let mut ing_vr = Sc88ProState::default();
    assert!(dev
        .ingest_hardware_midi(&mut ing_vr, 0, last_vr)
        .is_state_changed());
    assert_eq!(ing_vr.system.voice_reserve, state.system.voice_reserve);

    // 3. Tone Map-0 Number (40 4x 01) + Rx filters (40 1x 03..12, 23..24)
    q.clear();
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetParamRaw {
            id: Sc88ProParamId::PartToneMap0Number(0),
            value: 1,
        },
        &mut q,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetPartRxPreset {
            part: Some(0),
            lock_mixer_and_tones: true,
        },
        &mut q,
    );
    let rx_pkts = drain_all_packets(&mut q);
    assert_eq!(rx_pkts[0].as_slice()[5..9], [0x40, 0x41, 0x01, 0x01]);
    let mut ing_rx = Sc88ProState::default();
    for pkt in &rx_pkts {
        assert!(dev
            .ingest_hardware_midi(&mut ing_rx, 0, pkt.as_slice())
            .is_state_changed());
    }
    assert_eq!(ing_rx.parts[0].tone_map0_number, 1);
    assert!(!ing_rx.parts[0].rx_filters.program_change);
    assert!(!ing_rx.parts[0].rx_filters.bank_select);
    assert!(!ing_rx.parts[0].rx_filters.bank_select_lsb);
    assert!(!ing_rx.parts[0].rx_filters.volume);
    assert!(!ing_rx.parts[0].rx_filters.panpot);
    assert!(ing_rx.parts[0].rx_filters.note_message);

    // 4. Super-Part macros across Parts 1, 2, 3
    q.clear();
    let layers = vec![0u8, 1u8, 2u8];
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::ApplySuperPartLink {
            parts: layers.clone(),
            channel: 4,
        },
        &mut q,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::ApplySuperPartDetuneHzTenths {
            parts: layers.clone(),
            max_tenths: 20,
        },
        &mut q,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::ApplySuperPartDetuneCents {
            parts: layers.clone(),
            max_raw_offset: 16,
        },
        &mut q,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::ApplySuperPartPanWidth {
            parts: layers.clone(),
            width: 40,
        },
        &mut q,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::ApplySuperPartLevelBalance {
            parts: layers.clone(),
            base_level: 100,
            tilt: 64,
        },
        &mut q,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::ApplySuperPartTvfTva {
            parts: layers,
            cutoff: 78,
            resonance: 52,
            attack: 70,
            release: 82,
        },
        &mut q,
    );
    assert_eq!(state.parts[0].midi_channel, 4);
    assert_eq!(state.parts[1].midi_channel, 4);
    assert_eq!(state.parts[2].midi_channel, 4);
    assert_eq!(state.parts[0].pitch_offset_fine_tenths, -20);
    assert_eq!(state.parts[1].pitch_offset_fine_tenths, 0);
    assert_eq!(state.parts[2].pitch_offset_fine_tenths, 20);
    assert_eq!(state.parts[0].fine_tune, 48);
    assert_eq!(state.parts[1].fine_tune, 64);
    assert_eq!(state.parts[2].fine_tune, 80);
    assert_eq!(state.parts[0].pan, 24);
    assert_eq!(state.parts[1].pan, 64);
    assert_eq!(state.parts[2].pan, 104);
    assert_eq!(state.parts[0].level, 0);
    assert_eq!(state.parts[1].level, 50);
    assert_eq!(state.parts[2].level, 100);
    assert_eq!(state.parts[1].cutoff, 78);
    assert!(!drain_all_packets(&mut q).is_empty());
}

#[test]
fn end_to_end_smf_setup_roundtrip_and_multitrack_note_on_cutoff() {
    let dev = Sc88Pro::new();
    let mut src = Sc88ProState::default();
    let mut discard = OutboundQueue::default();

    dev.apply_edit(
        &mut src,
        Sc88ProCmd::SetMasterTuneTenths(-145),
        &mut discard,
    );
    dev.apply_edit(
        &mut src,
        Sc88ProCmd::SetPatchName("SplitLead S5".to_string()),
        &mut discard,
    );
    dev.apply_edit(
        &mut src,
        Sc88ProCmd::SetVoiceReserve {
            part: 0,
            voices: 12,
        },
        &mut discard,
    );
    dev.apply_edit(
        &mut src,
        Sc88ProCmd::SetVoiceReserve {
            part: 9,
            voices: 18,
        },
        &mut discard,
    );
    dev.apply_edit(
        &mut src,
        Sc88ProCmd::SelectTone {
            part: 0,
            map: ToneMap::Sc88,
            bank_msb: 8,
            program: 5,
        },
        &mut discard,
    );
    dev.apply_edit(
        &mut src,
        Sc88ProCmd::SetPartPitchOffsetFineTenths {
            part: 0,
            tenths: 35,
        },
        &mut discard,
    );
    for (id, val) in [
        (Sc88ProParamId::PartMonoPoly(0), 0u8),
        (Sc88ProParamId::PartKeyRangeLow(0), 36u8),
        (Sc88ProParamId::PartKeyRangeHigh(0), 79u8),
        (Sc88ProParamId::PartVelSenseDepth(0), 88u8),
        (Sc88ProParamId::PartVelSenseOffset(0), 50u8),
        (Sc88ProParamId::PartToneMap0Number(0), 2u8),
        (Sc88ProParamId::PartOutputAssign(15), 2u8),
    ] {
        dev.apply_edit(
            &mut src,
            Sc88ProCmd::SetParamRaw { id, value: val },
            &mut discard,
        );
    }
    dev.apply_edit(
        &mut src,
        Sc88ProCmd::SetPartRxPreset {
            part: Some(1),
            lock_mixer_and_tones: true,
        },
        &mut discard,
    );
    dev.apply_edit(
        &mut src,
        Sc88ProCmd::SetPartScaleTuning {
            part: 0,
            offsets: [-12, 0, -5, 0, 8, 0, -14, 0, 5, 0, -8, 0],
        },
        &mut discard,
    );

    let smf_bytes = midi_host_core::export_device_setup_smf(&dev, &src, false, 120.0, 480, 30);
    let mut dst = Sc88ProState::default();
    let report = midi_host_core::import_smf_setup(&smf_bytes, &dev, &mut dst, true)
        .expect("exported setup SMF must import cleanly");
    assert!(report.events_processed > 0);
    assert!(report.sysex_applied > 0);

    let mut diff_q = OutboundQueue::default();
    dev.diff_states(&dst, &src, &mut diff_q);
    assert!(
        diff_q.is_empty(),
        "expected zero hardware diff after export_device_setup_smf -> import_smf_setup"
    );

    // Format 1 SMF with Track 0 SysEx + Track 1 CC7=110 at tick 50, then NoteOn at tick 120,
    // followed by post-NoteOn CC7=10 at tick 240: stop_at_first_note_on=true ignores CC7=10.
    let dt1 = encode_gs_dt1(0, 0x10, [0x40, 0x11, 0x1D], &[48], true);
    let syx_slice = &dt1.as_slice()[1..]; // strip leading F0 for SMF SysEx event

    let mut t0_data = Vec::new();
    t0_data.push(0x00); // delta 0
    t0_data.push(0xF0);
    t0_data.push(syx_slice.len() as u8);
    t0_data.extend_from_slice(syx_slice);
    t0_data.extend_from_slice(&[0x78, 0x90, 60, 100]); // delta 120, NoteOn vel=100
    t0_data.extend_from_slice(&[0x78, 0xB0, 7, 10]); // delta 120, post-note CC7=10
    t0_data.extend_from_slice(&[0x00, 0xFF, 0x2F, 0x00]); // EOT

    let t1_data = vec![
        0x32, 0xB0, 7, 110, // delta 50, CC7=110
        0x00, 0xFF, 0x2F, 0x00, // EOT
    ];

    let mut mid_buf = Vec::new();
    mid_buf.extend_from_slice(b"MThd");
    mid_buf.extend_from_slice(&6u32.to_be_bytes());
    mid_buf.extend_from_slice(&1u16.to_be_bytes()); // Format 1 (parallel tracks)
    mid_buf.extend_from_slice(&2u16.to_be_bytes()); // 2 tracks
    mid_buf.extend_from_slice(&480u16.to_be_bytes()); // 480 PPQN
    for chunk in [&t0_data, &t1_data] {
        mid_buf.extend_from_slice(b"MTrk");
        mid_buf.extend_from_slice(&(chunk.len() as u32).to_be_bytes());
        mid_buf.extend_from_slice(chunk);
    }

    let mut cut_state = Sc88ProState::default();
    let rep = midi_host_core::import_smf_setup(&mid_buf, &dev, &mut cut_state, true).unwrap();
    assert_eq!(rep.stopped_at_tick, 120);
    assert_eq!(cut_state.parts[0].key_range_low, 48);
    assert_eq!(cut_state.parts[0].level, 110);
}

#[test]
fn golden_mode1_mode2_gm_on_and_port_b_roundtrip() {
    let dev = Sc88Pro::new();
    assert_eq!(
        dev.descriptor().midi_output_ports,
        &["Port A (Parts 1-16)", "Port B (Parts 17-32)"]
    );

    let mut state = Sc88ProState::default();
    assert!(!dev.secondary_output_port_active(&state));
    let mut q = OutboundQueue::default();

    // MODE-2: F0 41 10 42 12 00 00 7F 01 00 F7
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetSystemMode(SystemMode::Mode2Double),
        &mut q,
    );
    assert!(dev.secondary_output_port_active(&state));
    let pkts = drain_all_packets(&mut q);
    assert_eq!(pkts.len(), 1);
    assert!(pkts[0].coalesce_key.is_none());
    assert_eq!(pkts[0].post_delay_us, 50_000);
    assert_eq!(
        pkts[0].as_slice(),
        &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x00, 0x00, 0x7F, 0x01, 0x00, 0xF7]
    );

    // MODE-1: F0 41 10 42 12 00 00 7F 00 01 F7
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetSystemMode(SystemMode::Mode1Single),
        &mut q,
    );
    assert!(!dev.secondary_output_port_active(&state));
    let pkts1 = drain_all_packets(&mut q);
    assert_eq!(pkts1.len(), 1);
    assert!(pkts1[0].coalesce_key.is_none());
    assert_eq!(pkts1[0].post_delay_us, 50_000);
    assert_eq!(
        pkts1[0].as_slice(),
        &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x00, 0x00, 0x7F, 0x00, 0x01, 0xF7]
    );

    // GM System On: F0 7E 7F 09 01 F7
    dev.apply_edit(&mut state, Sc88ProCmd::GmSystemOn, &mut q);
    assert!(!state.parts[0].rx_filters.bank_select);
    assert!(!state.parts[0].rx_filters.nrpn);
    let gm_pkts = drain_all_packets(&mut q);
    assert_eq!(gm_pkts.len(), 1);
    assert_eq!(gm_pkts[0].post_delay_us, 50_000);
    assert_eq!(gm_pkts[0].as_slice(), &[0xF0, 0x7E, 0x7F, 0x09, 0x01, 0xF7]);

    let mut gm_ing = Sc88ProState::default();
    assert!(dev
        .ingest_hardware_midi(&mut gm_ing, 0, gm_pkts[0].as_slice())
        .is_state_changed());
    assert!(!gm_ing.parts[0].rx_filters.bank_select);
    assert!(!gm_ing.parts[15].rx_filters.nrpn);

    // Port B UpdatePartB (emits [0x50, ...] over Port A and decodes cleanly back into parts_b)
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetSystemMode(SystemMode::Mode2Double),
        &mut q,
    );
    q.clear();
    let mut pb = state.parts_b[0].clone();
    pb.level = 84;
    pb.pan = 32;
    pb.bank_msb = 16;
    pb.program = 24;
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::UpdatePartB {
            part: 0,
            updated: Box::new(pb),
        },
        &mut q,
    );
    let pb_pkts = drain_all_packets(&mut q);
    assert!(!pb_pkts.is_empty());
    assert!(pb_pkts.iter().all(|p| p.as_slice()[5] == 0x50));
    let mut ing_b = Sc88ProState {
        double_module_mode: true,
        ..Default::default()
    };
    for pkt in &pb_pkts {
        assert!(dev
            .ingest_hardware_midi(&mut ing_b, 0, pkt.as_slice())
            .is_state_changed());
    }
    assert_eq!(ing_b.parts_b[0].level, 84);
    assert_eq!(ing_b.parts_b[0].pan, 32);
    assert_eq!(ing_b.parts_b[0].bank_msb, 16);
    assert_eq!(ing_b.parts_b[0].program, 24);

    // CM-64 & Preset Patch #128 (EPILOGUE)
    dev.apply_edit(&mut state, Sc88ProCmd::InitCm64Map, &mut q);
    assert_eq!(state.parts[0].map, ToneMap::Sc55);
    assert_eq!(state.parts[0].bank_msb, 127);
    assert_eq!(state.parts[0].program, 0);
    assert_eq!(state.parts[9].program, 127);
    assert_eq!(state.parts[15].bank_msb, 126);
    assert_eq!(state.parts[15].program, 46);
    q.clear();
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::LoadPresetPatch { index: 128 },
        &mut q,
    );
    assert_eq!(state.system.patch_name, "EPILOGUE");
    assert_eq!(state.parts[0].program, 54);
    assert_eq!(state.parts[0].bank_msb, 16);
    assert!(state.parts[0].efx_enabled);
}

#[test]
fn mode2_constraint_skips_global_eq_part_eq_and_output_assign() {
    let dev = Sc88Pro::new();
    let mut state = Sc88ProState {
        double_module_mode: true,
        ..Default::default()
    };
    state.eq.low_gain = 0x48;
    state.eq.high_gain = 0x38;
    state.parts[0].eq_enabled = false;
    state.parts[0].output_assign = 2;
    state.parts[9].output_assign = 1;
    state.parts_b[0].eq_enabled = false;
    state.parts_b[0].output_assign = 3;
    state.parts_b[0].level = 92; // ensure Group B emits normal params

    let mut q = OutboundQueue::default();
    dev.sync_hardware(&state, &mut q);
    let pkts = drain_all_packets(&mut q);
    assert!(!pkts.is_empty());

    for pkt in &pkts {
        let s = pkt.as_slice();
        if s.len() >= 9 && s[0] == 0xF0 && s[3] == 0x42 && s[4] == 0x12 {
            let addr = [s[5], s[6], s[7]];
            assert!(
                addr[0] != 0x40 || addr[1] != 0x02,
                "MODE-2 must never emit Global 2-Band EQ (40 02 xx): {s:02X?}"
            );
            let is_part_ext = matches!(addr[0], 0x40 | 0x50) && (0x40..=0x4F).contains(&addr[1]);
            assert!(
                !(is_part_ext && matches!(addr[2], 0x20 | 0x21)),
                "MODE-2 must never emit Part EQ (20) or Output Assign (21): {s:02X?}"
            );
        }
    }
}

#[test]
fn golden_lcd_45h_text_and_16x16_bitmap_packing_and_roundtrip() {
    use crate::protocol::{
        encode_lcd_bitmap_page, encode_lcd_text, pack_lcd_bitmap_16x16, unpack_lcd_bitmap_16x16,
    };

    let dev = Sc88Pro::new();
    let pkt = encode_lcd_text(0, 0x10, "Piano\u{00E9}!");
    let b = pkt.as_slice();
    assert_eq!(&b[..8], &[0xF0, 0x41, 0x10, 0x45, 0x12, 0x10, 0x00, 0x00]);
    assert_eq!(&b[8..15], b"Piano !");
    assert_eq!(
        midi_host_core::checksum::roland_7bit(&b[5..b.len() - 2]),
        b[b.len() - 2]
    );
    assert_eq!(b.last().copied(), Some(0xF7));

    // >32 characters truncates cleanly to 32 bytes
    let long_pkt = encode_lcd_text(0, 0x10, &"A".repeat(48));
    assert_eq!(long_pkt.as_slice().len(), 5 + 3 + 32 + 2);

    // 16x16 bitmap packing per SC-88Pro manual p. 195
    assert_eq!(pack_lcd_bitmap_16x16(&[0u16; 16]), [0u8; 64]);
    let all_on = pack_lcd_bitmap_16x16(&[0xFFFFu16; 16]);
    assert!(all_on[..48].iter().all(|&v| v == 0x1F));
    assert!(all_on[48..64].iter().all(|&v| v == 0x10));

    let mut corners = [0u16; 16];
    corners[0] |= 1 << 0; // (row=0, col=0) => d00 bit 4 (0x10)
    corners[0] |= 1 << 15; // (row=0, col=15) => d48 bit 4 (0x10)
    corners[15] |= 1 << 0; // (row=15, col=0) => d15 bit 4 (0x10)
    corners[15] |= 1 << 15; // (row=15, col=15) => d63 bit 4 (0x10)
    let packed = pack_lcd_bitmap_16x16(&corners);
    assert_eq!(packed[0], 0x10);
    assert_eq!(packed[48], 0x10);
    assert_eq!(packed[15], 0x10);
    assert_eq!(packed[63], 0x10);
    assert_eq!(unpack_lcd_bitmap_16x16(&packed), corners);

    let bmp_pkt = encode_lcd_bitmap_page(0, 0x10, 1, &corners);
    assert_eq!(
        bmp_pkt.as_slice()[..8],
        [0xF0, 0x41, 0x10, 0x45, 0x12, 0x10, 0x01, 0x00]
    );
    assert_eq!(bmp_pkt.as_slice().len(), 5 + 3 + 64 + 2);

    let mut ing = Sc88ProState::default();
    assert!(dev
        .ingest_hardware_midi(&mut ing, 0, pkt.as_slice())
        .is_state_changed());
    assert_eq!(ing.lcd_text, "Piano !");
    assert!(dev
        .ingest_hardware_midi(&mut ing, 0, bmp_pkt.as_slice())
        .is_state_changed());
    assert_eq!(ing.lcd_bitmap, corners);
}

#[test]
fn user_memory_addressing_section_copy_swap_and_bounded_randomizer() {
    let dev = Sc88Pro::new();
    let mut state = Sc88ProState::default();
    let mut q = OutboundQueue::default();

    // User Instrument write & DT1 ingest round-trip
    state.parts[0].map = ToneMap::Sc88;
    state.parts[0].bank_msb = 16;
    state.parts[0].program = 4;
    state.parts[0].cutoff = 78;
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::WriteUserInstrument {
            bank_65: true,
            program: 12,
            from_part: 0,
        },
        &mut q,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::WriteUserDrumSet {
            slot_66: false,
            name: "Studio Kit".to_string(),
            from_map: 0,
        },
        &mut q,
    );
    dev.apply_edit(&mut state, Sc88ProCmd::WriteUserEfx { slot: 3 }, &mut q);
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::WriteUserPatch {
            slot: 2,
            name: "Custom U03".to_string(),
        },
        &mut q,
    );

    let user_pkts = drain_all_packets(&mut q);
    assert!(user_pkts
        .iter()
        .any(|p| p.as_slice()[5..8] == [0x20, 0x15, 12]));
    assert!(user_pkts
        .iter()
        .any(|p| p.as_slice()[5..8] == [0x21, 0x00, 0x00]));
    assert!(user_pkts
        .iter()
        .any(|p| p.as_slice()[5..8] == [0x22, 0x00, 3]));
    assert!(user_pkts
        .iter()
        .any(|p| p.as_slice()[5..8] == [0x23, 2, 0x08]));

    let mut ing_u = Sc88ProState::default();
    for pkt in &user_pkts {
        assert!(dev
            .ingest_hardware_midi(&mut ing_u, 0, pkt.as_slice())
            .is_state_changed());
    }
    let ui_slot = ing_u
        .user_memory
        .instruments
        .get(&crate::user_instrument_key(1, 12))
        .expect("User Instrument (65, 12) must ingest");
    assert_eq!(ui_slot.source_map, ToneMap::Sc88);
    assert_eq!(ui_slot.source_bank_msb, 16);
    assert_eq!(ui_slot.source_program, 4);
    assert_eq!(ui_slot.cutoff, 78);
    assert_eq!(
        ing_u.user_memory.drum_sets[0].as_ref().unwrap().name,
        "Studio Kit"
    );
    assert_eq!(
        ing_u.user_memory.patches.get(&2).unwrap().name,
        "Custom U03"
    );

    // Section Copy / Swap / Bounded Randomizer + StateHistory Undo
    let mut history = midi_host_core::StateHistory::new();
    state.parts[0].level = 115;
    state.parts[0].cutoff = 92;
    state.parts[1].level = 80;
    state.parts[1].cutoff = 40;
    history.push_undo_checkpoint_forced(state.clone());

    dev.apply_edit(&mut state, Sc88ProCmd::SwapParts { a: 0, b: 1 }, &mut q);
    assert_eq!(state.parts[0].midi_channel, 0); // preserved!
    assert_eq!(state.parts[1].midi_channel, 1); // preserved!
    assert_eq!(state.parts[0].level, 80);
    assert_eq!(state.parts[1].level, 115);

    history.push_undo_checkpoint_forced(state.clone());
    let locked_map = state.parts[0].map;
    let locked_prog = state.parts[0].program;
    let locked_ch = state.parts[0].midi_channel;
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::RandomizeSection {
            part: 0,
            seed: 42,
            opts: crate::RandomizeOptions {
                randomize_tvf_tva: true,
                randomize_mod_matrix: true,
                randomize_efx_params: true,
                lock_tone_and_channel: true,
            },
        },
        &mut q,
    );
    assert_eq!(state.parts[0].map, locked_map);
    assert_eq!(state.parts[0].program, locked_prog);
    assert_eq!(state.parts[0].midi_channel, locked_ch);
    assert!((36..=98).contains(&state.parts[0].cutoff));
    assert!((40..=92).contains(&state.parts[0].resonance));

    // Undo restores cleanly to pre-randomize state
    let (_, undone) = history.undo(&state).unwrap();
    assert_eq!(undone.parts[0].level, 80);
    assert_eq!(undone.parts[0].cutoff, 40);
}

#[test]
fn malformed_and_truncated_dt1_and_midi_inputs_never_panic() {
    let dev = Sc88Pro::new();
    let mut state = Sc88ProState::default();

    let valid_gs = encode_gs_dt1(0, 0x10, [0x40, 0x11, 0x19], &[88], false);
    for len in 0..valid_gs.as_slice().len() {
        assert_eq!(
            crate::protocol::parse_gs_dt1(&valid_gs.as_slice()[..len]),
            None
        );
        assert_eq!(
            dev.ingest_hardware_midi(&mut state, 0, &valid_gs.as_slice()[..len]),
            IngestOutcome::Ignored
        );
    }

    let valid_lcd = crate::protocol::encode_lcd_text(0, 0x10, "SafeText");
    for len in 0..valid_lcd.as_slice().len() {
        assert_eq!(
            crate::protocol::parse_roland_dt1(
                &valid_lcd.as_slice()[..len],
                crate::protocol::DISPLAY_MODEL_ID
            ),
            None
        );
        assert_eq!(
            dev.ingest_hardware_midi(&mut state, 0, &valid_lcd.as_slice()[..len]),
            IngestOutcome::Ignored
        );
    }

    // Bad checksum & non-7-bit data byte
    let mut bad_csum = valid_gs.as_slice().to_vec();
    bad_csum[9] ^= 0x01;
    assert_eq!(crate::protocol::parse_gs_dt1(&bad_csum), None);
    assert_eq!(
        dev.ingest_hardware_midi(&mut state, 0, &bad_csum),
        IngestOutcome::Ignored
    );

    let mut non_7bit = valid_gs.as_slice().to_vec();
    non_7bit[8] = 0x80;
    assert_eq!(crate::protocol::parse_gs_dt1(&non_7bit), None);

    // Extreme GS address carry boundary (7F 7F 7F + multibyte) and truncated channel MIDI
    let extreme = encode_gs_dt1(0, 0x10, [0x7F, 0x7F, 0x7E], &[1, 2, 3, 4], false);
    let _ = dev.ingest_hardware_midi(&mut state, 0, extreme.as_slice());
    for short_midi in [
        &[][..],
        &[0xB0][..],
        &[0xB0, 7][..],
        &[0xC0][..],
        &[0xF8][..],
        &[0xFE][..],
        &[0xF0, 0xF7][..],
    ] {
        assert_eq!(
            dev.ingest_hardware_midi(&mut state, 0, short_midi),
            IngestOutcome::Ignored
        );
    }

    // Oversized packet clamps without panic, and part_to_gs_block masks cleanly
    let oversized = encode_gs_dt1(0, 0x10, [0x40, 0x11, 0x00], &[0x20u8; 300], false);
    assert_eq!(oversized.as_slice().len(), midi_host_core::MAX_PACKET_LEN);
    let _ = crate::protocol::part_to_gs_block(255);

    // Deterministic PRNG byte fuzzing across both ports
    let mut rng: u64 = 0xA5A5_5A5A_1357_2468;
    let mut buf = Vec::new();
    for case in 0..256u32 {
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
        let len = rng as usize % 80;
        buf.clear();
        for i in 0..len {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(case as u64 + i as u64);
            buf.push((rng >> 24) as u8);
        }
        let _ = crate::protocol::parse_gs_dt1(&buf);
        let _ = dev.ingest_hardware_midi(&mut state, (case % 2) as u8, &buf);
    }
}
