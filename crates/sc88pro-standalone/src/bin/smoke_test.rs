//! Hardware MIDI smoke test for the Roland SC-88Pro using `midir` (ALSA on Linux).
//!
//! Usage:
//!   cargo run -p sc88pro-standalone --bin smoke_test -- --list
//!   cargo run -p sc88pro-standalone --bin smoke_test -- --port 0
//!   cargo run -p sc88pro-standalone --bin smoke_test -- --port "UM-ONE" --cooldown-ms 30
//!   cargo run -p sc88pro-standalone --bin smoke_test -- --dry-run

use std::env;
use std::error::Error;
use std::thread;
use std::time::{Duration, Instant};

use dev_sc88pro::{Sc88Pro, Sc88ProCmd, Sc88ProState, ToneMap};
use midi_host_core::{OutboundPacket, OutboundQueue, SynthDevice};
use midir::{MidiOutput, MidiOutputConnection};

struct Args {
    list_only: bool,
    dry_run: bool,
    port_selector: Option<String>,
    cooldown_ms: u32,
}

fn parse_args() -> Result<Args, Box<dyn Error>> {
    let mut args = Args {
        list_only: false,
        dry_run: false,
        port_selector: None,
        cooldown_ms: Sc88Pro.default_sysex_cooldown_ms(),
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
                args.port_selector = Some(val);
            }
            "--cooldown-ms" => {
                let val = it.next().ok_or("--cooldown-ms requires an integer")?;
                args.cooldown_ms = val.parse()?;
            }
            "--help" | "-h" => {
                println!(
                    "SC-88Pro ALSA MIDI smoke test\n\n\
                     Options:\n  \
                       --list, -l            List available MIDI output ports and exit\n  \
                       --port, -p <SEL>      Select MIDI output port by index or name substring\n  \
                       --cooldown-ms <MS>    SysEx pacing cooldown in ms (default: 30)\n  \
                       --dry-run             Print encoded packets without opening MIDI hardware"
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
            let elapsed_ms = start.elapsed().as_millis();
            let kind = if pkt.is_sysex { "SYSEX" } else { "CHAN " };
            println!("[{elapsed_ms:5} ms] {kind} {}", format_hex(pkt.as_slice()));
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

fn main() -> Result<(), Box<dyn Error>> {
    let args = parse_args()?;
    let midi_out = MidiOutput::new("sc88pro-smoke-test")?;
    let ports = midi_out.ports();

    println!("Available MIDI output ports ({}):", ports.len());
    for (i, p) in ports.iter().enumerate() {
        let name = midi_out
            .port_name(p)
            .unwrap_or_else(|_| "<unknown>".to_string());
        println!("  [{i}] {name}");
    }

    if args.list_only {
        return Ok(());
    }

    let mut conn: Option<MidiOutputConnection> = if args.dry_run {
        println!("\nRunning in --dry-run mode (no hardware MIDI sent).");
        None
    } else {
        if ports.is_empty() {
            return Err(
                "No MIDI output ports found (pass --dry-run to verify packet encoding without hardware)"
                    .into(),
            );
        }
        let chosen_idx = match &args.port_selector {
            None => 0,
            Some(sel) => {
                if let Ok(idx) = sel.parse::<usize>() {
                    if idx >= ports.len() {
                        return Err(
                            format!("Port index {idx} out of range (0..{})", ports.len()).into(),
                        );
                    }
                    idx
                } else {
                    let needle = sel.to_lowercase();
                    ports
                        .iter()
                        .enumerate()
                        .find_map(|(i, p)| {
                            midi_out
                                .port_name(p)
                                .ok()
                                .filter(|n| n.to_lowercase().contains(&needle))
                                .map(|_| i)
                        })
                        .ok_or_else(|| format!("No MIDI output port matching {sel:?}"))?
                }
            }
        };
        let port_name = midi_out.port_name(&ports[chosen_idx])?;
        println!("\nOpening MIDI output port [{chosen_idx}] {port_name}...");
        Some(midi_out.connect(&ports[chosen_idx], "sc88pro-out")?)
    };

    let dev = Sc88Pro;
    let mut state = Sc88ProState::default();
    let mut queue = OutboundQueue::new(args.cooldown_ms);
    let start = Instant::now();
    let mut total_sent = 0usize;

    // 1. GS Reset
    println!("\n--- Step 1: GS Reset ---");
    dev.apply_edit(&mut state, Sc88ProCmd::GsReset, &mut queue);
    total_sent += drain_paced(&mut queue, conn.as_mut(), start, args.dry_run)?;
    if !args.dry_run {
        // Give hardware ~100 ms to complete GS Reset initialization
        thread::sleep(Duration::from_millis(100));
        queue.advance_ms(100);
    }

    // 2. Select tones on Part 1 across all three maps (SC-88Pro, SC-88, SC-55)
    println!("\n--- Step 2: Select tone on Part 1 across SC-88Pro / SC-88 / SC-55 maps ---");
    let map_tones = [
        ("SC-88Pro: European Pf", ToneMap::Sc88Pro, 16u8, 0u8),
        ("SC-88:    Piano 1d", ToneMap::Sc88, 16u8, 0u8),
        ("SC-55:    Piano 1", ToneMap::Sc55, 0u8, 0u8),
        ("SC-88Pro: European Pf", ToneMap::Sc88Pro, 16u8, 0u8),
    ];
    for (label, map, bank_msb, program) in map_tones {
        println!(
            "Selecting {label} (CC#0={bank_msb}, CC#32={}, PC={program})",
            map.bank_lsb()
        );
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SelectTone {
                part: 0,
                map,
                bank_msb,
                program,
            },
            &mut queue,
        );
        total_sent += drain_paced(&mut queue, conn.as_mut(), start, args.dry_run)?;
    }

    // 3. Enable EFX algorithm (7: Phaser, 01 20) and route Part 1 through EFX
    println!("\n--- Step 3: Enable EFX 7: Phaser (01 20) on Part 1 ---");
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetEfxType {
            type_msb: 0x01,
            type_lsb: 0x20,
        },
        &mut queue,
    );
    dev.apply_edit(
        &mut state,
        Sc88ProCmd::SetPartEfxEnabled {
            part: 0,
            enabled: true,
        },
        &mut queue,
    );
    total_sent += drain_paced(&mut queue, conn.as_mut(), start, args.dry_run)?;

    // 4. Push a paced burst of 30 EFX updates (sweeping Phaser Manual 40 03 03)
    println!(
        "\n--- Step 4: Paced burst of 30 EFX updates (cooldown = {} ms) ---",
        args.cooldown_ms
    );
    for step in 0u8..30u8 {
        let manual_val = (step * 4).min(127);
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetEfxParam {
                param_index: 1, // Phaser Manual (40 03 03)
                value: manual_val,
            },
            &mut queue,
        );
        total_sent += drain_paced(&mut queue, conn.as_mut(), start, args.dry_run)?;
    }

    println!(
        "\nSmoke test complete: transmitted {total_sent} packets in {} ms.",
        start.elapsed().as_millis()
    );
    Ok(())
}
