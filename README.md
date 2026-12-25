# SoundEasel

A Rust hardware MIDI / SysEx synthesizer controller framework — delivered as **standalone desktop applications** and **CLAP audio/MIDI plugins** — supporting:

- **Roland SC-88Pro** Sound Canvas (`soundeasel-sc88pro` / `soundeasel-sc88pro.clap`)
- **Yamaha Reface CS** Virtual Analog Synthesizer (`soundeasel-reface-cs` / `soundeasel-reface-cs.clap`)
- **Yamaha Reface DX** 4-Operator FM Synthesizer (`soundeasel-reface-dx` / `soundeasel-reface-dx.clap`)

> [!WARNING]
> **AI-Generated Code — Use at Your Own Risk (No Guarantees)**
> This entire repository (Rust crates, Python manual extraction scripts, UI layouts, CLAP plumbing, packaging scripts, tests, and CI workflows) was written by an AI coding assistant. It is an experimental personal project provided **as-is, with no warranties or guarantees of any kind**. While automated unit tests and golden-byte checks pass, bugs, protocol edge cases, UI quirks, or unexpected MIDI/SysEx behavior may still exist. Test carefully with your hardware, keep backups of important synth/DAW projects, and do not rely on it in mission-critical live or studio rigs without verifying it yourself.

## Screenshots

### Roland SC-88Pro — Signal-Flow Graph, 2D Stereo Mix Stage & 16-Part Mixer

![SoundEasel Roland SC-88Pro Signal-Flow, 2D Mix Stage & Mixer](assets/screenshots/sc88pro-mixer.png)

### Roland SC-88Pro — Insertion Effect (EFX) Pedalboard & Bode Plot

![SoundEasel Roland SC-88Pro Insertion Effect Pedalboard](assets/screenshots/efx.png)

### Roland SC-88Pro — 3-Tap Stereo Delay Impulse & Global 2-Band EQ Bode

![SoundEasel Roland SC-88Pro 3-Tap Delay Impulse & 2-Band EQ Bode](assets/screenshots/sc88pro-delay-eq.png)

### Roland SC-88Pro — 3-Pane Tone & Drum Browser

![SoundEasel Roland SC-88Pro Tone & Drum Browser](assets/screenshots/browser.png)

### Yamaha Reface DX — Interactive FM Algorithm Graph, 4-Op Envelopes & Sideband Ruler

![SoundEasel Yamaha Reface DX Editor](assets/screenshots/reface-dx.png)

### Yamaha Reface CS — Morphing Oscillator Scope, 18 dB/oct Filter Bode & Coupled AEG/FEG

![SoundEasel Yamaha Reface CS Editor](assets/screenshots/reface-cs.png)

## What It Does

`SoundEasel` decouples hardware synthesizer protocol logic and `egui` interfaces from the host transport so a single synth driver compiles into both a standalone desktop application and a DAW-hosted CLAP plugin.

### Supported Synthesizers

