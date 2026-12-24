//! Yamaha Reface CS and Reface DX hardware synthesizer drivers and `egui` UIs.

pub mod cs;
pub mod cs_viz;
pub mod data;
pub mod dx;
pub mod dx_viz;
pub mod ui;
pub mod viz_common;
pub mod yamaha;

pub use cs::{RefaceCs, RefaceCsCmd, RefaceCsParamId, RefaceCsState, CS_TG_LEN};
pub use cs_viz::{
    compute_cs_spectrum, cs_delay_time_ms, cs_eg_param_to_seconds, cs_eg_seconds_to_param,
    cs_filter_gain_db, cs_filter_gain_linear, cutoff_param_to_hz, evaluate_cs_envelopes_at,
    feg_cutoff_excursion_hz, hz_to_cutoff_param, is_lfo_audio_rate, is_near_self_oscillation,
    lfo_speed_to_hz, sample_cs_osc_cycles, sample_effect_plot, CsEffectPlot, CsEnvEval,
    CsEnvTrajectory, CsFxType, CsLfoAssign, CsOscType, CsSpectralStem, CsSynthSnapshot, EnvStage,
};
pub use data::{
    cs_catalog, dx_algorithms, dx_catalog, CsParamCatalog, DxAlgorithm, DxAlgorithmCatalog,
    DxEffectTypeMeta, DxParamCatalog,
};
pub use dx::{
    export_dx_bank_syx, parse_dx_syx_voices, DxVoicePatch, RefaceDx, RefaceDxCmd, RefaceDxParamId,
    RefaceDxState, DX_COMMON_LEN, DX_OP_LEN,
};
pub use dx_viz::{
    amp_to_mod_index, axis_x_to_time, bessel_jn, classify_harmonicity, compute_sidebands,
    evaluate_dx_envelopes_at, fixed_hz_to_coarse_fine, format_midi_note, format_op_freq_compact,
    format_time_short, midi_note_to_hz, operator_freq_hz, operator_ratio_relative_to_f0,
    rate_to_segment_seconds, ratio_to_coarse_fine, sample_feedback_cycle, segment_seconds_to_rate,
    time_to_axis_x, HarmonicityClass, OpEnvEval, OpEnvStage, OpEnvTrajectory, OpParams,
    SidebandComponent, SidebandMode, DEFAULT_REF_F0_HZ,
};
pub use ui::{RefaceCsUi, RefaceDxUi};
pub use yamaha::{
    bulk_dump_packet, dump_request_packet, encode_bulk_dump, encode_dump_request,
    encode_midi_control_change, encode_param_change, encode_receive_channel_change,
    midi_control_packet, param_change_packet, parse_yamaha_sysex, receive_channel_packet,
    YamahaMessage, BULK_FOOTER_ADDR, BULK_HEADER_ADDR, MODEL_CS, MODEL_DX, REFACE_GROUP_HIGH,
    REFACE_GROUP_LOW, SYSTEM_BASE_ADDR, YAMAHA_MANUFACTURER_ID,
};
