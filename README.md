# SoundEasel

A Rust hardware MIDI / SysEx synthesizer controller framework — delivered as both a **standalone desktop app** and a **CLAP audio/MIDI plugin** — designed to expand across multiple hardware synths, starting with full support for the **Roland SC-88Pro** Sound Canvas.

> [!WARNING]
> **AI-Generated Code — Use at Your Own Risk (No Guarantees)**
> This entire repository (Rust crates, Python manual extraction scripts, UI layouts, CLAP plumbing, tests, and CI workflows) was written by an AI coding assistant. It is an experimental personal project provided **as-is, with no warranties or guarantees of any kind**. While automated unit tests and golden-byte checks pass, bugs, protocol edge cases, UI quirks, or unexpected MIDI/SysEx behavior may still exist. Test carefully with your hardware, keep backups of important synth/DAW projects, and do not rely on it in mission-critical live or studio rigs without verifying it yourself.

## Screenshots

### 3-Pane Tone & Drum Browser (Instrument Selection)

![SoundEasel Roland SC-88Pro Tone & Drum Browser](assets/screenshots/browser.png)

### Insertion Effect (EFX) Pedalboard

![SoundEasel Roland SC-88Pro Insertion Effect Pedalboard](assets/screenshots/efx.png)

## What It Does

`SoundEasel` decouples hardware synthesizer protocol logic and `egui` interfaces from the host transport so a single synth driver compiles into both a standalone desktop utility and a DAW-hosted CLAP plugin:

- **16-Part Mixer & Stem Bouncing**: Per-part MIDI channel, real-time note activity LEDs, active tone/drum jump-to-browser, level, pan, Reverb/Chorus/Delay sends, Insertion Effect (EFX) assign toggle, and Mute/Solo wired directly to a stuck-note-safe `StemGate` for clean audio stem recording.
- **3-Pane Tone & Drum Browser**: Browse all 1,117 unique preset tones (1,610 selectable entries) across **SC-88Pro**, **SC-88**, and **SC-55** maps grouped by GM/GS instrument family, base program, and variation bank (`CC#0` / `CC#32`), plus all 42 preset drum sets, one-click tone/drum-hit audition previews, GS drum note maps, and instant cross-family fuzzy search.
- **Part Synth & Global FX Editors**: TVF Cutoff/Resonance, TVA/TVF Attack/Decay/Release, Vibrato LFO, Pitch Bend Range, Coarse/Fine Tune, Portamento, and Part FX sends with live vector filter/envelope plots, plus dedicated **Rev & Cho** and **Delay & EQ** tabs with BPM-to-ms delay subdivision buttons (`1/4`, `1/8`, `1/8D`, `1/16`, `1/16T`) synced to DAW transport tempo (CLAP) or manual BPM (standalone).
- **64-Algorithm Insertion Effect (EFX) Pedalboard**: Data-driven hardware-style faceplates for all 64 SC-88Pro EFX algorithms (Stereo-EQ with live response curve, 8-band Spectrum graphic EQ, Auto Wah, Rotary speaker cabinet, Multi-Tap Delays with BPM subdivision sync, Pitch Shifters, Lo-Fi, Series/Multi pedalboards, and Parallel racks), styled after BOSS compact-pedal colors with draggable `::` panel headers, 8px grid snapping, signal-chain patch cables, and EFX Control Source/Depth 1 & 2 routing.
- **Diff-Based Scenes, Undo/Redo, A/B & Dirty Indicators**: 16-slot diff-based Scene snapshots (recallable from the UI strip, incoming MIDI Program Change / CC, or the CLAP `scene_select` automation parameter even when the editor window is closed), bounded 64-step coalesced Undo/Redo (`Ctrl+Z` / `Ctrl+Shift+Z`), A/B comparison (`A/B` + `A->B`), and subtle dirty-parameter markers on modified controls.
- **Sound-Design & Live Performance Ergonomics**: Stuck-note-safe **Follow Part** input channel remapping (with sustain release on part switch), one-click **Audition** (Note / Triad / Drum Hit), immediate 16-channel **Panic** (`CC 123` + `CC 120`), and real-time **DIN MIDI bandwidth telemetry** (`3125 B/s` bar, pending SysEx queue count, and held-voice readout).
- **Paced & Coalescing SysEx Engine**: Immediate channel MIDI (notes, pitch bend, Panic, Audition) flows on a dedicated unthrottled lane with zero head-of-line blocking, while Roland GS DT1 SysEx messages coalesce in-place per address during rapid knob drags and pace cleanly by a configurable cooldown (default `30 ms`, `50 ms` after GS Reset).
- **MIDI CC Learn, Soft Takeover & Context Bank**: Right-click any control for **Learn MIDI**, **Clear MIDI Mapping**, or **Reset to Default**. Includes software pot pickup (±2 MIDI steps / crossing latch) and a toggleable 8-knob **Context Bank** (default CCs `21..=28` for Launchkey Mini MK3 Custom Pot Mode) that dynamically targets the active tab's key parameters.
- **Patch, SysEx, Setup `.mid` & DAW Bank Exports**: Save/load full state, scenes, and MIDI Learn mappings as `.json`; export hardware sync dumps as `.syx` or one-click tempo-paced **Standard MIDI File (`.mid`)** setup bars (configurable BPM / PPQN); trigger granular hardware syncs (**Sync Full**, **Sync Part**, **Sync EFX**) with an **Auto-Sync on Load** toggle; and use pre-generated static bank files ([exports/sc88pro.reabank](exports/sc88pro.reabank) for REAPER and [exports/sc88pro.midnam](exports/sc88pro.midnam) for Ardour/Mixbus/Pro Tools).

