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

### Yamaha Reface DX — Pitch-Aligned FM Signal Tree, Chowning Spectrum & 4-Op Envelopes

![SoundEasel Yamaha Reface DX Editor](assets/screenshots/reface-dx.png)

### Yamaha Reface CS — Morphing Oscillator Scope, 18 dB/oct Filter Bode & Coupled AEG/FEG

![SoundEasel Yamaha Reface CS Editor](assets/screenshots/reface-cs.png)

## What It Does

`SoundEasel` decouples hardware synthesizer protocol logic and `egui` interfaces from the host transport so a single synth driver compiles into both a standalone desktop application and a DAW-hosted CLAP plugin.

### Supported Synthesizers

#### Roland SC-88Pro
- **Multitimbral Signal-Flow & EFX Topology Graph**: Collapsible overview strip (visible by default on Mixer/Global FX tabs, collapsed by default on the EFX tab) showing `Direct` vs. `To EFX` part routing with directly clickable `P01..P16` routing chips, live `Single` / `Dual Serial` / `Dual Parallel` EFX topologies, Global Reverb/Chorus (plus Chorus→Reverb and Chorus→Delay cross-sends) / Delay sends, `2B EQ`, and `OUT1` / dry `OUT2` lanes (`40 4x 21`) with hover path highlighting and click-to-tab navigation.
- **32-Part Mixer, 2D Stereo Mix Stage & Double Module Mode (`00 00 7F`)**: Toggleable **2D Mix Stage** (`Pan × Wet Send` with `Reverb`/`Chorus`/`Delay`/`Max Wet` Y-axis, radius scaled by `Level`, diamond drum markers, `Shift` fine precision, `Alt+drag`/scroll-wheel `Level`, and right-click MIDI Learn) paired with the Mixer grid (`Group A 1-16` + `Group B 17-32` across `Port A` and `Port B` in MODE-2, explicit `Rnd` Pan toggle, `EQ` bypass, `Out 1/2/2L/2R`, EFX assign, and stuck-note-safe `StemGate` Mute/Solo; hardware-bypassed Global/Part EQ & Output Assign controls automatically disable in MODE-2).
- **3-Pane Tone & Drum Browser**: Browse all 1,117 unique preset tones (1,610 selectable entries) across **SC-88Pro**, **SC-88**, and **SC-55** maps, one-click `55 | 88 | Pro` cross-map audition switching, favorite stars & custom tag filters (persisted via local sidecar JSON), plus all 42 preset drum sets, User Instrument recall (`CC 0 = 64/65`), one-click tone/drum previews, and cross-family fuzzy search.
- **Part Synth, 6×11 Modulation Matrix Heatmap, Microtuning, Multi-Kit Drum Editor & Performance Splits**: Centered bipolar delta bars for GS TVF/TVA offsets; interactive **6×11 Mod Matrix Heatmap** (`Mod`, `Bend`, `CAf`, `PAf`, `CC1`, `CC2` × 11 destinations + configurable `CC1`/`CC2` numbers); **Scale Tuning** (`40 1x 40`, 12-note `-64..=+63c` bar chart, built-in temperaments + root transposition, Scala `.scl` importer); sparse per-note **Drum Editor** (`Normal | Drum 1 | Drum 2` per part + all `41 m1..m9 rr` note overrides and Output Assign); and **Performance** view (16-part split/layer grid, 64-voice reserve bar `40 01 10`, MIDI `Rx.` filter matrix, and 2–4 part **Super-Part** unison/detune builder).
- **Global System Controls, Reverb/Chorus Deep Editors, Delay Impulse & 2-Band EQ Bode**: Edit 4-nibble `Master Tune` (`40 00 00`), `Master Volume`, `Master Key-Shift`, `Master Pan`, 16-char `GS Patch Name` (`40 01 00`) with optional scene-recall LCD sync, full Reverb (`40 01 30..37`) & Chorus (`40 01 38..40`) parameters, interactive **Global 2-Band EQ Bode Plot** (`200/400 Hz`, `3/6 kHz`), and **Global 3-Tap Stereo Delay Impulse Plot** with host BPM subdivision presets.
- **64-Algorithm Insertion Effect (EFX) Pedalboard**: Data-driven hardware-style faceplates for all 64 SC-88Pro EFX algorithms styled after BOSS compact-pedal colors in locked hardware DSP chain order with clean horizontal patch cables and parallel split/merge rails, hardware-bypass-only status LEDs, stage-major/row-major Launchkey `B1–B8` Context Bank ordering, EFX Control Source/Depth 1 & 2 routing, plus co-located **EFX Bode** and **EFX Delay** impulse plots rendered inside their EQ/Filter/Delay stage cards.
- **System Tools, Resets, 128 Preset Patches, User Memory & LCD Frame Draw (`45h`)**: Explicit `GS Reset`, `GM System On`, `SC-88`/`SC-55`/`CM-64` map resets; searchable **128 Preset Patches** loader; section **Copy/Swap/Init & Bounded Randomizer** with lock checkboxes; **User Memory** authoring (256 User Instruments, 2 User Drum Sets, 64 User Effects, 16 User Patches); and **Hardware LCD (`45h`)** 32-char ASCII text + 16×16 clickable dot-matrix bitmap editor.
- **Roland GS `DT1`/`RQ1` Hardware Sync & Scoped `.syx` Archiving**: Send active-session `RQ1` (`11h`) requests or bulk `0C 00 00` archive pulls, ingest multi-byte GS `DT1` (`12h`) packets and channel CCs/Program Changes with strict zero-echo prevention, track live incoming `DT1` progress with one-click `Save Archive .syx`, and use **Live HW Sync** / direct CLAP `midir` **HW Sync Port** monitoring *(requires SC-88Pro MIDI OUT connected and rear/panel `MIDI OUT/THRU` switched to `OUT`, which requires a power cycle and disables MIDI THRU)*.
- **Static DAW Bank Exports**: Pre-generated [exports/sc88pro.reabank](exports/sc88pro.reabank) (REAPER) and [exports/sc88pro.midnam](exports/sc88pro.midnam) (Ardour/Mixbus/Pro Tools).

