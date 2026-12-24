use dev_reface::{RefaceDx, RefaceDxUi};

fn main() -> eframe::Result<()> {
    midi_host_standalone::run_standalone::<RefaceDx, RefaceDxUi>(RefaceDx::new())
}