## Repository Layout

| Path | Description |
| --- | --- |
| [crates/midi-host-core](crates/midi-host-core) | Pure-Rust host primitives: `OutboundPacket`, dual-lane `OutboundQueue`, Roland/Yamaha checksums, `SynthDevice`, `MidiLearnEngine`, diff Scenes / `StateHistory` / `AbBuffer`, `InputRouter` / `StemGate` / `AuditionScheduler`, `WireTelemetry` / `VoiceActivityTracker`, tempo subdivisions, `.syx` & paced `.mid` SMF export. |
| [crates/midi-host-ui](crates/midi-host-ui) | Pure-`egui` shared theme, host toolbar (Scenes, Undo/Redo, A/B, Follow Part, Audition, Panic, Sync scopes, Setup `.mid` export, DIN telemetry strip), and MIDI-learnable knobs, faders, sliders, combos, and toggles shared identically by standalone and CLAP targets. |
| [crates/midi-host-standalone](crates/midi-host-standalone) | Generic `eframe` + `midir` standalone runner with hardware MIDI In/Out, manual BPM control, and optional Unix (ALSA / CoreMIDI) virtual MIDI input port. |
| [crates/midi-host-clap](crates/midi-host-clap) | Reusable CLAP-only plugin shell built on `nice-plug`, `nice-plug-egui`, and lock-free `rtrb` SPSC ring buffers (`macro_1..macro_8` + `scene_select` automation, closed-GUI scene worker, transport tempo, telemetry, and `state_json` project persistence). |
| [crates/dev-sc88pro](crates/dev-sc88pro) | Roland SC-88Pro protocol driver, embedded Appendix JSON tables, state model, golden-byte tests, and `egui` UI. |
| [crates/sc88pro-standalone](crates/sc88pro-standalone) | Standalone SC-88Pro desktop binary (`soundeasel-sc88pro`) plus a CLI hardware MIDI `smoke_test`. |
| [crates/sc88pro-clap](crates/sc88pro-clap) | Thin CLAP-only `cdylib` target exporting `SoundEasel: Roland SC-88Pro` (`com.soundeasel.sc88pro`). |
| [xtask](xtask) | Bundler CLI wrapping `nice-plug-xtask` (`cargo xtask bundle sc88pro-clap --release`, configured via [bundler.toml](bundler.toml)). |
| [data/sc88pro](data/sc88pro) | Version-controlled JSON tables (`tones.json`, `drums.json`, `efx.json`, `gs_params.json`) parsed from Chapter 8 of the SC-88Pro Owner's Manual. |
| [exports](exports) | Pre-generated static DAW bank definition files (`sc88pro.reabank` for REAPER, `sc88pro.midnam` for Ardour/Mixbus/Pro Tools). |
| [scripts](scripts) | Python extraction (`extract_sc88pro_manual.py`), validation (`validate_sc88pro_data.py`), and bank-file exporter (`export_bank_files.py`) scripts. |

## Quick Start

### Option 1: Pre-built Release Binaries

Download the archive for your platform from the GitHub Releases page. Each archive contains `soundeasel-sc88pro.clap`, `soundeasel-sc88pro`, and `exports/` (`sc88pro.reabank` & `sc88pro.midnam`).

Install the CLAP plugin into your system's CLAP directory:

- **Linux**: `~/.clap/soundeasel-sc88pro.clap`
- **macOS (Apple Silicon)**: `~/Library/Audio/Plug-Ins/CLAP/soundeasel-sc88pro.clap`
- **Windows**: `C:\Program Files\Common Files\CLAP\soundeasel-sc88pro.clap`