#### Roland SC-88Pro
- **Multitimbral Signal-Flow & EFX Topology Graph**: Collapsible overview strip showing `Direct` vs. `To EFX` part routing, live `Single` / `Dual Serial` / `Dual Parallel` EFX topologies, Global Reverb/Chorus/Delay sends and cross-sends, `2B EQ`, and `OUT1` / dry `OUT2` lanes with hover path highlighting and click-to-tab navigation.
- **16-Part Mixer, 2D Stereo Mix Stage & Stem Bouncing**: Toggleable **2D Mix Stage** (`Pan × Wet Send` with selectable `Reverb`/`Chorus`/`Delay`/`Max Wet` Y-axis, radius scaled by `Level`, diamond drum markers, `Shift` fine precision, `Alt+drag`/scroll-wheel `Level`, and right-click MIDI Learn) paired with the 16-part mixer grid (channel, activity LEDs, jump-to-browser, sends, EFX assign, and stuck-note-safe `StemGate` Mute/Solo).
- **3-Pane Tone & Drum Browser**: Browse all 1,117 unique preset tones (1,610 selectable entries) across **SC-88Pro**, **SC-88**, and **SC-55** maps grouped by GM/GS instrument family, base program, and variation bank (`CC#0` / `CC#32`), plus all 42 preset drum sets, one-click tone/drum-hit audition previews, GS drum note maps, and instant cross-family fuzzy search.
- **Part Synth, 3-Tap Delay & 2-Band EQ Visualizations**: Centered bipolar delta bars (`-64 .. 0 [ROM Default] .. +63`) for relative GS TVF/TVA synth offsets, alongside **Rev & Cho** and **Delay & EQ** tabs featuring an interactive **Global 2-Band EQ Bode Plot** (draggable `200/400 Hz` and `3/6 kHz` shelving handles, dimmed with a bypass overlay in Double Module Mode) and a **Global 3-Tap Stereo Delay Impulse Plot** (`L`/`C`/`R` stems, polarity-aware feedback echoes, and host BPM subdivision ticks with `1/4`, `1/8`, `1/8D`, `1/16`, `1/16T` presets).
- **64-Algorithm Insertion Effect (EFX) Pedalboard**: Data-driven hardware-style faceplates for all 64 SC-88Pro EFX algorithms styled after BOSS compact-pedal colors with draggable `::` panel headers, 8px grid snapping, signal-chain patch cables, EFX Control Source/Depth 1 & 2 routing, plus automatic **EFX Bode** (`Stereo-EQ`, `Spectrum`, `Enhancer`, `Phaser`, `Auto Wah`, `Lo-Fi 2`, and multi-FX 3-band EQs) and **EFX Multi-Tap Delay** impulse plots when applicable.
- **Roland GS `DT1`/`RQ1` Hardware Sync & Scoped `.syx` Archiving**: Send active-session `RQ1` (`11h`) requests (`Pull Active Session (Part A + FX)`) or bulk `0C 00 00` archive pulls (`Archive User Memory (.syx)` / `Archive ALL`), ingest multi-byte GS `DT1` (`12h`) packets and channel CCs/Program Changes with strict zero-echo prevention, track live incoming `DT1` progress with one-click `Save Archive .syx`, and use **Live HW Sync** / direct CLAP `midir` **HW Sync Port** monitoring *(requires SC-88Pro MIDI OUT connected and rear/panel `MIDI OUT/THRU` switched to `OUT`, which requires a power cycle and disables MIDI THRU)*.
- **Static DAW Bank Exports**: Pre-generated [exports/sc88pro.reabank](exports/sc88pro.reabank) (REAPER) and [exports/sc88pro.midnam](exports/sc88pro.midnam) (Ardour/Mixbus/Pro Tools).

#### Yamaha Reface CS
- **Persistent Interactive Visual Workspace**:
  - **Morphing Oscillator Schematic & 2D Scope Pad**: Block diagram adapts dynamically per `OSC Type` (`Multi-saw`, `Pulse`, `Oscillator Sync`, `Ring Modulation`, `Frequency Modulation`) above a live 2-cycle pre-filter waveform scope embedded in a draggable 2D `Texture × Mod` pad (`Shift` for 4× fine control, right-click MIDI Learn).
  - **18 dB/oct Filter Bode Plot + Coupled Harmonic Ruler**: Aligned `25 Hz .. 18 kHz` log-frequency canvas combining pre/post-filter mode-aware spectral stems (with hollow-diamond foldover markers), shaded **FEG excursion band**, live 18 dB/oct resonant Bode curve with near-self-oscillation highlight, target-anchored `LFO -> Filter` / `LFO -> Pitch` overlays, and direct 2D `Cutoff × Resonance` dragging.
  - **Coupled Dual-Trace `AEG / FEG` Plot & Time Scrubber**: Simultaneous solid `AEG` and dashed `FEG` ADSR curves (`Log`/`Linear` time axis, configurable Hold duration), draggable `A`/`D`/`S`/`R` handles, `LFO -> Amp` sustain modulation band, and a live `scrubber_time_s` cursor coupled directly to the Bode curve and filtered spectrum above.
  - **Inline Performance & FX Graphics**: Animated LFO sine preview strip (with `Audio-Rate` indicator at `>= 20 Hz`), `POLY 8` / `MONO` glide-slope Portamento threshold badge, and polymorphic Effect mini-plot (Distortion transfer curve, Delay impulse train with host BPM subdivision ticks, or swept Phaser/Chorus notch/comb response).
