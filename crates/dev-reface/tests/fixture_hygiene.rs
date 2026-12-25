use dev_reface::{
    RefaceCs, RefaceCsParamId, RefaceCsState, RefaceDx, RefaceDxParamId, RefaceDxState,
};
use midi_host_core::{
    export_device_setup_smf, export_device_sync_syx, import_smf_setup, split_syx_frames,
    HostPersistedState, MidiBindingKey, SynthDevice,
};

const REFACE_CS_V1_JSON: &str = include_str!("fixtures/reface_cs_v1.json");
const REFACE_DX_V1_JSON: &str = include_str!("fixtures/reface_dx_v1.json");

fn assert_valid_yamaha_frames(label: &str, frames: &[&[u8]]) {
    for (idx, frame) in frames.iter().enumerate() {
        assert_eq!(
            frame.first().copied(),
            Some(0xF0),
            "{label} frame {idx}: F0"
        );
        assert_eq!(frame.last().copied(), Some(0xF7), "{label} frame {idx}: F7");
        for &b in &frame[1..frame.len() - 1] {
            assert!(b <= 0x7F, "{label} frame {idx}: non-7-bit byte 0x{b:02X}");
        }
    }
}

#[test]
fn reface_cs_fixture_deserializes_sanitizes_and_roundtrips_syx() {
    let mut persisted: HostPersistedState<RefaceCs> =
        serde_json::from_str(REFACE_CS_V1_JSON).expect("reface_cs_v1.json must parse");
    let dev = RefaceCs::new();
    persisted.sanitize_for_device(&dev);

    let st = &persisted.device_state;
    assert_eq!(st.device_id, 2);
    assert_eq!(st.midi_channel, 1);
    assert_eq!(st.patch_name, "Warm Poly Pad");
    assert_eq!(st.param(RefaceCsParamId::OscType), 1);
    assert_eq!(st.param(RefaceCsParamId::Cutoff), 94);
    assert_eq!(st.param(RefaceCsParamId::Resonance), 48);
    assert_eq!(
        persisted.midi_learn.find_by_param(&RefaceCsParamId::Cutoff),
        Some(MidiBindingKey::channel_cc(1, 74))
    );
    assert!(persisted.modulators[0].enabled);

    let syx = export_device_sync_syx(&dev, st, false);
    assert_eq!(syx.len(), 61, "Reface CS Bulk Dump must be 61 bytes");
    let frames = split_syx_frames(&syx);
    assert_eq!(frames.len(), 3, "Reface CS Bulk Dump must have 3 frames");
    assert_valid_yamaha_frames("reface_cs_v1", &frames);

    let mut ingested = RefaceCsState {
        device_id: st.device_id,
        ..Default::default()
    };
    for frame in &frames {
        let _ = dev.ingest_hardware_midi(&mut ingested, 0, frame);
    }
    assert_eq!(ingested.tg_bytes, st.tg_bytes);

    let roundtrip_json = serde_json::to_string(&persisted).expect("serialize CS persisted state");
    let decoded: HostPersistedState<RefaceCs> =
        serde_json::from_str(&roundtrip_json).expect("re-deserialize CS persisted state");
    assert_eq!(decoded, persisted);

    // .mid setup SMF round-trip
    let smf_bytes = export_device_setup_smf(&dev, st, false, 120.0, 480, 20);
    let mut smf_ingested = RefaceCsState {
        device_id: st.device_id,
        ..Default::default()
    };
    let rep = import_smf_setup(&smf_bytes, &dev, &mut smf_ingested, true)
        .expect("reface_cs_v1 setup SMF must import cleanly");
    assert!(rep.sysex_applied >= 1);
    assert_eq!(smf_ingested.tg_bytes, st.tg_bytes);
}

#[test]
fn reface_dx_fixture_deserializes_sanitizes_and_roundtrips_syx() {
    let mut persisted: HostPersistedState<RefaceDx> =
        serde_json::from_str(REFACE_DX_V1_JSON).expect("reface_dx_v1.json must parse");
    let dev = RefaceDx::new();
    persisted.sanitize_for_device(&dev);

    let st = &persisted.device_state;
    assert_eq!(st.device_id, 1);
    assert_eq!(st.midi_channel, 3);
    assert_eq!(st.voice_name(), "Glass EP 1");
    assert_eq!(st.algorithm(), 4);
    assert_eq!(st.param(RefaceDxParamId::OpLevel(3)), 86);
    assert_eq!(st.param(RefaceDxParamId::OpFreqMode(3)), 1);
    assert_eq!(
        persisted
            .midi_learn
            .find_by_param(&RefaceDxParamId::OpLevel(0)),
        Some(MidiBindingKey::channel_cc(3, 85))
    );
    assert!(persisted.modulators[0].enabled);

    let syx = export_device_sync_syx(&dev, st, false);
    assert_eq!(
        syx.len(),
        241,
        "Reface DX Voice Bulk Dump must be 241 bytes"
    );
    let frames = split_syx_frames(&syx);
    assert_eq!(
        frames.len(),
        7,
        "Reface DX Voice Bulk Dump must have 7 frames"
    );
    assert_valid_yamaha_frames("reface_dx_v1", &frames);

    let mut ingested = RefaceDxState {
        device_id: st.device_id,
        ..Default::default()
    };
    for frame in &frames {
        let _ = dev.ingest_hardware_midi(&mut ingested, 0, frame);
    }
    assert_eq!(ingested.common_bytes, st.common_bytes);
    assert_eq!(ingested.op_bytes, st.op_bytes);

    let roundtrip_json = serde_json::to_string(&persisted).expect("serialize DX persisted state");
    let decoded: HostPersistedState<RefaceDx> =
        serde_json::from_str(&roundtrip_json).expect("re-deserialize DX persisted state");
    assert_eq!(decoded, persisted);

    // .mid setup SMF round-trip
    let smf_bytes = export_device_setup_smf(&dev, st, false, 120.0, 480, 20);
    let mut smf_ingested = RefaceDxState {
        device_id: st.device_id,
        ..Default::default()
    };
    let rep = import_smf_setup(&smf_bytes, &dev, &mut smf_ingested, true)
        .expect("reface_dx_v1 setup SMF must import cleanly");
    assert!(rep.sysex_applied >= 1);
    assert_eq!(smf_ingested.common_bytes, st.common_bytes);
    assert_eq!(smf_ingested.op_bytes, st.op_bytes);
}