> [!NOTE]
> macOS release builds are currently unsigned. If Gatekeeper prevents your DAW from loading the plugin, remove the quarantine attribute with `xattr -dr com.apple.quarantine ~/Library/Audio/Plug-Ins/CLAP/soundeasel-sc88pro.clap`.

### Option 2: Build from Source

Requires a recent Rust toolchain (`rustup` / `cargo`). On Linux (Ubuntu/Debian), install the ALSA and X11/OpenGL development headers first:

```bash
sudo apt-get install libasound2-dev pkg-config libgl1-mesa-dev libx11-dev libxcb1-dev libxkbcommon-dev
```

Run the standalone application:

```bash
cargo run --release -p sc88pro-standalone --bin soundeasel-sc88pro
```

Build and install the CLAP plugin into `~/.clap/`:

```bash
make install-clap
```

Or bundle manually without symlinking:

```bash
cargo xtask bundle sc88pro-clap --release
```

## How to Use It

### Using the CLAP Plugin in REAPER (or Another CLAP Host)

1. Install `soundeasel-sc88pro.clap` into your CLAP folder and rescan plugins in REAPER.
2. Insert **SoundEasel: Roland SC-88Pro** on a MIDI track.
3. Open the track's **Routing** window and set **MIDI Hardware Output** to the MIDI port connected to your SC-88Pro (make sure SysEx output is enabled on that MIDI device in REAPER preferences).
4. Incoming track notes, pitch bend, sustain (`CC#64`), and unmapped CCs pass straight through (respecting **Follow Part** and Mixer **Mute/Solo** stem gating), while plugin UI edits, **Macro 1–8** and **Scene Select** automation lanes, and learned CCs emit coalesced/paced MIDI and SysEx directly onto the track's MIDI output.
5. Saving your `.rpp` project stores the full SC-88Pro state, 16 scenes, and MIDI Learn bindings inside the project; reopening the project automatically queues a paced hardware sync when **Auto-Sync on Load** is enabled.

### Using the Standalone App

1. Launch `soundeasel-sc88pro` and select your hardware interface under **Out** in the top toolbar.
2. Optionally select a hardware controller under **In** for MIDI CC Learn / Context Bank / MIDI Scene Trigger control.
3. On Linux/macOS, enable **Virtual "Roland SC-88Pro In"** to expose an ALSA/CoreMIDI virtual MIDI input port so REAPER, Renoise, or another sequencer can send notes through the standalone editor for clean note + SysEx merging onto a single hardware port.
4. Click **Reset** to send GS Reset (`F0 41 10 42 12 40 00 7F 00 41 F7`), use **Sync Full** / **Sync Part** / **Sync EFX** for granular hardware synchronization, or click **Export Setup .mid** to save a tempo-paced setup bar for your DAW timeline.

### MIDI Learn, Soft Takeover & Context Bank

- **Right-click** any knob, fader, slider, combo box, or toggle to **Learn MIDI**, **Clear MIDI Mapping**, or **Reset to Default** (double-click knobs/faders to reset, hold `Shift` while dragging for fine control).
- While armed, turn any hardware CC knob to bind it, or press `Esc` to cancel.
- **Soft takeover**: When switching parts, EFX algorithms, or tabs, bound encoders unlatch (`◦` badge) and ignore incoming moves until the physical knob crosses or comes within ±2 steps of the parameter's current value.
- **Launchkey CC 21–28 Bank**: Toggle in the toolbar to dynamically map CCs `21..=28` (and DAW automation lanes `Macro 1..8` in CLAP mode) to the active tab's 8-parameter Context Bank. Explicit per-parameter learned bindings always take precedence over Context Bank slots.

### Hardware Smoke Test (CLI)

To test basic ALSA/MIDI connectivity without launching the GUI:

```bash
cargo run -p sc88pro-standalone --bin smoke_test -- --list
cargo run -p sc88pro-standalone --bin smoke_test -- --dry-run
cargo run -p sc88pro-standalone --bin smoke_test -- --port 0 --cooldown-ms 30
```

## Development & Verification

Run the Python data/bank validators and the full Rust test suite (including golden-byte protocol tests, real-time CLAP queue/learn/scene tests, and headless `egui` layout/non-overlap checks across all 64 EFX algorithms):

```bash
python3 scripts/validate_sc88pro_data.py
python3 scripts/export_bank_files.py --check
RUSTFLAGS="-D warnings" cargo test --workspace --all-targets
```

## License

Dual-licensed under `MIT OR Apache-2.0` (see workspace [Cargo.toml](Cargo.toml)). Roland, Sound Canvas, SC-88Pro, and BOSS are trademarks of Roland Corporation; this project is an independent, unofficial controller with no affiliation with Roland.