- **Bidirectional Hardware Pull & Live Hardware Sync Mode**: Send Yamaha Dump Requests (`0E 0F 00`) to pull the live CS patch into software, import/export exact 61-byte `.syx` voices, and enable **Live HW Sync** (with activity LED) to automatically turn `MIDI Control = ON` (`00 00 0E = 01`) on the hardware and mirror all 17 front-panel CCs (including exact 5-bucket selectors) directly into the UI and Bode/Osc/Envelope visualizations with decaying highlight rings and strict zero-echo feedback prevention. Also supports one-click Receive Channel (`00 00 01`) configuration.
- **Patch Library & Visual Micro-Glyphs**: Virtualized `.syx` / `.json` browser engineered for 10,000+ file SoundMondo archives with lazy `48×20 px` inline patch micro-glyphs (OSC mode pip, filter silhouette, ADSR silhouette, LFO/FX pips), native OS folder picker + in-app folder navigator, recent folders, starred favorites, live search, `Prev` / `Next` / `Random`, Up/Down arrow stepping, and `Save Patch` / `Pull & Save` (automatically write-protecting SoundMondo download directories).

#### Yamaha Reface DX
- **Persistent Parameter-Space Visualization Workspace** (always visible across both `Overview & Common` and `Operator Editor` tabs):
  - **Annotated Interactive Algorithm Graph**: Colorblind-safe role palette and redundant shape encoding (blue `#3F90DA` rounded-square carriers, amber `#FFA90E` pill modulators, vermilion `#BD1F01` self-feedback loops), level-weighted signal-flow arrows with hover path highlighting, inline 1-cycle feedback micro-waveforms (pure sine, Tomisawa sawtooth, odd-harmonic square) + signed feedback labels, formatted Ratio/Fixed frequencies, direct click-to-select (+ Context Bank unlatch), vertical drag for `Output Level` (`Shift` 4× fine), right-click MIDI Learn + inline `Toggle Operator On/Off`, and a compact 12-algorithm role-colored thumbnail strip.
  - **Overlaid 4-Operator Rate-to-Time Envelope Plot + Time Scrubber**: Plots all 4 operator trajectories simultaneously on a `Log`/`Linear` time axis (`Weighted` or `Normalized` amplitude, adjustable Hold duration, clickable/hover-linked legend chips) with 4 draggable `(R1,L1)..(R4,L4)` breakpoint handles for the active operator and a draggable vertical time scrubber with 4 curve-intersection readouts.
  - **Harmonic / Inharmonic Ratio & Chowning Sideband Ruler**: Algorithm-aware Bessel sideband predictor (`1st-Order` and `Compound` combination tones, hollow-diamond foldover reflections, harmonicity badge, and `At Scrubber` / `Static Level` coupling) with reference pitch selector (including live `Last Note`) and draggable operator pins (integer-snapped Ratio, `Shift+drag` continuous Ratio, `Alt+drag` Detune, Fixed log-Hz drag, right-click MIDI Learn + Ratio/Fixed toggle).
