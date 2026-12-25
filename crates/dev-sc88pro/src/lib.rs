//! Roland SC-88Pro synthesizer driver (core protocol, embedded catalog, and state).
//!
//! Intentionally decoupled from GUI crates so it can be shared cleanly by
//! standalone hosts, CLAP plugins, and headless CLI tools.

pub mod data;
pub mod driver;
pub mod protocol;
pub mod sc88pro_viz;
pub mod scale_tuning;
pub mod section_ops;
pub mod state;
pub mod super_part;
pub mod tags;
pub mod ui;

pub use data::{
    catalog, BulkDumpRequestEntry, DrumCatalog, DrumNoteEntry, DrumSetEntry, EfxAlgorithm,
    EfxCatalog, EfxControlKind, EfxDataTable, EfxParameter, GsParamCatalog, GsParamEntry,
    PresetPatchEntry, PresetPatchLayer, Sc88ProCatalog, ToneCatalog, ToneEntry, ToneMap,
};
pub use driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId, Sc88ProPullScope};
pub use protocol::{
    advance_gs_address, drum_setup_addr, encode_bank_and_program, encode_cc, encode_gm_system_on,
    encode_gs_dt1, encode_gs_reset, encode_gs_rq1, encode_gs_rq1_on_port, encode_lcd_bitmap_page,
    encode_lcd_display_page, encode_lcd_text, encode_master_tune, encode_part_group_dt1,
    encode_patch_name, encode_pitch_offset_fine, encode_roland_dt1, encode_system_mode_set,
    encode_user_drum_name, encode_user_drum_param, encode_user_efx, encode_user_instrument,
    encode_user_patch_name, encode_voice_reserve, gs_block_to_part, master_tune_nibbles_to_tenths,
    master_tune_tenths_to_nibbles, pack_lcd_bitmap_16x16, parse_gs_dt1, parse_roland_dt1,
    part_ctrl_addr_mid, part_ext_addr_mid, part_patch_addr_mid, part_to_gs_block,
    pitch_offset_fine_nibbles_to_tenths, pitch_offset_fine_tenths_to_nibbles, sanitize_patch_name,
    sanitize_patch_name_bytes, sanitize_voice_reserves, set_voice_reserve_clamped,
    unpack_lcd_bitmap_16x16, ParsedGsDt1, SystemMode, DEFAULT_DEVICE_ID, DISPLAY_MODEL_ID,
    DT1_COMMAND_ID, GS_MODEL_ID, LCD_ICON_NOTE, LCD_ICON_SMILE, LCD_ICON_WAVE,
    MAX_VOICE_RESERVE_TOTAL, ROLAND_MANUFACTURER_ID, RQ1_COMMAND_ID,
};
pub use sc88pro_viz::{
    classify_efx_topology, compute_efx_delay_taps, compute_global_delay_taps, eq_2band_gain_db,
    evaluate_efx_bode_db, global_delay_center_ms, nearest_global_delay_center_byte, DelayTap,
    EfxDef, EfxTopology,
};
pub use scale_tuning::{
    encode_part_scale_tuning, parse_scl, scale_cent_to_wire, transpose_scale_tuning,
    wire_to_scale_cent, ParsedSclScale, SclParseError, TemperamentPreset, NOTE_NAMES,
};
pub use section_ops::{
    copy_mod_matrix, copy_part, copy_scale_tuning, init_part, randomize_section, swap_parts,
    RandomizeOptions,
};
pub use state::{
    source_byte_to_tone_map, tone_map_to_source_byte, user_instrument_key, ChorusState, DelayState,
    DrumMap, DrumNoteField, DrumNoteParams, EfxState, EqState, ModDest, ModSource, PartModMatrix,
    PartRxFilters, PartState, ReverbState, RhythmMode, RxSwitch, Sc88ProState, SystemState,
    SyxCaptureHandle, SyxCaptureSnapshot, UserDrumSetSlot, UserEfxSlot, UserInstrumentSlot,
    UserMemoryState, UserPatchSlot,
};
pub use super_part::{
    super_part_fine_tune, super_part_hz_tenths, super_part_levels, super_part_pans,
    symmetric_offsets, MAX_SUPER_PART_LAYERS,
};
pub use tags::{ToneKey, ToneTagEntry, ToneTagStore};
pub use ui::Sc88ProUi;
