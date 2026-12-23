#!/usr/bin/env python3
"""Validate extracted Yamaha Reface CS and DX JSON data files under data/reface/.

Asserts:
  - CS TG block == 22 data bytes (bulk count 26 / 0x001A), System == 32 data bytes (bulk count 36 / 0x0024)
  - DX Voice Common == 38 data bytes (bulk count 42 / 0x002A), Operator == 28 data bytes (bulk count 32 / 0x0020),
    System == 32 data bytes (bulk count 36 / 0x0024)
  - Contiguous offsets with no gaps or overlaps inside every parameter block
  - All byte values and bounds strictly within 0x00..=0x7F
  - Well-formed control_kind, enum_labels, defaults, and CC mappings
  - Exactly 12 FM algorithms (1..=12), each with at least one carrier and valid layout coordinates
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path
from typing import Any


def assert_midi_byte(val: Any, context: str) -> None:
    if not isinstance(val, int) or isinstance(val, bool) or not (0x00 <= val <= 0x7F):
        raise AssertionError(f"{context}: expected MIDI byte 0x00..=0x7F, got {val!r}")


def validate_block_params(
    params: list[dict[str, Any]],
    *,
    expected_total_bytes: int,
    expected_ah: int,
    expected_am: int,
    context: str,
) -> dict[int, dict[str, Any]]:
    if not isinstance(params, list) or not params:
        raise AssertionError(f"{context}: parameter list must be non-empty")

    cursor = 0
    by_offset: dict[int, dict[str, Any]] = {}

    for i, p in enumerate(params):
        pctx = f"{context}[{i}] ({p.get('name', '?')})"
        name = p.get("name")
        if not isinstance(name, str) or not name.strip():
            raise AssertionError(f"{pctx}: empty parameter name")
        off = p["offset_in_block"]
        size = p["size"]
        if not isinstance(off, int) or not isinstance(size, int) or size <= 0:
            raise AssertionError(f"{pctx}: invalid offset={off!r} or size={size!r}")
        if off != cursor:
            raise AssertionError(
                f"{pctx}: non-contiguous offset 0x{off:02X} (expected 0x{cursor:02X})"
            )

        addr = p["address"]
        if not isinstance(addr, list) or len(addr) != 3:
            raise AssertionError(f"{pctx}: address must be 3 bytes")
        for bi, b in enumerate(addr):
            assert_midi_byte(b, f"{pctx}.address[{bi}]")
        if addr[0] != expected_ah or addr[1] != expected_am or addr[2] != off:
            raise AssertionError(
                f"{pctx}: address {addr} does not match expected [{expected_ah:#04x}, {expected_am:#04x}, {off:#04x}]"
            )

        pmin = p["min"]
        pmax = p["max"]
        assert_midi_byte(pmin, f"{pctx}.min")
        assert_midi_byte(pmax, f"{pctx}.max")
        if pmin > pmax:
            raise AssertionError(f"{pctx}: min ({pmin}) > max ({pmax})")

        kind = p["control_kind"]
        if kind not in ("range", "enum", "toggle"):
            raise AssertionError(f"{pctx}: invalid control_kind {kind!r}")

        if "default" in p and p["default"] is not None:
            pdef = p["default"]
            assert_midi_byte(pdef, f"{pctx}.default")
            if not (pmin <= pdef <= pmax):
                raise AssertionError(f"{pctx}: default {pdef} outside [{pmin}, {pmax}]")

        if kind in ("enum", "toggle") and not p.get("reserved", False):
            labels = p.get("enum_labels")
            if not isinstance(labels, dict) or not labels:
                raise AssertionError(f"{pctx}: {kind} requires enum_labels")
            if kind == "toggle" and len(labels) != 2:
                raise AssertionError(f"{pctx}: toggle must have 2 enum_labels")
            label_keys = sorted(int(k) for k in labels)
            for k in label_keys:
                assert_midi_byte(k, f"{pctx}.enum_labels[{k}]")
            if label_keys[0] != pmin or label_keys[-1] != pmax:
                raise AssertionError(
                    f"{pctx}: enum_labels range {label_keys[0]}..{label_keys[-1]} != {pmin}..{pmax}"
                )

        if "midi_cc" in p and p["midi_cc"] is not None:
            assert_midi_byte(p["midi_cc"], f"{pctx}.midi_cc")

        if "cc_ranges" in p:
            prev_max = -1
            for step in p["cc_ranges"]:
                rmin = step["recognized_min"]
                rmax = step["recognized_max"]
                assert_midi_byte(rmin, f"{pctx}.cc_ranges.recognized_min")
                assert_midi_byte(rmax, f"{pctx}.cc_ranges.recognized_max")
                if rmin > rmax:
                    raise AssertionError(f"{pctx}: cc_range {rmin}..{rmax} inverted")
                if rmin != prev_max + 1:
                    raise AssertionError(
                        f"{pctx}: cc_ranges gap/overlap at {rmin} (prev_max={prev_max})"
                    )
                if step.get("transmitted") is not None:
                    assert_midi_byte(step["transmitted"], f"{pctx}.cc_ranges.transmitted")
                prev_max = rmax
            if prev_max != 127:
                raise AssertionError(f"{pctx}: cc_ranges must cover 0..127, ended at {prev_max}")

        by_offset[off] = p
        cursor += size

    if cursor != expected_total_bytes:
        raise AssertionError(
            f"{context}: total block bytes {cursor} != expected {expected_total_bytes}"
        )
    return by_offset


def validate_cs(data: dict[str, Any]) -> None:
    if data.get("manufacturer_id") != 0x43:
        raise AssertionError("cs_params.json: manufacturer_id must be 0x43")
    if data.get("group_id") != [0x7F, 0x1C]:
        raise AssertionError("cs_params.json: group_id must be [0x7F, 0x1C]")
    if data.get("model_id") != 0x03:
        raise AssertionError("cs_params.json: model_id must be 0x03")

    blocks = data["blocks"]
    assert blocks["system"]["data_size"] == 32
    assert blocks["system"]["bulk_byte_count"] == 0x0024
    assert blocks["tone_generator"]["data_size"] == 22
    assert blocks["tone_generator"]["bulk_byte_count"] == 0x001A
    assert blocks["bulk_header"]["bulk_byte_count"] == 0x0004
    assert blocks["bulk_footer"]["bulk_byte_count"] == 0x0004

    validate_block_params(
        data["system_parameters"],
        expected_total_bytes=32,
        expected_ah=0x00,
        expected_am=0x00,
        context="cs.system",
    )
    tg = validate_block_params(
        data["tone_generator_parameters"],
        expected_total_bytes=22,
        expected_ah=0x30,
        expected_am=0x00,
        context="cs.tone_generator",
    )

    # Verify required OSC Type / LFO Assign / Effect Type enums & CCs
    assert tg[0x02]["midi_cc"] == 78 and len(tg[0x02]["enum_labels"]) == 5
    assert tg[0x06]["midi_cc"] == 80 and list(tg[0x06]["enum_labels"].values()) == [
        "Multi-saw",
        "Pulse",
        "Oscillator Sync",
        "Ring Modulation",
        "Frequency Modulation",
    ]
    assert tg[0x10]["midi_cc"] == 17 and len(tg[0x10]["enum_labels"]) == 5
    assert tg[0x09]["midi_cc"] == 74  # Filter Cutoff
    assert tg[0x0A]["midi_cc"] == 71  # Filter Resonance

    print(
        f"OK cs_params.json    : System=32B (0x0024), TG=22B (0x001A), "
        f"{sum(1 for p in tg.values() if 'midi_cc' in p)} mapped CCs"
    )


def validate_dx(data: dict[str, Any]) -> None:
    if data.get("manufacturer_id") != 0x43:
        raise AssertionError("dx_params.json: manufacturer_id must be 0x43")
    if data.get("group_id") != [0x7F, 0x1C]:
        raise AssertionError("dx_params.json: group_id must be [0x7F, 0x1C]")
    if data.get("model_id") != 0x05:
        raise AssertionError("dx_params.json: model_id must be 0x05")

    blocks = data["blocks"]
    assert blocks["system"]["data_size"] == 32
    assert blocks["system"]["bulk_byte_count"] == 0x0024
    assert blocks["voice_common"]["data_size"] == 38
    assert blocks["voice_common"]["bulk_byte_count"] == 0x002A
    assert blocks["operator"]["data_size"] == 28
    assert blocks["operator"]["bulk_byte_count"] == 0x0020
    assert blocks["operator"]["operator_count"] == 4
    assert blocks["bulk_header"]["bulk_byte_count"] == 0x0004
    assert blocks["bulk_footer"]["bulk_byte_count"] == 0x0004

    validate_block_params(
        data["system_parameters"],
        expected_total_bytes=32,
        expected_ah=0x00,
        expected_am=0x00,
        context="dx.system",
    )
    common = validate_block_params(
        data["voice_common_parameters"],
        expected_total_bytes=38,
        expected_ah=0x30,
        expected_am=0x00,
        context="dx.voice_common",
    )
    op = validate_block_params(
        data["operator_parameters"],
        expected_total_bytes=28,
        expected_ah=0x31,
        expected_am=0x00,
        context="dx.operator",
    )

    # Verify Voice Name (10 ASCII bytes 0x00..0x09) and Algorithm (0..11)
    for i in range(10):
        assert common[i]["min"] == 0x20 and common[i]["max"] == 0x7E
    assert common[0x10]["min"] == 0 and common[0x10]["max"] == 11

    # Verify Effect types table (8 effects: 0..7)
    fx_types = data["effect_types"]
    if len(fx_types) != 8:
        raise AssertionError(f"dx_params.json: expected 8 effect types, got {len(fx_types)}")

    # Verify CC table covers Algorithm (80), Op1 (85..90), Op2 (102..107), Op3 (108..113), Op4 (114..119)
    ccs = {c["cc"]: c for c in data["control_changes"]}
    expected_ccs = {80, *range(85, 91), *range(102, 120)}
    if set(ccs.keys()) != expected_ccs:
        raise AssertionError(f"dx_params.json: CC set mismatch: {sorted(ccs.keys())}")
    for cc_num, entry in ccs.items():
        assert_midi_byte(cc_num, f"dx.cc[{cc_num}]")
        off = entry["offset_in_block"]
        if entry["block"] == "voice_common":
            assert off in common, f"dx.cc[{cc_num}] offset {off:#04x} not in voice_common"
        else:
            assert off in op, f"dx.cc[{cc_num}] offset {off:#04x} not in operator"
            assert entry["operator"] in (0, 1, 2, 3)

    print(
        f"OK dx_params.json    : System=32B (0x0024), Common=38B (0x002A), "
        f"Operator=28B (0x0020), {len(ccs)} mapped CCs, {len(fx_types)} FX types"
    )


def validate_dx_algorithms(data: dict[str, Any]) -> None:
    algos = data.get("algorithms")
    if not isinstance(algos, list) or len(algos) != 12:
        raise AssertionError(
            f"dx_algorithms.json: expected exactly 12 algorithms, got {len(algos or [])}"
        )

    seen_ids: set[int] = set()
    for expected_id, algo in enumerate(algos, start=1):
        aid = algo.get("id")
        if aid != expected_id:
            raise AssertionError(f"dx_algorithms.json: expected id {expected_id}, got {aid}")
        seen_ids.add(aid)

        carriers = algo.get("carriers")
        if not isinstance(carriers, list) or not carriers:
            raise AssertionError(f"dx_algorithms.json: algo {aid} must have >= 1 carrier")
        for c in carriers:
            if c not in (1, 2, 3, 4):
                raise AssertionError(f"dx_algorithms.json: algo {aid} invalid carrier {c}")

        edges = algo.get("edges", [])
        modulators_set = set()
        for edge in edges:
            if not isinstance(edge, list) or len(edge) != 2:
                raise AssertionError(f"dx_algorithms.json: algo {aid} malformed edge {edge}")
            src, dst = edge
            if src not in (1, 2, 3, 4) or dst not in (1, 2, 3, 4) or src == dst:
                raise AssertionError(f"dx_algorithms.json: algo {aid} invalid edge {edge}")
            modulators_set.add(src)

        # Every operator must be either a carrier or modulate something
        for op_idx in (1, 2, 3, 4):
            if op_idx not in carriers and op_idx not in modulators_set:
                raise AssertionError(
                    f"dx_algorithms.json: algo {aid} op {op_idx} is neither carrier nor modulator"
                )

        layout = algo.get("layout", {})
        for op_idx in (1, 2, 3, 4):
            coord = layout.get(str(op_idx))
            if (
                not isinstance(coord, list)
                or len(coord) != 2
                or not (0.0 <= coord[0] <= 1.0 and 0.0 <= coord[1] <= 1.0)
            ):
                raise AssertionError(
                    f"dx_algorithms.json: algo {aid} invalid layout for op {op_idx}: {coord!r}"
                )

    print(f"OK dx_algorithms.json: {len(algos)} 4-op FM algorithms validated")


def main(argv: list[str] | None = None) -> int:
    repo_root = Path(__file__).resolve().parent.parent
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--data-dir",
        type=Path,
        default=repo_root / "data" / "reface",
        help="Directory containing extracted Reface JSON files",
    )
    args = parser.parse_args(argv)

    def load(name: str) -> dict[str, Any]:
        p = args.data_dir / name
        if not p.exists():
            raise FileNotFoundError(f"Missing required data file: {p}")
        return json.loads(p.read_text(encoding="utf-8"))

    validate_cs(load("cs_params.json"))
    validate_dx(load("dx_params.json"))
    validate_dx_algorithms(load("dx_algorithms.json"))
    print("ALL REFACE VALIDATIONS PASSED.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