- **Voice Common & Full Operator Editors**: 4-operator compact mix strip with mute/solo toggles, 10-char ASCII voice name, onboard Memory 1–32 Program Change recall, Poly/Mono/Legato, Portamento, Pitch Bend Range, Transpose, LFO, 4-stage Pitch EG, Effect 1 & Effect 2, plus full per-operator `Copy Op -> Op`, Coarse/Fine/Detune, Feedback Level & Saw/Square type, Output/Velocity/KSC/AMS, and 4-stage Rate/Level EG knobs.
- **Live Hardware Sync Mode & Debounced Preset Pull**: Enabling **Live HW Sync** automatically turns `MIDI Control = ON` (`00 00 0E = 01`) on the Reface DX, mirrors `CC 80` Algorithm and Op 1–4 CCs (`85..=90`, `102..=119`) in real time with decaying highlight rings on both controls and visualization cards, and issues a debounced 150 ms Bulk Dump Request (`0E 0F 00`) whenever you step through hardware presets (`Program Change 0..=31`) so menu-only parameters (EG, LFO, Pitch EG, Effects) stay in sync.
- **SoundMondo `.syx` Library Browser & 4×8 Bank Stager**:
  - **Library Tab**: Fast virtualized browser for SoundMondo DX `.syx` archives (supports 241-byte single voices, partial dumps, and multi-voice bank `.syx` files), native OS folder picker + in-app folder browser, favorites, live search, keyboard Up/Down auditioning, and a pinned **4×2 Quick Bank Pad strip** to stage and compare voices while browsing.
  - **Banks (4×8) Tab**: 32 persistent software staging slots (`Bank 1-1` .. `Bank 4-8`) with one-click Edit Buffer audition (`LoadVoice`), `Store`, **`HW`** Program Change recall for instant A/B against your DX's onboard memory, multi-voice `.syx` import/export, and `Save Voice .syx` / `Pull DX & Save`. *(Because Yamaha DX SysEx writes to the live Edit Buffer, press `[STORE]` on the Reface DX front panel to flash an auditioned voice into hardware memory.)*

### Shared Host & Workflow Features

- **Diff-Based Scenes, Undo/Redo, A/B & Dirty Indicators**: 16-slot diff-based Scene snapshots (recallable from the UI strip, incoming MIDI Program Change / CC, or the CLAP `scene_select` automation parameter even when the editor window is closed), bounded 64-step coalesced Undo/Redo (`Ctrl+Z` / `Ctrl+Shift+Z`), A/B comparison (`A/B` + `A->B`), and subtle dirty-parameter markers on modified controls.
- **Sound-Design & Live Performance Ergonomics**: Stuck-note-safe **Follow Part** input channel remapping (with sustain release on part switch), one-click **Audition** (Note / Triad / Drum Hit), immediate 16-channel **Panic** (`CC 123` + `CC 120`), and real-time **DIN MIDI bandwidth telemetry** (`3125 B/s` bar, pending SysEx queue count, and held-voice readout).
- **Paced & Coalescing SysEx Engine**: Immediate channel MIDI (notes, pitch bend, Panic, Audition) flows on a dedicated unthrottled lane with zero head-of-line blocking, while Parameter Change / DT1 SysEx messages coalesce in-place per address during rapid knob drags and pace cleanly by a configurable cooldown (`30 ms` default for SC-88Pro, `20 ms` for Reface CS/DX).
- **MIDI CC Learn, Soft Takeover & Context Bank**: Right-click any control for **Learn MIDI**, **Clear MIDI Mapping**, or **Reset to Default**. Includes software pot pickup (±2 MIDI steps / crossing latch) and a toggleable 8-knob **Context Bank** (default CCs `21..=28` for Launchkey Mini MK3 Custom Pot Mode) that dynamically targets the active tab's key parameters.
- **Patch, SysEx & Setup `.mid` Exports**: Save/load full state, scenes, and MIDI Learn mappings as `.json`; import/export hardware `.syx` dumps; export tempo-paced **Standard MIDI File (`.mid`)** setup bars (configurable BPM / PPQN); and trigger granular hardware syncs (**Sync Full**, **Sync Part**, **Sync EFX**) with an **Auto-Sync on Load** toggle.

## Repository Layout

