//! Exhaustive parameter-matrix verification over EVERY [`Sc88ProParamId`] variant.

use midi_host_core::{OutboundQueue, SynthDevice};

use crate::data::catalog;
use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId};
use crate::protocol::parse_gs_dt1;
use crate::state::{DrumNoteField, ModDest, ModSource, RxSwitch, Sc88ProState};

use super::drain_all_packets;

/// Compile-time exhaustiveness guard: must match every [`Sc88ProParamId`] variant without `_`.
fn assert_variant_covered(id: Sc88ProParamId) -> &'static str {
    match id {
        Sc88ProParamId::PartRxChannel(_) => "PartRxChannel",
        Sc88ProParamId::PartLevel(_) => "PartLevel",
        Sc88ProParamId::PartPan(_) => "PartPan",
        Sc88ProParamId::PartRandomPan(_) => "PartRandomPan",
        Sc88ProParamId::PartReverbSend(_) => "PartReverbSend",
        Sc88ProParamId::PartChorusSend(_) => "PartChorusSend",
        Sc88ProParamId::PartDelaySend(_) => "PartDelaySend",
        Sc88ProParamId::PartKeyShift(_) => "PartKeyShift",
        Sc88ProParamId::PartPitchBendRange(_) => "PartPitchBendRange",
        Sc88ProParamId::PartFineTune(_) => "PartFineTune",
        Sc88ProParamId::PartPortamentoOn(_) => "PartPortamentoOn",
        Sc88ProParamId::PartPortamentoTime(_) => "PartPortamentoTime",
        Sc88ProParamId::PartVibratoRate(_) => "PartVibratoRate",
        Sc88ProParamId::PartVibratoDepth(_) => "PartVibratoDepth",
        Sc88ProParamId::PartCutoff(_) => "PartCutoff",
        Sc88ProParamId::PartResonance(_) => "PartResonance",
        Sc88ProParamId::PartAttack(_) => "PartAttack",
        Sc88ProParamId::PartDecay(_) => "PartDecay",
        Sc88ProParamId::PartRelease(_) => "PartRelease",
        Sc88ProParamId::PartVibratoDelay(_) => "PartVibratoDelay",
        Sc88ProParamId::PartRhythmMap(_) => "PartRhythmMap",
        Sc88ProParamId::PartEqEnabled(_) => "PartEqEnabled",
        Sc88ProParamId::PartOutputAssign(_) => "PartOutputAssign",
        Sc88ProParamId::PartEfxEnabled(_) => "PartEfxEnabled",
        Sc88ProParamId::PartCc1Controller(_) => "PartCc1Controller",
        Sc88ProParamId::PartCc2Controller(_) => "PartCc2Controller",
        Sc88ProParamId::PartMonoPoly(_) => "PartMonoPoly",
        Sc88ProParamId::PartPitchOffsetFine(_) => "PartPitchOffsetFine",
        Sc88ProParamId::PartVelSenseDepth(_) => "PartVelSenseDepth",
        Sc88ProParamId::PartVelSenseOffset(_) => "PartVelSenseOffset",
        Sc88ProParamId::PartKeyRangeLow(_) => "PartKeyRangeLow",
        Sc88ProParamId::PartKeyRangeHigh(_) => "PartKeyRangeHigh",
        Sc88ProParamId::PartToneMap0Number(_) => "PartToneMap0Number",
        Sc88ProParamId::PartRxSwitch { .. } => "PartRxSwitch",
        Sc88ProParamId::VoiceReserve(_) => "VoiceReserve",
        Sc88ProParamId::PartModDepth { .. } => "PartModDepth",
        Sc88ProParamId::PartScaleTuning { .. } => "PartScaleTuning",
        Sc88ProParamId::DrumNote { .. } => "DrumNote",
        Sc88ProParamId::MasterTune => "MasterTune",
        Sc88ProParamId::MasterVolume => "MasterVolume",
        Sc88ProParamId::MasterKeyShift => "MasterKeyShift",
        Sc88ProParamId::MasterPan => "MasterPan",
        Sc88ProParamId::ReverbMacro => "ReverbMacro",
        Sc88ProParamId::ReverbCharacter => "ReverbCharacter",
        Sc88ProParamId::ReverbPreLpf => "ReverbPreLpf",
        Sc88ProParamId::ReverbLevel => "ReverbLevel",
        Sc88ProParamId::ReverbTime => "ReverbTime",
        Sc88ProParamId::ReverbDelayFeedback => "ReverbDelayFeedback",
        Sc88ProParamId::ReverbPredelayTime => "ReverbPredelayTime",
        Sc88ProParamId::ChorusMacro => "ChorusMacro",
        Sc88ProParamId::ChorusPreLpf => "ChorusPreLpf",
        Sc88ProParamId::ChorusLevel => "ChorusLevel",
        Sc88ProParamId::ChorusFeedback => "ChorusFeedback",
        Sc88ProParamId::ChorusDelay => "ChorusDelay",
        Sc88ProParamId::ChorusRate => "ChorusRate",
        Sc88ProParamId::ChorusDepth => "ChorusDepth",
        Sc88ProParamId::ChorusSendToReverb => "ChorusSendToReverb",
        Sc88ProParamId::ChorusSendToDelay => "ChorusSendToDelay",
        Sc88ProParamId::DelayMacro => "DelayMacro",
        Sc88ProParamId::DelayPreLpf => "DelayPreLpf",
        Sc88ProParamId::DelayTimeCenter => "DelayTimeCenter",
        Sc88ProParamId::DelayTimeRatioLeft => "DelayTimeRatioLeft",
        Sc88ProParamId::DelayTimeRatioRight => "DelayTimeRatioRight",
        Sc88ProParamId::DelayLevelCenter => "DelayLevelCenter",
        Sc88ProParamId::DelayLevelLeft => "DelayLevelLeft",
        Sc88ProParamId::DelayLevelRight => "DelayLevelRight",
        Sc88ProParamId::DelayLevel => "DelayLevel",
        Sc88ProParamId::DelayFeedback => "DelayFeedback",
        Sc88ProParamId::DelaySendToReverb => "DelaySendToReverb",
        Sc88ProParamId::EqLowFreq => "EqLowFreq",
        Sc88ProParamId::EqLowGain => "EqLowGain",
        Sc88ProParamId::EqHighFreq => "EqHighFreq",
        Sc88ProParamId::EqHighGain => "EqHighGain",
        Sc88ProParamId::EfxParam(_) => "EfxParam",
        Sc88ProParamId::EfxSendToReverb => "EfxSendToReverb",
        Sc88ProParamId::EfxSendToChorus => "EfxSendToChorus",
        Sc88ProParamId::EfxSendToDelay => "EfxSendToDelay",
        Sc88ProParamId::EfxControlSource1 => "EfxControlSource1",
        Sc88ProParamId::EfxControlDepth1 => "EfxControlDepth1",
        Sc88ProParamId::EfxControlSource2 => "EfxControlSource2",
        Sc88ProParamId::EfxControlDepth2 => "EfxControlDepth2",
        Sc88ProParamId::EfxSendEqSwitch => "EfxSendEqSwitch",
    }
}