#### Yamaha Reface CS
- **Persistent Interactive Visual Workspace**:
  - **Morphing Oscillator Schematic & 2D Scope Pad**: Block diagram adapts dynamically per `OSC Type` (`Multi-saw`, `Pulse`, `Oscillator Sync`, `Ring Modulation`, `Frequency Modulation`) above a live 2-cycle pre-filter waveform scope embedded in a draggable 2D `Texture × Mod` pad with high-contrast axis corner pills (`Shift` for 4× fine control, right-click MIDI Learn).
  - **18 dB/oct Filter Bode Plot + Coupled Harmonic Ruler**: Aligned `25 Hz .. 18 kHz` log-frequency canvas with `Ratio (×f0) | Hz` X-axis toggle and secondary `Hz` reference ticks, combining pre/post-filter mode-aware spectral stems (with hollow-diamond foldover markers), shaded **FEG excursion band**, live 18 dB/oct resonant Bode curve with `Res:` readout and near-self-oscillation highlight, target-anchored `LFO -> Filter` / `LFO -> Pitch` overlays, and direct 2D `Cutoff × Resonance` dragging.
  - **Coupled Dual-Trace `AEG / FEG` Plot & Time Scrubber**: Simultaneous solid `AEG` and dashed `FEG` ADSR curves (`Log`/`Linear` time axis, configurable Hold duration), explicit percentage `AEG/FEG` balance formatting, draggable `A`/`D`/`S`/`R` handles, `LFO -> Amp` sustain modulation band, dedicated top time-axis strip, and a live `scrubber_time_s` cursor coupled directly to the Bode curve and filtered spectrum above.
  - **Inline Performance & FX Graphics**: Animated LFO sine preview strip (with `Audio-Rate` indicator at `>= 20 Hz`), `POLY 8` / `MONO` glide-slope Portamento threshold badge, and polymorphic Effect mini-plot (Distortion transfer curve, Delay impulse train with host BPM subdivision ticks plus clickable `1/16 | 1/8 | 1/8D | 1/4` tempo-snap chips, or swept Phaser/Chorus notch/comb response).