| Path | Description |
| --- | --- |
| [crates/midi-host-core](crates/midi-host-core) | Pure-Rust host primitives: `OutboundPacket`, dual-lane `OutboundQueue`, Roland/Yamaha 7-bit checksums, `SynthDevice` (with bidirectional pull/ingest hooks), `MidiLearnEngine`, diff Scenes / `StateHistory` / `AbBuffer`, `InputRouter` / `StemGate` / `AuditionScheduler`, `WireTelemetry` / `VoiceActivityTracker`, tempo subdivisions, `.syx` & paced `.mid` SMF export. |
| [crates/midi-host-ui](crates/midi-host-ui) | Pure-`egui` shared theme, synth-agnostic visualization primitives (`viz`: colorblind-safe palette, log-frequency/time axis helpers, grid/painter utilities), host toolbar (Pull from Hardware, Live HW Sync + activity LED, Import `.syx`, Scenes, Undo/Redo, A/B, Follow Part, Audition, Panic, Sync scopes, Setup `.mid` export, DIN telemetry strip), and MIDI-learnable knobs, faders, sliders, combos, and toggles with hardware-touch highlight rings shared identically by standalone and CLAP targets. |
| [crates/midi-host-standalone](crates/midi-host-standalone) | Generic `eframe` + `midir` standalone runner with separate Synth Hardware In/Out and Controller MIDI In ports, desktop `app_id` & window icons, manual BPM control, and optional Unix (ALSA / CoreMIDI) virtual MIDI input port. |
| [crates/midi-host-clap](crates/midi-host-clap) | Reusable CLAP-only plugin shell built on `nice-plug`, `nice-plug-egui`, and lock-free `rtrb` SPSC ring buffers (`macro_1..macro_8` + `scene_select` automation, direct read-only `midir` `HW Sync Port` monitor + zero-echo `Host Track In` fallback, bidirectional `NoteEvent::MidiSysEx` ingestion without feedback loops, closed-GUI scene worker, transport tempo, telemetry, and `state_json` persistence). |
| [crates/dev-sc88pro](crates/dev-sc88pro) | Roland SC-88Pro GS `DT1`/`RQ1` protocol driver, embedded Appendix JSON tables, backward-compatible state model, pure parameter-space Bode/delay/topology math (`sc88pro_viz`), golden-byte & ingestion tests, and `egui` visualizations & UI. |
| [crates/dev-reface](crates/dev-reface) | Shared Yamaha `F0 43` SysEx codec (`yamaha.rs`), Yamaha Reface CS & Reface DX drivers, embedded Data List JSON tables, SoundMondo `.syx` library browser + DX 4×8 bank stager, golden-byte tests, and `egui` UIs. |
| [crates/sc88pro-standalone](crates/sc88pro-standalone) | Standalone SC-88Pro desktop binary (`soundeasel-sc88pro`) plus CLI `smoke_test`. |
| [crates/sc88pro-clap](crates/sc88pro-clap) | Thin CLAP-only `cdylib` target exporting `SoundEasel: Roland SC-88Pro` (`com.soundeasel.sc88pro`). |
| [crates/reface-cs-standalone](crates/reface-cs-standalone) | Standalone Reface CS desktop binary (`soundeasel-reface-cs`) plus CLI `reface-cs-smoke-test`. |
| [crates/reface-cs-clap](crates/reface-cs-clap) | Thin CLAP-only `cdylib` target exporting `SoundEasel — Yamaha Reface CS` (`com.soundeasel.reface-cs`). |
| [crates/reface-dx-standalone](crates/reface-dx-standalone) | Standalone Reface DX desktop binary (`soundeasel-reface-dx`) plus CLI `reface-dx-smoke-test`. |
| [crates/reface-dx-clap](crates/reface-dx-clap) | Thin CLAP-only `cdylib` target exporting `SoundEasel — Yamaha Reface DX` (`com.soundeasel.reface-dx`). |
| [xtask](xtask) | Bundler CLI wrapping `nice-plug-xtask` (`cargo xtask bundle <crate> --release`, configured via [bundler.toml](bundler.toml)). |
| [data](data) | Version-controlled JSON tables for SC-88Pro (`data/sc88pro/`) and Reface CS/DX (`data/reface/`). |
| [packaging/linux](packaging/linux) | Validated Freedesktop `.desktop` launchers and scalable SVG application icons for all three standalone apps. |
| [exports](exports) | Pre-generated static DAW bank definition files (`sc88pro.reabank` for REAPER, `sc88pro.midnam` for Ardour/Mixbus/Pro Tools). |
| [scripts](scripts) | Manual extraction & validation scripts (`extract_sc88pro_manual.py`, `validate_sc88pro_data.py`, `extract_reface_manual.py`, `validate_reface_data.py`, `export_bank_files.py`) and Debian packager (`package_deb.sh`). |

