//! Bidirectional hardware MIDI smoke test for the Yamaha Reface CS using `midir`.
//!
//! Sends a Dump Request (`0E 0F 00`), decodes and prints the live hardware patch,
//! nudges Filter Cutoff via Parameter Change (`30 00 09`), and restores the captured patch.
//!
//! Usage:
//!   cargo run -p reface-cs-standalone --bin reface-cs-smoke-test -- --list
//!   cargo run -p reface-cs-standalone --bin reface-cs-smoke-test -- --dry-run
//!   cargo run -p reface-cs-standalone --bin reface-cs-smoke-test -- --port "reface CS"

use std::env;
use std::error::Error;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use dev_reface::{cs_catalog, RefaceCs, RefaceCsCmd, RefaceCsParamId, RefaceCsState};
use midi_host_core::{
    export_device_sync_syx, split_syx_frames, OutboundPacket, OutboundQueue, SynthDevice,
};
use midir::{MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};

struct Args {
    list_only: bool,
    dry_run: bool,
    out_selector: Option<String>,
    in_selector: Option<String>,
    device_id: u8,
    cooldown_ms: u32,
    timeout_ms: u64,
}

fn parse_args() -> Result<Args, Box<dyn Error>> {
    let mut args = Args {
        list_only: false,
        dry_run: false,
        out_selector: None,
        in_selector: None,
        device_id: 0,
        cooldown_ms: RefaceCs.default_sysex_cooldown_ms(),
        timeout_ms: 2000,
    };

    let mut it = env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--list" | "-l" => args.list_only = true,
            "--dry-run" => args.dry_run = true,
            "--port" | "-p" => {
                let val = it
                    .next()
                    .ok_or("--port requires an index or name substring")?;
                args.out_selector = Some(val.clone());
                args.in_selector = Some(val);
            }
            "--out" => {
                args.out_selector = Some(it.next().ok_or("--out requires a port selector")?);
            }
            "--in" => {
                args.in_selector = Some(it.next().ok_or("--in requires a port selector")?);
            }
            "--device-id" => {
                args.device_id = it
                    .next()
                    .ok_or("--device-id requires 0..15")?
                    .parse::<u8>()?
                    & 0x0F;
            }
            "--cooldown-ms" => {
                args.cooldown_ms = it
                    .next()
                    .ok_or("--cooldown-ms requires an integer")?
                    .parse()?;
            }
            "--timeout-ms" => {
                args.timeout_ms = it
                    .next()
                    .ok_or("--timeout-ms requires an integer")?
                    .parse()?;
            }
            "--help" | "-h" => {
                println!(
                    "Yamaha Reface CS bidirectional MIDI smoke test\n\n\
                     Options:\n  \
                       --list, -l            List available MIDI In/Out ports and exit\n  \
                       --port, -p <SEL>      Select matching MIDI In & Out port by index or substring\n  \
                       --out <SEL>           Select MIDI Out port specifically\n  \
                       --in <SEL>            Select MIDI In port specifically\n  \
                       --device-id <0..15>   Yamaha Device ID (default: 0)\n  \
                       --cooldown-ms <MS>    SysEx pacing cooldown in ms (default: 20)\n  \
                       --timeout-ms <MS>     Timeout waiting for Bulk Dump reply (default: 2000)\n  \
                       --dry-run             Simulate dump reply and print encoded packets without hardware"
                );
                std::process::exit(0);
            }
            other => return Err(format!("Unknown argument: {other}").into()),
        }
    }
    Ok(args)
}

fn format_hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn pick_port<T, F>(
    ports: &[T],
    name_fn: F,
    selector: &Option<String>,
    default_needle: &str,
) -> Result<usize, Box<dyn Error>>
where
    F: Fn(&T) -> Option<String>,
{
    if ports.is_empty() {
        return Err("No MIDI ports found (pass --dry-run to test without hardware)".into());
    }
    match selector {
        Some(sel) => {
            if let Ok(idx) = sel.parse::<usize>() {
                if idx < ports.len() {
                    return Ok(idx);
                }
                return Err(format!("Port index {idx} out of range (0..{})", ports.len()).into());
            }
            let needle = sel.to_lowercase();
            ports
                .iter()
                .enumerate()
                .find_map(|(i, p)| {
                    name_fn(p)
                        .filter(|n| n.to_lowercase().contains(&needle))
                        .map(|_| i)
                })
                .ok_or_else(|| format!("No MIDI port matching {sel:?}").into())
        }
        None => {
            let needle = default_needle.to_lowercase();
            Ok(ports
                .iter()
                .enumerate()
                .find_map(|(i, p)| {
                    name_fn(p)
                        .filter(|n| n.to_lowercase().contains(&needle))
                        .map(|_| i)
                })
                .unwrap_or(0))
        }
    }
}