- **Bidirectional Hardware Pull & Live Hardware Sync Mode**: Send Yamaha Dump Requests (`0E 0F 00`) to pull the live CS patch into software, import/export exact 61-byte `.syx` voices, and enable **Live HW Sync** (with activity LED) to automatically turn `MIDI Control = ON` (`00 00 0E = 01`) on the hardware and mirror all 17 front-panel CCs (including exact 5-bucket selectors) directly into the UI and Bode/Osc/Envelope visualizations with decaying highlight rings and strict zero-echo feedback prevention. Also supports a unified **MIDI Ch** dropdown paired with **Set Rx Ch** (`00 00 01`).
- **Patch Library & Visual Micro-Glyphs**: Virtualized `.syx` / `.json` browser engineered for 10,000+ file SoundMondo archives with left-aligned patch titles, right-aligned muted SoundMondo IDs, **Hide unnamed** filter, lazy `48×20 px` inline patch micro-glyphs (OSC mode pip, filter silhouette, ADSR silhouette, LFO/FX pips), native OS folder picker + in-app folder navigator, recent folders, starred favorites, live search, `Prev` / `Next` / `Random`, Up/Down arrow stepping, and `Save Patch` / `Pull & Save` (automatically write-protecting SoundMondo download directories).

#### Yamaha Reface DX
- **`FM Workspace` Single-Screen Visualizer & Direct Manipulation**:
  - **Unified Pitch-Aligned Signal Tree & Interactive Chowning Spectrum**: Topological DAG (`Depth 0` carriers to `M3` modulators) aligned directly on a shared `0.5×..32×` log-frequency axis above upward-growing analytical Bessel/Chowning sidebands (`1st-Order` or `Compound` combination tones, `-48 dB` floor or linear scale, hollow-diamond foldover markers, harmonicity badge, and calm idle progressive disclosure). Uses Petroff-10 operator identity colors (`OP1` Blue, `OP2` Amber, `OP3` Cyan, `OP4` Violet), vector shape role encoding (Carrier square vs. Modulator capsule), backward dead-branch reachability dimming, distinct `+SAW` (`#BD1F01`) vs. `-SQ` (`#832DB6`) feedback pills with inline 1-cycle scopes, velocity & key level/rate scaling coupling, algorithm hover-preview + `Shift+Click` role-safe switching, and drag-to-swap / `Alt+drag`-copy operator isolation pills. Drag nodes (`X` ratio with `Int | Harm | Free` snap, `Ctrl` subtree `C:M` lock, `Alt` detune, `Shift` fine; `Y` output level; wheel bipolar feedback; double-click mute; right-click Quick-Pick & MIDI Learn) or pull spectrum stems directly to edit driver ratio and level.
  - **Overlaid 4-Op Rate-to-Time Envelopes & Live Auto-Scrub**: Plots all 4 scaling-coupled operator envelopes (`Log`/`Lin` time, `Wtd`/`Norm` height, adjustable Hold, non-zero `L4` baseline indicator, clickable legend chips) with 4 draggable `(R1,L1)..(R4,L4)` breakpoint handles, top time-axis scrubber, live MIDI/Audition **Follow** pitch/velocity + animated auto-scrub sweep, atomic **`Archetype`** (`Pluck`/`Organ`/`Pad`/`Brass`/`Click`) and **`Copy EG ->`** presets, and toggleable/momentary (`D`) **A/B Diff** ghost overlays across both Signal Tree and Envelopes.
  - **Relative Macros, Selected Operator Inspector & Keyboard Shortcuts**: Spring-return **`Mod Scale`** and **`EG Time`** proportional macro sliders, a synced Compact Operator Inspector (`OP Enable`, Ratio/Fixed, `Coarse`/`Fine`/`Detune`, `Feedback`, `Vel Sens`, `KSC-R`, `AMD`, Key Level Scaling, `PMD`/`PEG`), and workspace shortcuts (`1..4` select op, `Shift+1..4` isolate, `0`/`Esc` clear, `M` mute, `D` peek A/B diff, `Space` audition).