## Quick Start

### Option 1: Pre-built Release Binaries

Download the release asset for your platform from the GitHub Releases page:

- **Linux (Debian / Ubuntu `.deb` package — Recommended)**:
  Installs all three standalone desktop apps into `/usr/bin/` with `.desktop` application menu launchers & icons, system-wide CLAP plugins into `/usr/lib/clap/`, and DAW bank files into `/usr/share/soundeasel/exports/`:
  ```bash
  sudo apt install ./soundeasel_*_amd64.deb
  ```
- **Portable Archives (`.tar.gz` / `.zip` for Linux, macOS Apple Silicon, Windows)**:
  Each archive contains all three CLAP plugins (`soundeasel-sc88pro.clap`, `soundeasel-reface-cs.clap`, `soundeasel-reface-dx.clap`), all three standalone desktop binaries, and `exports/`.

  Install the CLAP plugins into your system's CLAP directory:
  - **Linux**: `~/.clap/` (or `/usr/lib/clap/` when installed via `.deb`)
  - **macOS (Apple Silicon)**: `~/Library/Audio/Plug-Ins/CLAP/`
  - **Windows**: `C:\Program Files\Common Files\CLAP\`

> [!NOTE]
> macOS release builds are currently unsigned. If Gatekeeper prevents your DAW from loading the plugins, remove the quarantine attribute with `xattr -dr com.apple.quarantine ~/Library/Audio/Plug-Ins/CLAP/soundeasel-*.clap`.

### Option 2: Build from Source

Requires a recent Rust toolchain (`rustup` / `cargo`). On Linux (Ubuntu/Debian), install the ALSA and X11/OpenGL development headers first:

```bash
sudo apt-get install libasound2-dev pkg-config libgl1-mesa-dev libx11-dev libxcb1-dev libxkbcommon-dev
```

Run any standalone application directly:

```bash
cargo run --release -p sc88pro-standalone --bin soundeasel-sc88pro
cargo run --release -p reface-cs-standalone --bin soundeasel-reface-cs
cargo run --release -p reface-dx-standalone --bin soundeasel-reface-dx
```

Install all three standalone desktop apps + `.desktop` launchers + icons for your user (`~/.local/`), install all three CLAP plugins into `~/.clap/`, or build a local `.deb` package:

```bash
make install-desktop   # Installs standalone apps + launchers + icons into ~/.local/
make install-clap      # Bundles & symlinks all 3 CLAP plugins into ~/.clap/
make package-deb       # Builds dist/soundeasel_<version>_<arch>.deb
```

## How to Use It

### Using the CLAP Plugins in REAPER (or Another CLAP Host)

1. Install the `.clap` bundles into your CLAP folder (or via the `.deb` package) and rescan plugins in your DAW.
2. Insert **SoundEasel: Roland SC-88Pro**, **SoundEasel — Yamaha Reface CS**, or **SoundEasel — Yamaha Reface DX** on a MIDI track.
3. Route the track's **MIDI Hardware Output** to the MIDI port connected to your synthesizer (make sure SysEx output is enabled on that MIDI device in your DAW preferences).
4. For **SC-88Pro / Reface CS / DX bidirectional pull, `.syx` archiving, and Live Hardware Sync**, either select your synth's MIDI/USB-MIDI input port directly in the plugin toolbar's **HW Sync Port** dropdown (recommended in REAPER — opens a read-only `midir` monitor outside REAPER's track MIDI bus to eliminate feedback loops and stay ready for SysEx pulls) and enable **Live HW Sync** (if desired), or leave **HW Sync Port** on **Host Track In (fallback)** and route your synth's MIDI input into the track (recognized hardware CCs, PCs, and SysEx are ingested and consumed with zero echo). *(For SC-88Pro pulls/sync, connect its MIDI OUT port and set the hardware `MIDI OUT/THRU` switch to `OUT` + power cycle.)*
5. Incoming track notes, pitch bend, sustain (`CC#64`), and unmapped CCs pass straight through, while UI edits, **Macro 1–8** / **Scene Select** automation lanes, and learned CCs emit coalesced/paced MIDI and SysEx directly onto the track's MIDI output.
6. Saving your DAW project stores the full synth state, 16 scenes, and MIDI Learn bindings inside the project; reopening automatically queues a paced hardware sync when **Auto-Sync on Load** is enabled.

