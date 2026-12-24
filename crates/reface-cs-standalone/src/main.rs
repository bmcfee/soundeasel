use dev_reface::{RefaceCs, RefaceCsUi};

fn main() -> eframe::Result<()> {
    midi_host_standalone::run_standalone::<RefaceCs, RefaceCsUi>(RefaceCs::new())
}