fn verify_param_id_case(
    base_state: &Sc88ProState,
    id: Sc88ProParamId,
    is_default_state_valid: bool,
) {
    let dev = Sc88Pro::new();
    let tag = assert_variant_covered(id);

    // 1. Metadata & formatting checks
    let label = dev
        .param_label(base_state, &id)
        .unwrap_or_else(|| panic!("{tag} ({id:?}) returned None param_label"));
    assert!(
        !label.trim().is_empty(),
        "{tag} ({id:?}) returned empty param_label"
    );

    let init_fmt = dev
        .format_param_value(base_state, &id)
        .unwrap_or_else(|| panic!("{tag} ({id:?}) returned None format_param_value"));
    assert!(
        !init_fmt.trim().is_empty(),
        "{tag} ({id:?}) returned empty format_param_value"
    );

    if is_default_state_valid {
        let def_norm = dev
            .default_param_norm(&id)
            .unwrap_or_else(|| panic!("{tag} ({id:?}) returned None default_param_norm"));
        assert!(
            (0.0..=1.0).contains(&def_norm),
            "{tag} ({id:?}) default_param_norm out of range: {def_norm}"
        );
    }

    // 2. GS address table consistency (bidirectional)
    if let Some(addr) = Sc88Pro::param_gs_address(&id) {
        let wire_byte = match id {
            Sc88ProParamId::PartRandomPan(_) => 0x00,
            Sc88ProParamId::PartPan(_) => 0x40,
            _ => Sc88Pro::get_param_raw(base_state, &id).unwrap_or(0),
        };
        let decoded = Sc88Pro::param_from_gs_address(addr, wire_byte).unwrap_or_else(|| {
            panic!("{tag} ({id:?}) failed reverse lookup from GS addr {addr:02X?}")
        });
        match id {
            Sc88ProParamId::PartPitchBendRange(p) => assert_eq!(
                decoded,
                Sc88ProParamId::PartModDepth {
                    part: p,
                    source: ModSource::Bend,
                    dest: ModDest::Pitch,
                }
            ),
            _ => assert_eq!(decoded, id, "reverse lookup mismatch for {tag} ({id:?})"),
        }
    }

    // 3. Monotonic norm writes at [0.0, 0.5, 1.0] + 7-bit MIDI / checksum + ingest round-trip
    let mut observed_norms = [0.0f32; 3];
    for (idx, &target_norm) in [0.0f32, 0.5, 1.0].iter().enumerate() {
        let mut src = base_state.clone();
        let mut fresh = base_state.clone();
        let mut q = OutboundQueue::default();

        dev.set_param_norm(&mut src, &id, target_norm, &mut q);
        let pkts = drain_all_packets(&mut q);
        assert!(
            !pkts.is_empty(),
            "{tag} ({id:?}) emitted 0 packets for norm {target_norm}"
        );

        for pkt in &pkts {
            let bytes = pkt.as_slice();
            if pkt.is_sysex {
                assert_eq!(bytes.first().copied(), Some(0xF0), "{tag} missing 0xF0");
                assert_eq!(bytes.last().copied(), Some(0xF7), "{tag} missing 0xF7");
                for &b in &bytes[1..bytes.len() - 1] {
                    assert!(b <= 0x7F, "{tag} emitted >7-bit SysEx byte 0x{b:02X}");
                }
                assert!(
                    parse_gs_dt1(bytes).is_some(),
                    "{tag} ({id:?}) failed Roland checksum: {bytes:02X?}"
                );
            } else {
                assert!(bytes.len() >= 2, "{tag} channel packet too short");
                for &b in &bytes[1..] {
                    assert!(b <= 0x7F, "{tag} emitted >7-bit MIDI byte 0x{b:02X}");
                }
            }

            let outcome = dev.ingest_hardware_midi(&mut fresh, 0, bytes);
            assert!(
                outcome.is_state_changed(),
                "{tag} ({id:?}) ingest did not apply for {bytes:02X?}: {outcome:?}"
            );
        }

        let got_src_raw = Sc88Pro::get_param_raw(&src, &id).unwrap();
        let got_fresh_raw = Sc88Pro::get_param_raw(&fresh, &id).unwrap();
        assert_eq!(
            got_fresh_raw, got_src_raw,
            "{tag} ({id:?}) raw drift after ingest at norm={target_norm}"
        );

        let src_norm = dev.get_param_norm(&src, &id).unwrap();
        let fresh_norm = dev.get_param_norm(&fresh, &id).unwrap();
        assert!(
            (src_norm - fresh_norm).abs() < 1e-6,
            "{tag} ({id:?}) norm drift after ingest: {src_norm} vs {fresh_norm}"
        );

        let fmt_after = dev
            .format_param_value(&src, &id)
            .unwrap_or_else(|| panic!("{tag} ({id:?}) format_param_value None at {target_norm}"));
        assert!(!fmt_after.trim().is_empty());

        observed_norms[idx] = src_norm;
    }

    assert!(
        observed_norms[0] <= observed_norms[1] + 1e-5
            && observed_norms[1] <= observed_norms[2] + 1e-5,
        "{tag} ({id:?}) non-monotonic norms: {observed_norms:?}"
    );
    assert!(
        observed_norms[0] <= 1e-4,
        "{tag} ({id:?}) norm(0.0) should hit min, got {}",
        observed_norms[0]
    );
    assert!(
        (observed_norms[2] - 1.0).abs() <= 1e-4,
        "{tag} ({id:?}) norm(1.0) should hit max, got {}",
        observed_norms[2]
    );
}