- **Voice Common & Full Operator Editors (`Voice Common & FX`)**: 10-char ASCII voice name, unified **MIDI Ch** selector + **Set Rx Ch** (`00 00 01`), onboard Memory 1–32 Program Change recall, Poly/Mono-Full/Mono-Legato, Portamento, Pitch Bend Range, Transpose, LFO, interactive 4-stage Pitch EG, Effect 1 & Effect 2 (with BPM delay subdivision readouts), plus full per-operator `Copy OP -> OP` and numeric 4-stage Rate/Level EG knobs.
- **Live Hardware Sync Mode & Debounced Preset Pull**: Enabling **Live HW Sync** automatically turns `MIDI Control = ON` (`00 00 0E = 01`) on the Reface DX, mirrors `CC 80` Algorithm and Op 1–4 CCs (`85..=90`, `102..=119`) in real time with decaying highlight rings on both controls and visualization cards, and issues a debounced 150 ms Bulk Dump Request (`0E 0F 00`) whenever you step through hardware presets (`Program Change 0..=31`) so menu-only parameters (EG, LFO, Pitch EG, Effects) stay in sync.
- **SoundMondo `.syx` Library Browser & 4×8 Bank Stager**:
  - **Library Tab**: Fast virtualized browser for SoundMondo DX `.syx` archives (supports 241-byte single voices, partial dumps, and multi-voice bank `.syx` files) with left-aligned patch titles, right-aligned muted SoundMondo IDs, **Hide unnamed** filter, native OS folder picker + in-app folder browser, favorites, live search, and keyboard Up/Down auditioning.
  - **Banks (4×8) Tab**: 32 persistent software staging slots (`Bank 1-1` .. `Bank 4-8`) with one-click Edit Buffer audition (`LoadVoice`), `Store`, **`HW`** Program Change recall for instant A/B against your DX's onboard memory, multi-voice `.syx` import/export, and `Save Voice .syx` / `Pull DX & Save`. *(Because Yamaha DX SysEx writes to the live Edit Buffer, press `[STORE]` on the Reface DX front panel to flash an auditioned voice into hardware memory.)*

### Shared Host & Workflow Features

- **Compact 2-Row Host Toolbar & Capability Gating**: Organized into two tight rows featuring unified `File` (Patch, `.syx`, `.mid` Setup) and `Settings` (`Auto-Sync on Load`, `CC 21-28 Bank`, `SysEx Pace`, `.mid Export PPQN`) menus, a single active BPM control/badge in the header, and device capability gating (`Follow Part`, `Sync Part`, and `Sync EFX` only appear on multitimbral / EFX-capable synths; Reface CS/DX display a single `Sync` button).
- **Diff-Based Scenes, Undo/Redo, A/B & Dirty Indicators**: 16-slot diff-based Scene snapshots (recallable from the UI strip, incoming MIDI Program Change / CC, or the CLAP `scene_select` automation parameter even when the editor window is closed), bounded 64-step coalesced Undo/Redo (`Ctrl+Z` / `Ctrl+Shift+Z`), A/B comparison (`A/B` + `A->B`), and subtle dirty-parameter markers on modified controls.
- **Sound-Design & Live Performance Ergonomics**: Stuck-note-safe **Follow Part** input channel remapping (SC-88Pro, with sustain release on part switch), one-click **Audition** (Note / Triad / Drum Hit), immediate 16-channel **Panic** (`CC 123` + `CC 120`), and real-time **DIN MIDI bandwidth telemetry** (`3125 B/s` bar, pending SysEx queue count, and held-voice readout).
- **Paced & Coalescing SysEx Engine**: Immediate channel MIDI (notes, pitch bend, Panic, Audition) flows on a dedicated unthrottled lane with zero head-of-line blocking, while Parameter Change / DT1 SysEx messages coalesce in-place per address during rapid knob drags and pace cleanly by a configurable cooldown (`30 ms` default for SC-88Pro, `20 ms` for Reface CS/DX).
- **MIDI CC Learn, Soft Takeover & Context Bank**: Right-click any control for **Learn MIDI**, **Clear MIDI Mapping**, or **Reset to Default**. Includes software pot pickup (±2 MIDI steps / crossing latch) and a toggleable 8-knob **Context Bank** (in **Settings**, default CCs `21..=28` for Launchkey Mini MK3 Custom Pot Mode) that dynamically targets the active tab's key parameters left-to-right.
- **Tempo-Synced Software Modulators (CC LFO & 16-Step Sequencer)**: 4 reusable modulation lanes in the collapsible **Modulators** drawer with LFO waveforms (`Sine`, `Triangle`, `SawUp`, `SawDown`, `Square`, `S&H`), 16-step sequencer with slew, free-Hz or DAW-beat-synced rates, optional note retrigger, quick-bind presets, 7-bit CC deduplication, zero-allocation audio-thread stepping, and DIN wire-saturation backpressure.
- **Patch, SysEx & `.mid` Setup Import/Export**: Save/load full state, scenes, modulators, and MIDI Learn mappings as `.json` via the **File** menu; import/export hardware `.syx` dumps; import song header setups directly from multi-track `.mid` files (`Import .mid Setup`, optionally stopping at the first Note On); export tempo-paced **Standard MIDI File (`.mid`)** setup bars using the header BPM; and trigger hardware syncs (**Sync** / **Sync Full**, **Sync Part**, **Sync EFX**) with an **Auto-Sync on Load** toggle.

