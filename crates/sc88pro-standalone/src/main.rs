use dev_sc88pro::{Sc88Pro, Sc88ProUi};

fn main() -> eframe::Result<()> {
    midi_host_standalone::run_standalone::<Sc88Pro, Sc88ProUi>(Sc88Pro::new())
}