fn drain_paced(
    queue: &mut OutboundQueue,
    conn: Option<&mut MidiOutputConnection>,
    start: Instant,
    dry_run: bool,
) -> Result<usize, Box<dyn Error>> {
    let mut conn = conn;
    let mut sent = 0usize;
    while !queue.is_empty() {
        let mut batch: Vec<OutboundPacket> = Vec::new();
        queue.drain_ready(|pkt| batch.push(pkt));
        for pkt in batch {
            let ms = start.elapsed().as_millis();
            println!("[{ms:5} ms] TX {}", format_hex(pkt.as_slice()));
            if let Some(c) = conn.as_deref_mut() {
                c.send(pkt.as_slice())?;
            }
            sent += 1;
        }
        if let Some(wait_ms) = queue.next_ready_in_ms() {
            if wait_ms > 0 {
                if !dry_run {
                    thread::sleep(Duration::from_millis(u64::from(wait_ms)));
                }
                queue.advance_ms(wait_ms);
            }
        }
    }
    Ok(sent)
}

fn print_cs_patch(state: &RefaceCsState) {
    let cat = cs_catalog();
    let osc_idx = state.param(RefaceCsParamId::OscType);
    let osc_name = cat
        .osc_type_labels
        .get(&osc_idx.to_string())
        .map_or("Unknown", |m| m.name.as_str());
    let fx_idx = state.param(RefaceCsParamId::EffectType);
    let fx_name = cat
        .effect_type_labels
        .get(&fx_idx.to_string())
        .map_or("Unknown", |m| m.name.as_str());

    println!("Decoded Yamaha Reface CS patch:");
    println!(
        "  OSC : {osc_name} (Texture={}, Mod={}, Porta={})",
        state.param(RefaceCsParamId::OscTexture),
        state.param(RefaceCsParamId::OscMod),
        state.param(RefaceCsParamId::Portamento),
    );
    println!(
        "  LFO : Assign={} Speed={} Depth={}",
        state.param(RefaceCsParamId::LfoAssign),
        state.param(RefaceCsParamId::LfoSpeed),
        state.param(RefaceCsParamId::LfoDepth),
    );
    println!(
        "  FLT : Cutoff={} Resonance={} Balance={} ADSR=({},{},{},{})",
        state.param(RefaceCsParamId::Cutoff),
        state.param(RefaceCsParamId::Resonance),
        state.param(RefaceCsParamId::EgBalance),
        state.param(RefaceCsParamId::EgAttack),
        state.param(RefaceCsParamId::EgDecay),
        state.param(RefaceCsParamId::EgSustain),
        state.param(RefaceCsParamId::EgRelease),
    );
    println!(
        "  FX  : {fx_name} (Depth={}, Rate={})",
        state.param(RefaceCsParamId::EffectDepth),
        state.param(RefaceCsParamId::EffectRate),
    );
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = parse_args()?;
    let midi_out = MidiOutput::new("reface-cs-smoke-out")?;
    let midi_in = MidiInput::new("reface-cs-smoke-in")?;
    let out_ports = midi_out.ports();
    let in_ports = midi_in.ports();

    println!("MIDI Output ports ({}):", out_ports.len());
    for (i, p) in out_ports.iter().enumerate() {
        println!(
            "  [{i}] {}",
            midi_out.port_name(p).unwrap_or_else(|_| "<unknown>".into())
        );
    }
    println!("MIDI Input ports ({}):", in_ports.len());
    for (i, p) in in_ports.iter().enumerate() {
        println!(
            "  [{i}] {}",
            midi_in.port_name(p).unwrap_or_else(|_| "<unknown>".into())
        );
    }

    if args.list_only {
        return Ok(());
    }

    let dev = RefaceCs::new();
    let shared_state = Arc::new(Mutex::new((RefaceCsState::default(), false)));
    if let Ok(mut g) = shared_state.lock() {
        g.0.device_id = args.device_id;
    }

    let mut _in_conn: Option<MidiInputConnection<()>> = None;
    let mut out_conn: Option<MidiOutputConnection> = None;

    if args.dry_run {
        println!("\nRunning in --dry-run mode (no hardware MIDI opened).");
    } else {
        let out_idx = pick_port(
            &out_ports,
            |p| midi_out.port_name(p).ok(),
            &args.out_selector,
            "reface CS",
        )?;
        let in_idx = pick_port(
            &in_ports,
            |p| midi_in.port_name(p).ok(),
            &args.in_selector,
            "reface CS",
        )?;
        println!(
            "\nOpening Out [{out_idx}] {} | In [{in_idx}] {}",
            midi_out.port_name(&out_ports[out_idx])?,
            midi_in.port_name(&in_ports[in_idx])?
        );

        let rx_state = Arc::clone(&shared_state);
        _in_conn = Some(midi_in.connect(
            &in_ports[in_idx],
            "reface-cs-in",
            move |_ts, msg, _| {
                if let Ok(mut guard) = rx_state.lock() {
                    if RefaceCs
                        .ingest_hardware_midi(&mut guard.0, 0, msg)
                        .is_state_changed()
                    {
                        guard.1 = true;
                    }
                }
            },
            (),
        )?);
        out_conn = Some(midi_out.connect(&out_ports[out_idx], "reface-cs-out")?);
    }

    let mut queue = OutboundQueue::new(args.cooldown_ms);
    let start = Instant::now();

    // 1. Send Dump Request (0E 0F 00)
    println!("\n--- Step 1: Request Live Patch (Dump Request 0E 0F 00) ---");
    let req_state = shared_state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .0
        .clone();
    dev.request_hardware_state(&req_state, &mut queue);
    drain_paced(&mut queue, out_conn.as_mut(), start, args.dry_run)?;

    // 2. Wait for reply (or simulate loopback in --dry-run)
    if args.dry_run {
        let mut simulated = RefaceCsState {
            device_id: args.device_id,
            ..Default::default()
        };
        simulated.set_param(RefaceCsParamId::OscType, 2);
        simulated.set_param(RefaceCsParamId::Cutoff, 92);
        let raw_syx = export_device_sync_syx(&dev, &simulated, false);
        let mut guard = shared_state.lock().unwrap_or_else(|e| e.into_inner());
        for frame in split_syx_frames(&raw_syx) {
            if dev
                .ingest_hardware_midi(&mut guard.0, 0, frame)
                .is_state_changed()
            {
                guard.1 = true;
            }
        }
    } else {
        let deadline = Instant::now() + Duration::from_millis(args.timeout_ms);
        while Instant::now() < deadline {
            if shared_state.lock().unwrap_or_else(|e| e.into_inner()).1 {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    let (captured, received) = {
        let guard = shared_state.lock().unwrap_or_else(|e| e.into_inner());
        (guard.0.clone(), guard.1)
    };
    if !received {
        return Err("Timed out waiting for Reface CS Bulk Dump reply".into());
    }
    print_cs_patch(&captured);

    // 3. Nudge Filter Cutoff via Parameter Change
    println!("\n--- Step 2: Nudge Filter Cutoff via Parameter Change ---");
    let mut working = captured.clone();
    let orig_cutoff = working.param(RefaceCsParamId::Cutoff);
    let nudged = if orig_cutoff > 110 {
        orig_cutoff - 16
    } else {
        orig_cutoff + 16
    };
    println!("Cutoff: {orig_cutoff} -> {nudged}");
    dev.apply_edit(
        &mut working,
        RefaceCsCmd::SetParam {
            param: RefaceCsParamId::Cutoff,
            value: nudged,
        },
        &mut queue,
    );
    drain_paced(&mut queue, out_conn.as_mut(), start, args.dry_run)?;

    if !args.dry_run {
        thread::sleep(Duration::from_millis(250));
    }

    // 4. Restore captured patch via Bulk Dump
    println!("\n--- Step 3: Restore Captured Patch (3-frame Bulk Dump, 61 B) ---");
    dev.sync_hardware(&captured, &mut queue);
    let restored = drain_paced(&mut queue, out_conn.as_mut(), start, args.dry_run)?;
    println!("Smoke test complete (restored via {restored} Bulk Dump frames).");
    Ok(())
}
