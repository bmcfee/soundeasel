//! Dedicated `egui` hardware editors for Yamaha Reface CS and Reface DX.

pub(crate) mod browser_util;
pub mod cs_ui;
pub mod dx_ui;

pub use cs_ui::RefaceCsUi;
pub use dx_ui::RefaceDxUi;
