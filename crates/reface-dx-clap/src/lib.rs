//! Concrete CLAP-only plugin target for the Yamaha Reface DX hardware synthesizer.

use std::sync::Arc;

use dev_reface::{dx_algorithms, dx_catalog, RefaceDx, RefaceDxUi};
use midi_host_clap::{
    FixedSysEx, HostEguiEditor, MidiHostClap, DEFAULT_CLAP_FEATURES, STEREO_PASSTHROUGH_LAYOUTS,
};
use nice_plug::prelude::*;

/// Thin newtype exporting [`MidiHostClap<RefaceDx, RefaceDxUi>`] via `nice_export_clap!`.
pub struct RefaceDxClap(MidiHostClap<RefaceDx, RefaceDxUi>);

impl Default for RefaceDxClap {
    fn default() -> Self {
        let _ = dx_catalog();
        let _ = dx_algorithms();
        Self(MidiHostClap::new(RefaceDx::new()))
    }
}

impl Plugin for RefaceDxClap {
    const NAME: &'static str = "SoundEasel — Yamaha Reface DX";
    const VENDOR: &'static str = "SoundEasel";
    const URL: &'static str = "https://github.com/soundeasel";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = STEREO_PASSTHROUGH_LAYOUTS;
    const MIDI_INPUT: MidiConfig = MidiConfig::MidiCCs;
    const MIDI_OUTPUT: MidiConfig = MidiConfig::MidiCCs;
    const SAMPLE_ACCURATE_AUTOMATION: bool = false;

    type Editor = HostEguiEditor<RefaceDx, RefaceDxUi>;
    type SysExMessage = FixedSysEx;
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.0.params_arc()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Self::Editor> {
        self.0.create_editor()
    }

    fn activate(
        &mut self,
        _audio_io_layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        _context: &mut impl ActivateContext<Self>,
    ) -> bool {
        self.0.activate_host(buffer_config)
    }

    fn reset(&mut self) {
        self.0.reset_host();
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        self.0.process_host(buffer, context)
    }
}

impl ClapPlugin for RefaceDxClap {
    const CLAP_ID: &'static str = "com.soundeasel.reface-dx";
    const CLAP_DESCRIPTION: Option<&'static str> =
        Some("SoundEasel bidirectional 4-operator FM MIDI / SysEx controller for Yamaha Reface DX");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = DEFAULT_CLAP_FEATURES;
}

nice_export_clap!(RefaceDxClap);
