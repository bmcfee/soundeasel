#!/usr/bin/env python3
"""Validate extracted Roland SC-88Pro JSON data files under data/sc88pro/.

Asserts:
  - Exactly 64 EFX algorithms and 42 unique drum sets (49 selectable map entries)
  - Exactly 1,117 unique preset tones (1,610 selectable map entries)
  - All MIDI byte values strictly within 0x00..=0x7F
  - No duplicate (map, bank_msb, bank_lsb, program) keys in tones.json
  - No duplicate (map, bank_lsb, program) keys in drums.json
  - Well-formed ranges, defaults, control_kind, and Roland addresses (0x03..=0x16)
    for every EFX parameter
  - Required GS Parameter Address Map sections and key addresses (Reverb, Chorus,
    Delay, 2-band EQ, Patch Part 40 1x xx, EFX 40 03 00..1F incl. 1B/1C/1D/1E,
    Drum Part 41 xx xx)
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any

VALID_MAPS = {"sc88pro": 3, "sc88": 2, "sc55": 1}


def assert_midi_byte(val: Any, context: str) -> None:
    if not isinstance(val, int) or isinstance(val, bool) or not (0x00 <= val <= 0x7F):
        raise AssertionError(f"{context}: expected MIDI byte 0x00..=0x7F, got {val!r}")


def validate_tones(data: dict[str, Any]) -> None:
    tones = data.get("tones")
    if not isinstance(tones, list) or not tones:
        raise AssertionError("tones.json: 'tones' must be a non-empty list")

    seen_keys: set[tuple[str, int, int, int]] = set()
    unique_count = 0

    for i, t in enumerate(tones):
        ctx = f"tones[{i}] ({t.get('name', '?')})"
        m = t["map"]
        if m not in VALID_MAPS:
            raise AssertionError(f"{ctx}: invalid map {m!r}")
        bank_msb = t["bank_msb"]
        bank_lsb = t["bank_lsb"]
        program = t["program"]

        assert_midi_byte(bank_msb, f"{ctx}.bank_msb")
        assert_midi_byte(bank_lsb, f"{ctx}.bank_lsb")
        assert_midi_byte(program, f"{ctx}.program")

        if bank_lsb != VALID_MAPS[m]:
            raise AssertionError(f"{ctx}: bank_lsb={bank_lsb} does not match map={m} (expected {VALID_MAPS[m]})")

        key = (m, bank_msb, bank_lsb, program)
        if key in seen_keys:
            raise AssertionError(f"{ctx}: duplicate (map, bank_msb, bank_lsb, program) key {key}")
        seen_keys.add(key)

        name = t.get("name")
        if not isinstance(name, str) or not name.strip() or name == "-----":
            raise AssertionError(f"{ctx}: invalid tone name {name!r}")

        cat = t.get("instrument_category")
        if not isinstance(cat, str) or not cat.strip():
            raise AssertionError(f"{ctx}: invalid instrument_category {cat!r}")

        voices = t.get("voices")
        if voices not in (1, 2):
            raise AssertionError(f"{ctx}: invalid voices {voices!r}")

        if t.get("is_unique_sound") is True:
            unique_count += 1

    if unique_count != 1117:
        raise AssertionError(f"tones.json: expected 1117 unique sounds, got {unique_count}")
    if data["counts"]["unique_sounds"] != 1117:
        raise AssertionError(f"tones.json: counts.unique_sounds={data['counts']['unique_sounds']} != 1117")
    if data["counts"]["total_entries"] != len(tones):
        raise AssertionError("tones.json: counts.total_entries mismatch")

    print(f"OK tones.json    : {len(tones)} selectable entries, {unique_count} unique sounds, 0 duplicate keys")


def validate_drums(data: dict[str, Any]) -> None:
    drum_sets = data.get("drum_sets")
    if not isinstance(drum_sets, list) or not drum_sets:
        raise AssertionError("drums.json: 'drum_sets' must be a non-empty list")

    seen_keys: set[tuple[str, int, int]] = set()
    unique_count = 0
    by_map = {"sc88pro": 0, "sc88": 0, "sc55": 0}

    for i, d in enumerate(drum_sets):
        ctx = f"drum_sets[{i}] ({d.get('name', '?')})"
        m = d["map"]
        if m not in VALID_MAPS:
            raise AssertionError(f"{ctx}: invalid map {m!r}")
        bank_lsb = d["bank_lsb"]
        program = d["program"]

        assert_midi_byte(bank_lsb, f"{ctx}.bank_lsb")
        assert_midi_byte(program, f"{ctx}.program")
        if bank_lsb != VALID_MAPS[m]:
            raise AssertionError(f"{ctx}: bank_lsb={bank_lsb} != expected {VALID_MAPS[m]} for map={m}")

        key = (m, bank_lsb, program)
        if key in seen_keys:
            raise AssertionError(f"{ctx}: duplicate (map, bank_lsb, program) key {key}")
        seen_keys.add(key)

        name = d.get("name")
        if not isinstance(name, str) or not name.strip() or name == "---":
            raise AssertionError(f"{ctx}: invalid drum set name {name!r}")

        by_map[m] += 1
        if d.get("is_unique") is True:
            unique_count += 1

    if unique_count != 42:
        raise AssertionError(f"drums.json: expected exactly 42 unique drum sets, got {unique_count}")
    if by_map != {"sc88pro": 25, "sc88": 14, "sc55": 10}:
        raise AssertionError(f"drums.json: unexpected per-map drum set counts {by_map}")

    notes = data.get("default_gs_drum_notes")
    if not isinstance(notes, list) or len(notes) < 60:
        raise AssertionError("drums.json: default_gs_drum_notes missing or too small")

    seen_notes: set[int] = set()
    for n in notes:
        note_num = n["note"]
        assert_midi_byte(note_num, f"drum_note({n.get('name')})")
        if note_num in seen_notes:
            raise AssertionError(f"drums.json: duplicate default drum note {note_num}")
        seen_notes.add(note_num)
        if not isinstance(n.get("name"), str) or not n["name"].strip():
            raise AssertionError(f"drums.json: empty note name for note {note_num}")
        if n.get("voices") not in (1, 2):
            raise AssertionError(f"drums.json: invalid voices for note {note_num}")
        if n.get("exc_group") is not None and not (1 <= n["exc_group"] <= 127):
            raise AssertionError(f"drums.json: invalid exc_group {n['exc_group']} for note {note_num}")

    # Spot check core GM/GS standard notes (Kick 36, Snare 38, Closed Hi-Hat 42)
    note_map = {n["note"]: n["name"] for n in notes}
    for req_note, substr in ((36, "Kick"), (38, "Snare"), (42, "Hi-Hat")):
        if req_note not in note_map or substr not in note_map[req_note]:
            raise AssertionError(f"drums.json: note {req_note} expected '{substr}', got {note_map.get(req_note)!r}")

    print(
        f"OK drums.json    : {unique_count} unique drum sets ({len(drum_sets)} selectable across maps), "
        f"{len(notes)} default GS drum notes"
    )


def validate_efx(data: dict[str, Any]) -> None:
    thru = data.get("thru")
    if not isinstance(thru, dict) or thru.get("type_msb") != 0 or thru.get("type_lsb") != 0:
        raise AssertionError(f"efx.json: invalid thru metadata {thru!r}")

    data_tables = data.get("data_tables")
    if not isinstance(data_tables, dict) or len(data_tables) != 14:
        raise AssertionError(f"efx.json: expected 14 Effect Data Tables, got {len(data_tables or {})}")
    for tid_str, tbl in data_tables.items():
        assert_midi_byte(tbl["min"], f"data_table[{tid_str}].min")
        assert_midi_byte(tbl["max"], f"data_table[{tid_str}].max")
        if tbl["min"] > tbl["max"]:
            raise AssertionError(f"data_table[{tid_str}]: min > max")
        for k_str in tbl["values"]:
            assert_midi_byte(int(k_str), f"data_table[{tid_str}].values[{k_str}]")

    algorithms = data.get("algorithms")
    if not isinstance(algorithms, list) or len(algorithms) != 64:
        raise AssertionError(f"efx.json: expected exactly 64 EFX algorithms, got {len(algorithms or [])}")

    seen_types: set[tuple[int, int]] = set()
    total_params = 0

    for idx, algo in enumerate(algorithms, start=1):
        ctx = f"efx[{idx}] ({algo.get('name', '?')})"
        if algo.get("index") != idx:
            raise AssertionError(f"{ctx}: expected index {idx}, got {algo.get('index')}")
        msb = algo["type_msb"]
        lsb = algo["type_lsb"]
        assert_midi_byte(msb, f"{ctx}.type_msb")
        assert_midi_byte(lsb, f"{ctx}.type_lsb")
        if (msb, lsb) in seen_types:
            raise AssertionError(f"{ctx}: duplicate (type_msb, type_lsb) = ({msb:#04x}, {lsb:#04x})")
        seen_types.add((msb, lsb))

        if not isinstance(algo.get("name"), str) or not algo["name"].strip():
            raise AssertionError(f"{ctx}: empty algorithm name")

        params = algo.get("parameters")
        if not isinstance(params, list) or not params:
            raise AssertionError(f"{ctx}: algorithm must have at least one parameter")

        seen_lsbs: set[int] = set()
        for p in params:
            total_params += 1
            pctx = f"{ctx}.{p.get('name', '?')}"
            pname = p.get("name", "")
            if not isinstance(pname, str) or not pname.strip() or pname.startswith(("+", "#")):
                raise AssertionError(f"{pctx}: invalid parameter name {pname!r}")
            addr_lsb = p["roland_address_lsb"]
            param_idx = p["param_index"]

            assert_midi_byte(addr_lsb, f"{pctx}.roland_address_lsb")
            if not (0x03 <= addr_lsb <= 0x16):
                raise AssertionError(f"{pctx}: roland_address_lsb {addr_lsb:#04x} outside 0x03..=0x16")
            if param_idx != addr_lsb - 2:
                raise AssertionError(f"{pctx}: param_index={param_idx} != roland_address_lsb - 2 ({addr_lsb - 2})")
            if addr_lsb in seen_lsbs:
                raise AssertionError(f"{pctx}: duplicate roland_address_lsb {addr_lsb:#04x} in {ctx}")
            seen_lsbs.add(addr_lsb)

            kind = p["control_kind"]
            if kind not in ("range", "enum", "toggle"):
                raise AssertionError(f"{pctx}: invalid control_kind {kind!r}")

            pmin = p["min"]
            pmax = p["max"]
            pdef = p["default"]
            assert_midi_byte(pmin, f"{pctx}.min")
            assert_midi_byte(pmax, f"{pctx}.max")
            assert_midi_byte(pdef, f"{pctx}.default")
            if not (pmin <= pdef <= pmax):
                raise AssertionError(f"{pctx}: default {pdef} outside [{pmin}, {pmax}]")

            if kind in ("enum", "toggle"):
                labels = p.get("enum_labels")
                if not isinstance(labels, dict) or not labels:
                    raise AssertionError(f"{pctx}: {kind} requires non-empty enum_labels")
                if kind == "toggle" and len(labels) != 2:
                    raise AssertionError(f"{pctx}: toggle must have exactly 2 enum_labels, got {len(labels)}")
                if kind == "enum" and len(labels) < 3:
                    raise AssertionError(f"{pctx}: enum must have >= 3 enum_labels, got {len(labels)}")
                label_ints = sorted(int(k) for k in labels)
                for k_int in label_ints:
                    assert_midi_byte(k_int, f"{pctx}.enum_labels[{k_int}]")
                if label_ints[0] != pmin or label_ints[-1] != pmax:
                    raise AssertionError(f"{pctx}: enum_labels bounds {label_ints[0]}..{label_ints[-1]} != {pmin}..{pmax}")
                if str(pdef) not in labels:
                    raise AssertionError(f"{pctx}: default {pdef} not in enum_labels {labels}")

            if "data_table_id" in p:
                tid = str(p["data_table_id"])
                if tid not in data_tables:
                    raise AssertionError(f"{pctx}: invalid data_table_id {tid}")
                if str(pdef) not in data_tables[tid]["values"]:
                    raise AssertionError(f"{pctx}: default {pdef} missing from data_table[{tid}]")

            if p.get("efx_control") not in (None, 1, 2):
                raise AssertionError(f"{pctx}: invalid efx_control {p.get('efx_control')!r}")

        if 0x16 not in seen_lsbs:
            raise AssertionError(f"{ctx}: missing output Level parameter at 0x16")

    print(f"OK efx.json      : {len(algorithms)} algorithms (+ Thru), {total_params} parameters, 14 data tables")


def validate_gs_params(data: dict[str, Any]) -> None:
    assert_midi_byte(data.get("model_id"), "gs_params.model_id")
    assert_midi_byte(data.get("manufacturer_id"), "gs_params.manufacturer_id")
    assert_midi_byte(data.get("port_b_address_msb"), "gs_params.port_b_address_msb")

    sections = data.get("sections")
    required_sections = (
        "patch_common",
        "reverb",
        "chorus",
        "delay",
        "eq",
        "efx",
        "patch_part",
        "patch_part_controllers",
        "patch_part_extensions",
        "drum_part",
    )
    for sec in required_sections:
        if sec not in sections or not sections[sec]:
            raise AssertionError(f"gs_params.json: missing or empty section {sec!r}")

    all_by_addr: dict[str, dict[str, Any]] = {}
    total = 0

    for sec_name, entries in sections.items():
        for entry in entries:
            total += 1
            addr_hex = entry["address_hex"]
            ctx = f"gs_params.{sec_name}[{addr_hex} {entry.get('name', '?')}]"

            if addr_hex in all_by_addr:
                raise AssertionError(f"{ctx}: duplicate address_hex {addr_hex}")
            all_by_addr[addr_hex] = entry

            addr_bytes = entry["address_bytes"]
            if not isinstance(addr_bytes, list) or len(addr_bytes) != 3:
                raise AssertionError(f"{ctx}: address_bytes must be 3 bytes")
            for bi, b in enumerate(addr_bytes):
                assert_midi_byte(b, f"{ctx}.address_bytes[{bi}]")

            size_bytes = entry["size_bytes"]
            if not isinstance(size_bytes, list) or len(size_bytes) != 3:
                raise AssertionError(f"{ctx}: size_bytes must be 3 bytes")
            for bi, b in enumerate(size_bytes):
                assert_midi_byte(b, f"{ctx}.size_bytes[{bi}]")
            if entry["size"] <= 0:
                raise AssertionError(f"{ctx}: size must be positive")

            pmin = entry["min"]
            pmax = entry["max"]
            assert_midi_byte(pmin, f"{ctx}.min")
            assert_midi_byte(pmax, f"{ctx}.max")
            if pmin > pmax:
                raise AssertionError(f"{ctx}: min ({pmin}) > max ({pmax})")

            pdef = entry["default"]
            if pdef is not None:
                if isinstance(pdef, list):
                    for bi, b in enumerate(pdef):
                        assert_midi_byte(b, f"{ctx}.default[{bi}]")
                        if not (pmin <= b <= pmax):
                            raise AssertionError(f"{ctx}: default[{bi}]={b} outside [{pmin}, {pmax}]")
                else:
                    assert_midi_byte(pdef, f"{ctx}.default")
                    if not (pmin <= pdef <= pmax):
                        raise AssertionError(f"{ctx}: default {pdef} outside [{pmin}, {pmax}]")

            bipolar = entry.get("bipolar_center")
            if bipolar is not None:
                assert_midi_byte(bipolar, f"{ctx}.bipolar_center")
                if not (pmin <= bipolar <= pmax):
                    raise AssertionError(f"{ctx}: bipolar_center {bipolar} outside [{pmin}, {pmax}]")

            if "enum_labels" in entry:
                for k_str in entry["enum_labels"]:
                    assert_midi_byte(int(k_str), f"{ctx}.enum_labels[{k_str}]")

    # Verify required addresses explicitly requested in specification
    required_addresses = [
        # Reverb
        "40 01 30", "40 01 31", "40 01 32", "40 01 33", "40 01 34", "40 01 35", "40 01 37",
        # Chorus
        "40 01 38", "40 01 39", "40 01 3A", "40 01 3B", "40 01 3C", "40 01 3D", "40 01 3E", "40 01 3F", "40 01 40",
        # Delay
        "40 01 50", "40 01 51", "40 01 52", "40 01 53", "40 01 54", "40 01 55", "40 01 56", "40 01 57", "40 01 58", "40 01 59", "40 01 5A",
        # 2-band EQ
        "40 02 00", "40 02 01", "40 02 02", "40 02 03",
        # EFX global & control parameters (40 03 00, 03..19, 1B..1F)
        "40 03 00",
        *[f"40 03 {i:02X}" for i in range(0x03, 0x1A)],
        "40 03 1B", "40 03 1C", "40 03 1D", "40 03 1E", "40 03 1F",
        # Key Patch Part parameters (40 1x xx & 40 4x xx)
        "40 1x 00", "40 1x 02", "40 1x 13", "40 1x 14", "40 1x 15", "40 1x 16", "40 1x 19", "40 1x 1C",
        "40 1x 21", "40 1x 22", "40 1x 2C", "40 1x 30", "40 1x 32", "40 1x 33", "40 1x 40",
        "40 4x 00", "40 4x 20", "40 4x 21", "40 4x 22",
        # Drum Part parameters (41 m0..m9 rr)
        "41 m0 00", "41 m1 rr", "41 m2 rr", "41 m3 rr", "41 m4 rr", "41 m5 rr", "41 m6 rr", "41 m7 rr", "41 m8 rr", "41 m9 rr",
    ]
    missing = [a for a in required_addresses if a not in all_by_addr]
    if missing:
        raise AssertionError(f"gs_params.json: missing required GS addresses: {missing}")

    # Verify EFX Control Depth 1/2 have bipolar_center = 64
    for depth_addr in ("40 03 1C", "40 03 1E"):
        if all_by_addr[depth_addr]["bipolar_center"] != 64:
            raise AssertionError(f"gs_params.json: {depth_addr} expected bipolar_center=64")

    # Verify Delay Time Center table bytes
    dtc = data.get("delay_time_center_table", [])
    if len(dtc) != 9:
        raise AssertionError(f"gs_params.json: expected 9 delay_time_center_table ranges, got {len(dtc)}")
    for row in dtc:
        assert_midi_byte(row["min_byte"], "delay_time_center_table.min_byte")
        assert_midi_byte(row["max_byte"], "delay_time_center_table.max_byte")

    # Verify Bulk Dump Request (RQ1 0C 00 00) table
    bdr = data.get("bulk_dump_requests", [])
    if len(bdr) != 13:
        raise AssertionError(f"gs_params.json: expected 13 bulk_dump_requests entries, got {len(bdr)}")
    seen_sizes: set[tuple[int, int, int]] = set()
    for entry in bdr:
        ctx = f"bulk_dump_requests[{entry.get('id', '?')}]"
        addr = entry.get("address_bytes")
        size = entry.get("size_bytes")
        if addr != [0x0C, 0x00, 0x00]:
            raise AssertionError(f"{ctx}: expected address_bytes [12, 0, 0], got {addr!r}")
        if not isinstance(size, list) or len(size) != 3:
            raise AssertionError(f"{ctx}: size_bytes must be 3 bytes")
        for bi, b in enumerate(size):
            assert_midi_byte(b, f"{ctx}.size_bytes[{bi}]")
        key = (size[0], size[1], size[2])
        if key in seen_sizes:
            raise AssertionError(f"{ctx}: duplicate size_bytes {key}")
        seen_sizes.add(key)
        if not isinstance(entry.get("packet_count"), int) or entry["packet_count"] <= 0:
            raise AssertionError(f"{ctx}: packet_count must be positive int")

    print(
        f"OK gs_params.json: {total} parameter entries across {len(sections)} sections + "
        f"{len(dtc)} delay-time ranges + {len(bdr)} bulk-dump RQ1 scopes"
    )


def main(argv: list[str] | None = None) -> int:
    repo_root = Path(__file__).resolve().parent.parent
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--data-dir",
        type=Path,
        default=repo_root / "data" / "sc88pro",
        help="Directory containing extracted SC-88Pro JSON files",
    )
    args = parser.parse_args(argv)

    def load(name: str) -> dict[str, Any]:
        p = args.data_dir / name
        if not p.exists():
            raise FileNotFoundError(f"Missing required data file: {p}")
        return json.loads(p.read_text(encoding="utf-8"))

    validate_tones(load("tones.json"))
    validate_drums(load("drums.json"))
    validate_efx(load("efx.json"))
    validate_gs_params(load("gs_params.json"))

    print("ALL VALIDATIONS PASSED.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