## Repository Layout

| Path | Description |
| --- | --- |
| [crates/midi-host-core](crates/midi-host-core) | Pure-Rust host primitives: `OutboundPacket`, dual-lane `OutboundQueue`, Roland/Yamaha 7-bit checksums, `SynthDevice` (with bidirectional pull/ingest hooks), `MidiLearnEngine`, diff Scenes / `StateHistory` / `AbBuffer`, `InputRouter` / `StemGate` / `AuditionScheduler`, `WireTelemetry` / `VoiceActivityTracker` / `LiveNoteTelemetry`, tempo subdivisions, software CC modulators, `.syx`, `.mid` setup import & paced `.mid` SMF export. |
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

1. Launch any SoundEasel app (from your desktop application menu or via `soundeasel-sc88pro`, `soundeasel-reface-cs`, `soundeasel-reface-dx`) and select your synth under **Synth Out** (plus optional **Port B Out** when SC-88Pro Double Module Mode is active) and **Synth In** (for **Pull from Hardware**, SC-88Pro **Pull / Backup** `.syx` archiving, and **Live HW Sync**). Toggle **Live HW Sync** in the toolbar to mirror incoming physical controls into the UI in real time (automatically enabling `MIDI Control = ON` on Reface CS/DX; on SC-88Pro, connect MIDI OUT and set `MIDI OUT/THRU` to `OUT` + power cycle).
2. Optionally select a separate MIDI keyboard/controller under **Ctrl In** for MIDI CC Learn, Context Bank, and MIDI Scene Trigger control.
3. On Linux/macOS, enable the virtual MIDI input toggle to expose an ALSA/CoreMIDI virtual MIDI input port so REAPER, Renoise, or another sequencer can send notes through the standalone editor for clean note + SysEx merging onto a single hardware port.
4. On Reface CS/DX, open the left **Library / Banks** sidebar to browse SoundMondo or custom `.syx` folders (click **Open...** for a native OS folder picker, star favorites, use Up/Down arrows to audition patches, and on Reface DX stage voices across Banks 1–4).

### MIDI Learn, Soft Takeover & Context Bank

- **Right-click** any knob, fader, slider, combo box, or toggle to **Learn MIDI**, **Clear MIDI Mapping**, or **Reset to Default** (double-click knobs/faders to reset, hold `Shift` while dragging for fine control).
- While armed, turn any hardware CC knob to bind it, or press `Esc` to cancel.
- **Soft takeover**: When switching parts, operators, EFX algorithms, or tabs, bound encoders unlatch (`◦` badge) and ignore incoming moves until the physical knob crosses or comes within ±2 steps of the parameter's current value.
- **Launchkey CC 21–28 Bank**: Toggle in the toolbar **Settings** menu to dynamically map CCs `21..=28` (and DAW automation lanes `Macro 1..8` in CLAP mode) to the active tab's 8-parameter Context Bank. Explicit per-parameter learned bindings always take precedence over Context Bank slots.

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
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
cargo xtask bundle sc88pro-clap --release
cargo xtask bundle reface-cs-clap --release
cargo xtask bundle reface-dx-clap --release
```

## License

Dual-licensed under `MIT OR Apache-2.0` (see workspace [Cargo.toml](Cargo.toml)). Roland, Sound Canvas, SC-88Pro, and BOSS are trademarks of Roland Corporation; Yamaha and Reface are trademarks of Yamaha Corporation. This project is an independent, unofficial controller with no affiliation with Roland or Yamaha.
