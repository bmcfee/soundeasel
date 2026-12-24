//! Dedicated `egui` hardware editors for Yamaha Reface CS and Reface DX.

pub(crate) mod browser_util;
pub mod cs_ui;
pub(crate) mod cs_viz_ui;
pub(crate) mod dx_algo_graph;
pub(crate) mod dx_env_plot;
pub(crate) mod dx_sideband_ruler;
pub mod dx_ui;

pub use cs_ui::RefaceCsUi;
pub use dx_ui::RefaceDxUi;