### Using the Standalone Apps

1. Launch any SoundEasel app (from your desktop application menu or via `soundeasel-sc88pro`, `soundeasel-reface-cs`, `soundeasel-reface-dx`) and select your synth under **Synth Out** and **Synth In** (for **Pull from Hardware**, SC-88Pro **Pull / Backup** `.syx` archiving, and **Live HW Sync**). Toggle **Live HW Sync** in the toolbar to mirror incoming physical controls into the UI in real time (automatically enabling `MIDI Control = ON` on Reface CS/DX; on SC-88Pro, connect MIDI OUT and set `MIDI OUT/THRU` to `OUT` + power cycle).
2. Optionally select a separate MIDI keyboard/controller under **Ctrl In** for MIDI CC Learn, Context Bank, and MIDI Scene Trigger control.
3. On Linux/macOS, enable the virtual MIDI input toggle to expose an ALSA/CoreMIDI virtual MIDI input port so REAPER, Renoise, or another sequencer can send notes through the standalone editor for clean note + SysEx merging onto a single hardware port.
4. On Reface CS/DX, open the left **Library / Banks** sidebar to browse SoundMondo or custom `.syx` folders (click **Open...** for a native OS folder picker, star favorites, use Up/Down arrows to audition patches, and on Reface DX stage voices across Banks 1–4).

### MIDI Learn, Soft Takeover & Context Bank

- **Right-click** any knob, fader, slider, combo box, or toggle to **Learn MIDI**, **Clear MIDI Mapping**, or **Reset to Default** (double-click knobs/faders to reset, hold `Shift` while dragging for fine control).
- While armed, turn any hardware CC knob to bind it, or press `Esc` to cancel.
- **Soft takeover**: When switching parts, operators, EFX algorithms, or tabs, bound encoders unlatch (`◦` badge) and ignore incoming moves until the physical knob crosses or comes within ±2 steps of the parameter's current value.
- **Launchkey CC 21–28 Bank**: Toggle in the toolbar to dynamically map CCs `21..=28` (and DAW automation lanes `Macro 1..8` in CLAP mode) to the active tab's 8-parameter Context Bank. Explicit per-parameter learned bindings always take precedence over Context Bank slots.

### Hardware Smoke Tests (CLI)

To test basic MIDI/SysEx connectivity without launching the GUI:

```bash
# Roland SC-88Pro
cargo run -p sc88pro-standalone --bin smoke_test -- --list
cargo run -p sc88pro-standalone --bin smoke_test -- --dry-run

# Yamaha Reface CS
cargo run -p reface-cs-standalone --bin reface-cs-smoke-test -- --list
cargo run -p reface-cs-standalone --bin reface-cs-smoke-test -- --dry-run

# Yamaha Reface DX
cargo run -p reface-dx-standalone --bin reface-dx-smoke-test -- --list
cargo run -p reface-dx-standalone --bin reface-dx-smoke-test -- --dry-run
```

## Development & Verification

Run the Python data/bank validators, `.desktop` validator, and full Rust test suite (including golden-byte protocol tests, real-time CLAP queue/learn/scene/ingestion tests, and headless `egui` layout/interaction checks across SC-88Pro, Reface CS, and Reface DX):

```bash
python3 scripts/validate_sc88pro_data.py
python3 scripts/validate_reface_data.py
python3 scripts/export_bank_files.py --check
desktop-file-validate packaging/linux/applications/*.desktop
RUSTFLAGS="-D warnings" cargo test --workspace --all-targets
```

## License

Dual-licensed under `MIT OR Apache-2.0` (see workspace [Cargo.toml](Cargo.toml)). Roland, Sound Canvas, SC-88Pro, and BOSS are trademarks of Roland Corporation; Yamaha and Reface are trademarks of Yamaha Corporation. This project is an independent, unofficial controller with no affiliation with Roland or Yamaha.