#[test]
fn exhaustive_all_param_variants_metadata_bounds_sysex_and_roundtrip() {
    use Sc88ProParamId::*;

    let default_state = Sc88ProState::default();

    // 1. All Global system FX & EFX fixed parameters
    let global_ids = [
        MasterTune,
        MasterVolume,
        MasterKeyShift,
        MasterPan,
        VoiceReserve(0),
        VoiceReserve(9),
        VoiceReserve(15),
        ReverbMacro,
        ReverbCharacter,
        ReverbPreLpf,
        ReverbLevel,
        ReverbTime,
        ReverbDelayFeedback,
        ReverbPredelayTime,
        ChorusMacro,
        ChorusPreLpf,
        ChorusLevel,
        ChorusFeedback,
        ChorusDelay,
        ChorusRate,
        ChorusDepth,
        ChorusSendToReverb,
        ChorusSendToDelay,
        DelayMacro,
        DelayPreLpf,
        DelayTimeCenter,
        DelayTimeRatioLeft,
        DelayTimeRatioRight,
        DelayLevelCenter,
        DelayLevelLeft,
        DelayLevelRight,
        DelayLevel,
        DelayFeedback,
        DelaySendToReverb,
        EqLowFreq,
        EqLowGain,
        EqHighFreq,
        EqHighGain,
        EfxSendToReverb,
        EfxSendToChorus,
        EfxSendToDelay,
        EfxControlSource1,
        EfxControlDepth1,
        EfxControlSource2,
        EfxControlDepth2,
        EfxSendEqSwitch,
    ];
    for id in global_ids {
        verify_param_id_case(&default_state, id, true);
    }

    // 2. Active EfxParam(1..=20) across EVERY SC-88Pro EFX algorithm in catalog
    let dev = Sc88Pro::new();
    let mut covered_efx_slots = [false; 20];
    let mut discard = OutboundQueue::default();
    for algo in &catalog().efx.algorithms {
        let mut efx_state = Sc88ProState::default();
        dev.apply_edit(
            &mut efx_state,
            Sc88ProCmd::SetEfxType {
                type_msb: algo.type_msb,
                type_lsb: algo.type_lsb,
            },
            &mut discard,
        );
        for p in &algo.parameters {
            assert!(
                (1..=20).contains(&p.param_index),
                "unexpected slot {} in {}",
                p.param_index,
                algo.name
            );
            covered_efx_slots[usize::from(p.param_index - 1)] = true;
            verify_param_id_case(&efx_state, EfxParam(p.param_index), false);
        }
    }
    assert!(
        covered_efx_slots.iter().all(|&c| c),
        "all 20 EfxParam slots (1..=20) must be exercised across catalog algorithms"
    );

    // 3. All Per-Part parameters + full 6x11 ModMatrix across Part 1 (0), Part 10 (9), Part 16 (15)
    for part in [0u8, 9u8, 15u8] {
        for id in [
            PartRxChannel(part),
            PartLevel(part),
            PartPan(part),
            PartRandomPan(part),
            PartReverbSend(part),
            PartChorusSend(part),
            PartDelaySend(part),
            PartKeyShift(part),
            PartPitchBendRange(part),
            PartFineTune(part),
            PartPortamentoOn(part),
            PartPortamentoTime(part),
            PartVibratoRate(part),
            PartVibratoDepth(part),
            PartCutoff(part),
            PartResonance(part),
            PartAttack(part),
            PartDecay(part),
            PartRelease(part),
            PartVibratoDelay(part),
            PartRhythmMap(part),
            PartEqEnabled(part),
            PartOutputAssign(part),
            PartEfxEnabled(part),
            PartCc1Controller(part),
            PartCc2Controller(part),
            PartMonoPoly(part),
            PartPitchOffsetFine(part),
            PartVelSenseDepth(part),
            PartVelSenseOffset(part),
            PartKeyRangeLow(part),
            PartKeyRangeHigh(part),
            PartToneMap0Number(part),
        ] {
            verify_param_id_case(&default_state, id, true);
        }

        for sw in RxSwitch::ALL {
            verify_param_id_case(&default_state, PartRxSwitch { part, switch: sw }, true);
        }

        for src in ModSource::ALL {
            for dst in ModDest::ALL {
                verify_param_id_case(
                    &default_state,
                    PartModDepth {
                        part,
                        source: src,
                        dest: dst,
                    },
                    true,
                );
            }
        }
        for note in [0u8, 4u8, 11u8] {
            verify_param_id_case(&default_state, PartScaleTuning { part, note }, true);
        }
    }

    // 4. All 9 DrumNote fields across both Drum Map 1 (0) and Drum Map 2 (1)
    for map in [0u8, 1u8] {
        for note in [36u8, 42u8] {
            for field in DrumNoteField::ALL {
                verify_param_id_case(&default_state, DrumNote { map, note, field }, true);
            }
        }
    }
}
