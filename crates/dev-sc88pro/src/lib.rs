//! Roland SC-88Pro synthesizer driver (core protocol, embedded catalog, and state).
//!
//! Intentionally decoupled from GUI crates so it can be shared cleanly by
//! standalone hosts, CLAP plugins, and headless CLI tools.

pub mod data;
pub mod driver;
pub mod protocol;
pub mod state;
pub mod ui;

pub use data::{
    catalog, DrumCatalog, DrumNoteEntry, DrumSetEntry, EfxAlgorithm, EfxCatalog, EfxControlKind,
    EfxDataTable, EfxParameter, GsParamCatalog, GsParamEntry, Sc88ProCatalog, ToneCatalog,
    ToneEntry, ToneMap,
};
pub use driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId};
pub use protocol::{
    encode_bank_and_program, encode_cc, encode_gs_dt1, encode_gs_reset, part_ctrl_addr_mid,
    part_ext_addr_mid, part_patch_addr_mid, part_to_gs_block, DEFAULT_DEVICE_ID, DT1_COMMAND_ID,
    GS_MODEL_ID, ROLAND_MANUFACTURER_ID,
};
pub use state::{
    ChorusState, DelayState, EfxState, EqState, PartState, ReverbState, Sc88ProState,
};
pub use ui::Sc88ProUi;
