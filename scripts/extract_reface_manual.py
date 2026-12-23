#!/usr/bin/env python3
"""Extract Yamaha Reface CS and Reface DX MIDI parameter tables from docs/reface_en_dl_b0.pdf.

Generates deterministic, version-controlled JSON files under data/reface/:
  - cs_params.json     : Reface CS System (32 B) & Tone Generator (22 B) parameter tables,
                         Bulk Dump metadata, Control Change mappings & stepped ranges.
  - dx_params.json     : Reface DX System (32 B), Voice Common (38 B), Operator (28 B)
                         parameter tables, Bulk Dump metadata, Control Change table,
                         and Effect 1 / Effect 2 type & dynamic parameter label tables.
  - dx_algorithms.json : All 12 4-operator FM topologies (1..=12) with carriers,
                         modulator->target edges, and normalized vector layout coordinates.

Requires standard-library Python 3 plus poppler's `pdftotext`.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import Any

XHTML_NS = {"x": "http://www.w3.org/1999/xhtml"}

YAMAHA_MANUFACTURER_ID = 0x43
REFACE_GROUP_HIGH = 0x7F
REFACE_GROUP_LOW = 0x1C
MODEL_ID_CS = 0x03
MODEL_ID_DX = 0x05


# ---------------------------------------------------------------------------
# PDF extraction helpers
# ---------------------------------------------------------------------------

def extract_page_words(pdf_path: Path, page_num: int) -> list[tuple[float, float, float, str]]:
    """Return (yMin, xMin, xMax, text) tuples for every word on `page_num` (1-indexed)."""
    cmd = [
        "pdftotext",
        "-f", str(page_num),
        "-l", str(page_num),
        "-bbox-layout",
        str(pdf_path),
        "-",
    ]
    out = subprocess.check_output(cmd, text=True)
    root = ET.fromstring(out)
    words: list[tuple[float, float, float, str]] = []
    for w in root.findall(".//x:word", XHTML_NS):
        txt = (w.text or "").strip()
        if txt:
            words.append((
                float(w.attrib["yMin"]),
                float(w.attrib["xMin"]),
                float(w.attrib["xMax"]),
                txt,
            ))
    return words


def group_rows(
    words: list[tuple[float, float, float, str]],
    y_min: float,
    y_max: float,
    x_min: float,
    x_max: float,
    y_tol: float = 3.2,
) -> list[tuple[float, list[tuple[float, str]]]]:
    """Filter words to a bounding box and cluster them into horizontal text rows."""
    filtered = [
        (y, x0, txt)
        for (y, x0, _x1, txt) in words
        if y_min <= y <= y_max and x_min <= x0 <= x_max
    ]
    filtered.sort(key=lambda t: (t[0], t[1]))
    rows: list[tuple[float, list[tuple[float, str]]]] = []
    for y, x0, txt in filtered:
        if not rows or abs(y - rows[-1][0]) > y_tol:
            rows.append((y, [(x0, txt)]))
        else:
            rows[-1][1].append((x0, txt))
    return [(y, sorted(items, key=lambda t: t[0])) for y, items in rows]


def clean_joined(tokens: list[str]) -> str:
    """Join PDF tokens while repairing soft hyphenations across wrapped lines."""
    text = " ".join(tokens)
    text = text.replace("\ufffd", "-")
    text = re.sub(r"([a-z])-\s+([a-z])", r"\1\2", text)
    text = re.sub(r"(\d)-\s+(\d)", r"\1-\2", text)
    text = re.sub(r"([A-Za-z])-\s+([A-Z])", r"\1-\2", text)
    text = re.sub(r"\s+", " ", text).strip()
    return text


def parse_hex_byte(tok: str) -> int | None:
    tok = tok.strip()
    if re.fullmatch(r"[0-9A-Fa-f]{2}", tok):
        return int(tok, 16)
    return None


def parse_param_table(
    words: list[tuple[float, float, float, str]],
    *,
    y_min: float,
    y_max: float,
    x_bounds: dict[str, tuple[float, float]],
    base_ah: int,
    base_am: int,
) -> list[dict[str, Any]]:
    """Parse a Yamaha MIDI Parameter Change Table from PDF word coordinates."""
    col_x_min = min(lo for lo, _ in x_bounds.values())
    col_x_max = max(hi for _, hi in x_bounds.values())
    rows = group_rows(words, y_min, y_max, col_x_min, col_x_max)

    entries: list[dict[str, Any]] = []
    cur: dict[str, Any] | None = None

    def col_text(items: list[tuple[float, str]], col: str) -> list[str]:
        lo, hi = x_bounds[col]
        return [txt for x0, txt in items if lo <= x0 < hi]

    for _y, items in rows:
        low_toks = col_text(items, "low")
        size_toks = col_text(items, "size")
        range_toks = col_text(items, "range")
        name_toks = col_text(items, "name")
        desc_toks = col_text(items, "desc")
        notes_toks = col_text(items, "notes")

        al = parse_hex_byte(low_toks[0]) if low_toks else None
        size = int(size_toks[0]) if size_toks and size_toks[0].isdigit() else None

        if al is not None and size is not None:
            if cur is not None:
                entries.append(cur)
            cur = {
                "address": [base_ah, base_am, al],
                "offset_in_block": al,
                "size": size,
                "range_lines": [" ".join(range_toks)] if range_toks else [],
                "name_tokens": list(name_toks),
                "desc_tokens": list(desc_toks),
                "notes_tokens": list(notes_toks),
            }
        elif cur is not None:
            if range_toks:
                cur["range_lines"].append(" ".join(range_toks))
            if name_toks:
                cur["name_tokens"].extend(name_toks)
            if desc_toks:
                cur["desc_tokens"].extend(desc_toks)
            if notes_toks:
                cur["notes_tokens"].extend(notes_toks)

    if cur is not None:
        entries.append(cur)

    parsed: list[dict[str, Any]] = []
    for e in entries:
        raw_name = clean_joined(e["name_tokens"])
        raw_desc = clean_joined(e["desc_tokens"])
        raw_notes = clean_joined(e["notes_tokens"])
        is_reserved = raw_name.lower() == "reserved"

        # Parse hex range(s)
        hex_vals: list[int] = []
        for rline in e["range_lines"]:
            for m in re.finditer(r"\b([0-9A-Fa-f]{2})\b", rline):
                hex_vals.append(int(m.group(1), 16))
        if is_reserved or not hex_vals:
            pmin, pmax = 0, 0x7F
        else:
            pmin, pmax = min(hex_vals), max(hex_vals)

        parsed.append({
            "name": raw_name,
            "address": e["address"],
            "offset_in_block": e["offset_in_block"],
            "size": e["size"],
            "min": pmin,
            "max": pmax,
            "reserved": is_reserved,
            "description": raw_desc,
            "notes": raw_notes,
            "range_raw": e["range_lines"],
        })
    return parsed


def parse_cc_table(
    words: list[tuple[float, float, float, str]],
    *,
    y_min: float,
    y_max: float,
) -> list[dict[str, Any]]:
    """Parse a Reface Control Change table from the left column of page 4 or page 8."""
    rows = group_rows(words, y_min, y_max, 40.0, 290.0)
    entries: list[dict[str, Any]] = []
    cur: dict[str, Any] | None = None

    for _y, items in rows:
        name_toks = [t for x, t in items if 40.0 <= x < 110.0]
        cc_toks = [t for x, t in items if 110.0 <= x < 126.0]
        desc_toks = [t for x, t in items if 126.0 <= x < 200.0]
        tx_toks = [t for x, t in items if 200.0 <= x < 232.0]
        rx_toks = [t for x, t in items if 232.0 <= x < 285.0]

        cc_num = int(cc_toks[0]) if cc_toks and cc_toks[0].isdigit() else None
        if cc_num is not None:
            if cur is not None:
                entries.append(cur)
            cur = {
                "name_tokens": list(name_toks),
                "cc": cc_num,
                "steps": [],
            }
            if desc_toks or tx_toks or rx_toks:
                cur["steps"].append((desc_toks, tx_toks, rx_toks))
        elif cur is not None:
            if name_toks and not desc_toks and not tx_toks and not rx_toks:
                cur["name_tokens"].extend(name_toks)
            elif name_toks:
                cur["name_tokens"].extend(name_toks)
                if desc_toks or tx_toks or rx_toks:
                    cur["steps"].append((desc_toks, tx_toks, rx_toks))
            elif desc_toks or tx_toks or rx_toks:
                # Continuation of previous step description if tx/rx empty
                if not tx_toks and not rx_toks and cur["steps"]:
                    cur["steps"][-1][0].extend(desc_toks)
                else:
                    cur["steps"].append((desc_toks, tx_toks, rx_toks))

    if cur is not None:
        entries.append(cur)

    def parse_range_str(toks: list[str]) -> tuple[int, int] | None:
        s = " ".join(toks).replace("–", "-").replace("—", "-")
        nums = [int(m) for m in re.findall(r"\d+", s)]
        if len(nums) == 1:
            return (nums[0], nums[0])
        if len(nums) >= 2:
            return (nums[0], nums[1])
        return None

    result: list[dict[str, Any]] = []
    for e in entries:
        name = clean_joined(e["name_tokens"])
        steps_out: list[dict[str, Any]] = []
        for idx, (d_toks, tx_toks, rx_toks) in enumerate(e["steps"]):
            desc = clean_joined(d_toks)
            tx_r = parse_range_str(tx_toks)
            rx_r = parse_range_str(rx_toks)
            if rx_r is None:
                continue
            steps_out.append({
                "index": idx,
                "label": "" if desc in ("—", "-") else desc,
                "transmitted": tx_r[0] if tx_r and tx_r[0] == tx_r[1] else None,
                "transmitted_range": list(tx_r) if tx_r else None,
                "recognized_min": rx_r[0],
                "recognized_max": rx_r[1],
            })
        result.append({
            "name": name,
            "cc": e["cc"],
            "steps": steps_out,
        })
    return result


# ---------------------------------------------------------------------------
# Reface CS enrichment
# ---------------------------------------------------------------------------

CS_TG_ENUM_LABELS: dict[int, dict[str, str]] = {
    0x02: {
        "0": "Off",
        "1": "Amp",
        "2": "Filter",
        "3": "Pitch",
        "4": "Oscillator",
    },
    0x06: {
        "0": "Multi-saw",
        "1": "Pulse",
        "2": "Oscillator Sync",
        "3": "Ring Modulation",
        "4": "Frequency Modulation",
    },
    0x10: {
        "0": "Distortion",
        "1": "Chorus / Flanger",
        "2": "Phaser",
        "3": "Delay",
        "4": "Off (Thru)",
    },
}

# Clean saw init defaults for Reface CS TG parameters (22-byte block)
CS_TG_DEFAULTS: dict[int, int] = {
    0x00: 127,  # Volume
    0x02: 0,    # LFO Assign = Off
    0x03: 0,    # LFO Depth
    0x04: 64,   # LFO Speed
    0x05: 0,    # Portamento = Poly
    0x06: 0,    # OSC Type = Multi-saw
    0x07: 0,    # OSC Texture
    0x08: 0,    # OSC Mod
    0x09: 127,  # Filter Cutoff (open)
    0x0A: 0,    # Filter Resonance
    0x0B: 0,    # EG Balance (AEG max)
    0x0C: 0,    # EG Attack
    0x0D: 64,   # EG Decay
    0x0E: 127,  # EG Sustain
    0x0F: 20,   # EG Release
    0x10: 4,    # Effect Type = Off (Thru)
    0x11: 0,    # Effect Depth
    0x12: 64,   # Effect Rate
}

CS_CC_TO_OFFSET: dict[int, int] = {
    78: 0x02,  # LFO Assign
    77: 0x03,  # LFO Depth
    76: 0x04,  # LFO Speed
    20: 0x05,  # Portamento
    80: 0x06,  # OSC Type
    81: 0x07,  # OSC Texture
    82: 0x08,  # OSC Mod
    74: 0x09,  # Filter Cutoff
    71: 0x0A,  # Filter Resonance
    83: 0x0B,  # EG Balance
    73: 0x0C,  # EG A
    75: 0x0D,  # EG D
    79: 0x0E,  # EG S
    72: 0x0F,  # EG R
    17: 0x10,  # Effect Type
    18: 0x11,  # Effect Depth
    19: 0x12,  # Effect Rate
}

CS_SYSTEM_META: dict[int, dict[str, Any]] = {
    0x00: {"control_kind": "range", "default": 0},
    0x01: {"control_kind": "range", "default": 0x10},
    0x02: {"control_kind": "range"},
    0x06: {"control_kind": "toggle", "default": 1, "enum_labels": {"0": "Off", "1": "On"}},
    0x07: {"control_kind": "range", "default": 0x40},
    0x08: {"control_kind": "range"},
    0x0B: {"control_kind": "toggle", "default": 0, "enum_labels": {"0": "FC3", "1": "FC4/5"}},
    0x0C: {"control_kind": "toggle", "default": 1, "enum_labels": {"0": "Off", "1": "On"}},
    0x0D: {"control_kind": "toggle", "default": 1, "enum_labels": {"0": "Off", "1": "On"}},
    0x0E: {"control_kind": "toggle", "default": 0, "enum_labels": {"0": "Off", "1": "On"}},
    0x0F: {"control_kind": "range", "default": 0x4C},  # +12 semitones per OM p.50
    0x14: {"control_kind": "toggle", "default": 1, "enum_labels": {"0": "Foot Volume", "1": "Sustain"}},
}

CS_OSC_PARAM_LABELS: dict[str, dict[str, str]] = {
    "0": {
        "name": "Multi-saw",
        "texture": "Sub-Osc Level",
        "mod": "Detune / Layer",
        "lfo_osc": "Osc Pitch (excl. Sub)",
    },
    "1": {
        "name": "Pulse",
        "texture": "Osc 2 Pitch",
        "mod": "Pulse Width",
        "lfo_osc": "Pulse Width Mod",
    },
    "2": {
        "name": "Oscillator Sync",
        "texture": "Osc 2 Tone / Pitch",
        "mod": "Osc 2 Pitch Mod",
        "lfo_osc": "Osc 2 Pitch",
    },
    "3": {
        "name": "Ring Modulation",
        "texture": "Osc 1 Pitch",
        "mod": "Osc 2 Pitch",
        "lfo_osc": "Osc 2 Pitch",
    },
    "4": {
        "name": "Frequency Modulation",
        "texture": "FM Depth",
        "mod": "Modulator Pitch",
        "lfo_osc": "FM Depth",
    },
}

CS_EFFECT_PARAM_LABELS: dict[str, dict[str, str]] = {
    "0": {"name": "Distortion", "depth": "Drive / Depth", "rate": "Tone"},
    "1": {"name": "Chorus / Flanger", "depth": "Depth", "rate": "Rate"},
    "2": {"name": "Phaser", "depth": "Depth", "rate": "Rate"},
    "3": {"name": "Delay", "depth": "Depth / Feedback", "rate": "Delay Time"},
    "4": {"name": "Off (Thru)", "depth": "Depth", "rate": "Rate"},
}


def build_cs_data(pdf_path: Path) -> dict[str, Any]:
    words = extract_page_words(pdf_path, 4)

    # Parse Control Change table (page 4 left column)
    cc_entries = parse_cc_table(words, y_min=130.0, y_max=395.0)
    cc_by_offset: dict[int, dict[str, Any]] = {}
    for entry in cc_entries:
        off = CS_CC_TO_OFFSET.get(entry["cc"])
        if off is not None:
            cc_by_offset[off] = entry

    # Parse System Parameter Table (page 4 right upper)
    sys_bounds = {
        "low": (340.0, 358.0),
        "size": (358.0, 371.0),
        "range": (371.0, 403.0),
        "name": (403.0, 451.0),
        "desc": (451.0, 505.0),
        "notes": (505.0, 565.0),
    }
    sys_raw = parse_param_table(
        words, y_min=111.0, y_max=430.0, x_bounds=sys_bounds, base_ah=0x00, base_am=0x00
    )
    sys_params = []
    for p in sys_raw:
        off = p["offset_in_block"]
        meta = CS_SYSTEM_META.get(off, {})
        item: dict[str, Any] = {
            "name": p["name"],
            "address": p["address"],
            "size": p["size"],
            "offset_in_block": off,
            "min": p["min"],
            "max": p["max"],
            "reserved": p["reserved"],
            "control_kind": meta.get("control_kind", "range"),
        }
        if "default" in meta:
            item["default"] = meta["default"]
        if "enum_labels" in meta:
            item["enum_labels"] = meta["enum_labels"]
        if p["description"]:
            item["description"] = p["description"]
        sys_params.append(item)

    # Parse Tone Generator Parameter Table (page 4 right lower)
    tg_bounds = {
        "low": (340.0, 358.0),
        "size": (358.0, 371.0),
        "range": (371.0, 396.0),
        "name": (396.0, 441.5),
        "desc": (441.5, 505.0),
        "notes": (505.0, 565.0),
    }
    tg_raw = parse_param_table(
        words, y_min=468.0, y_max=795.0, x_bounds=tg_bounds, base_ah=0x30, base_am=0x00
    )
    tg_params = []
    for p in tg_raw:
        off = p["offset_in_block"]
        enum_labels = CS_TG_ENUM_LABELS.get(off)
        if enum_labels is not None:
            control_kind = "enum"
        else:
            control_kind = "range"

        item = {
            "name": p["name"],
            "address": p["address"],
            "size": p["size"],
            "offset_in_block": off,
            "min": p["min"],
            "max": p["max"],
            "reserved": p["reserved"],
            "control_kind": control_kind,
        }
        if off in CS_TG_DEFAULTS:
            item["default"] = CS_TG_DEFAULTS[off]
        if enum_labels is not None:
            item["enum_labels"] = enum_labels
        if off in cc_by_offset:
            cc_info = cc_by_offset[off]
            item["midi_cc"] = cc_info["cc"]
            if len(cc_info["steps"]) > 1:
                stepped = []
                for step in cc_info["steps"]:
                    stepped.append({
                        "value": step["index"],
                        "label": enum_labels.get(str(step["index"]), step["label"])
                        if enum_labels
                        else step["label"],
                        "transmitted": step["transmitted"],
                        "recognized_min": step["recognized_min"],
                        "recognized_max": step["recognized_max"],
                    })
                item["cc_ranges"] = stepped
        if p["description"]:
            item["description"] = p["description"]
        if p["notes"]:
            item["notes"] = p["notes"]
        tg_params.append(item)

    return {
        "device": "Yamaha Reface CS",
        "source_manual": "docs/reface_en_dl_b0.pdf (pp. 2-5)",
        "manufacturer_id": YAMAHA_MANUFACTURER_ID,
        "group_id": [REFACE_GROUP_HIGH, REFACE_GROUP_LOW],
        "model_id": MODEL_ID_CS,
        "blocks": {
            "system": {
                "base_address": [0x00, 0x00, 0x00],
                "data_size": 32,
                "bulk_byte_count": 0x0024,
            },
            "bulk_header": {
                "base_address": [0x0E, 0x0F, 0x00],
                "data_size": 0,
                "bulk_byte_count": 0x0004,
            },
            "tone_generator": {
                "base_address": [0x30, 0x00, 0x00],
                "data_size": 22,
                "bulk_byte_count": 0x001A,
            },
            "bulk_footer": {
                "base_address": [0x0F, 0x0F, 0x00],
                "data_size": 0,
                "bulk_byte_count": 0x0004,
            },
        },
        "system_parameters": sys_params,
        "tone_generator_parameters": tg_params,
        "osc_type_labels": CS_OSC_PARAM_LABELS,
        "effect_type_labels": CS_EFFECT_PARAM_LABELS,
    }


# ---------------------------------------------------------------------------
# Reface DX enrichment
# ---------------------------------------------------------------------------

DX_SYSTEM_META: dict[int, dict[str, Any]] = {
    0x00: {"control_kind": "range", "default": 0},
    0x01: {"control_kind": "range", "default": 0x10},
    0x02: {"control_kind": "range"},
    0x06: {"control_kind": "toggle", "default": 1, "enum_labels": {"0": "Off", "1": "On"}},
    0x07: {"control_kind": "range", "default": 0x40},
    0x08: {"control_kind": "range"},
    0x0A: {"control_kind": "range", "default": 28},
    0x0B: {"control_kind": "toggle", "default": 0, "enum_labels": {"0": "FC3", "1": "FC4/5"}},
    0x0C: {"control_kind": "toggle", "default": 1, "enum_labels": {"0": "Off", "1": "On"}},
    0x0D: {"control_kind": "toggle", "default": 1, "enum_labels": {"0": "Off", "1": "On"}},
    0x0E: {"control_kind": "toggle", "default": 0, "enum_labels": {"0": "Off", "1": "On"}},
}

DX_EFFECT_TYPES: dict[str, dict[str, str]] = {
    "0": {"code": "THRU", "name": "Thru (Off)", "param1": "Param 1", "param2": "Param 2"},
    "1": {"code": "DIST", "name": "Distortion", "param1": "Drive", "param2": "Tone"},
    "2": {"code": "T.WAH", "name": "Touch Wah", "param1": "Sensitivity", "param2": "Resonance"},
    "3": {"code": "CHO", "name": "Chorus", "param1": "Depth", "param2": "Rate"},
    "4": {"code": "FLA", "name": "Flanger", "param1": "Depth", "param2": "Rate"},
    "5": {"code": "PHA", "name": "Phaser", "param1": "Depth", "param2": "Rate"},
    "6": {"code": "DLY", "name": "Delay", "param1": "Depth", "param2": "Time"},
    "7": {"code": "REV", "name": "Reverb", "param1": "Depth", "param2": "Time"},
}

DX_COMMON_ENUM_LABELS: dict[int, dict[str, str]] = {
    0x0D: {"0": "Poly", "1": "Mono-Full", "2": "Mono-Legato"},
    0x10: {str(i): f"ALGO {i + 1}" for i in range(12)},
    0x11: {
        "0": "Sine",
        "1": "Triangle",
        "2": "Saw Up",
        "3": "Saw Down",
        "4": "Square",
        "5": "Sample & Hold 8",
        "6": "Sample & Hold",
    },
    0x1D: {k: v["name"] for k, v in DX_EFFECT_TYPES.items()},
    0x20: {k: v["name"] for k, v in DX_EFFECT_TYPES.items()},
}

# Reface DX "Init Voice" defaults (sine wave on Op 1, Algo 12 / or Algo 1 with Op 1 carrier)
DX_COMMON_DEFAULTS: dict[int, int] = {
    0x00: ord("I"),
    0x01: ord("n"),
    0x02: ord("i"),
    0x03: ord("t"),
    0x04: ord(" "),
    0x05: ord("V"),
    0x06: ord("o"),
    0x07: ord("i"),
    0x08: ord("c"),
    0x09: ord("e"),
    0x0C: 0x40,  # Transpose 0
    0x0D: 0,     # Poly
    0x0E: 0,     # Portamento Time
    0x0F: 0x42,  # Pitch Bend Range +2 semitones
    0x10: 0,     # Algorithm 1 (index 0)
    0x11: 0,     # LFO Wave = Sine
    0x12: 35,    # LFO Speed
    0x13: 0,     # LFO Delay
    0x14: 0,     # LFO PMD
    0x15: 127,   # Pitch EG R1
    0x16: 127,   # Pitch EG R2
    0x17: 127,   # Pitch EG R3
    0x18: 127,   # Pitch EG R4
    0x19: 0x40,  # Pitch EG L1 (0)
    0x1A: 0x40,  # Pitch EG L2 (0)
    0x1B: 0x40,  # Pitch EG L3 (0)
    0x1C: 0x40,  # Pitch EG L4 (0)
    0x1D: 0,     # Effect 1 Type = Thru
    0x1E: 64,    # Effect 1 Param 1
    0x1F: 64,    # Effect 1 Param 2
    0x20: 0,     # Effect 2 Type = Thru
    0x21: 64,    # Effect 2 Param 1
    0x22: 64,    # Effect 2 Param 2
}

DX_OP_ENUM_LABELS: dict[int, dict[str, str]] = {
    0x00: {"0": "Off", "1": "On"},
    0x0C: {"0": "-Linear", "1": "-Exponential", "2": "+Exponential", "3": "+Linear"},
    0x0D: {"0": "-Linear", "1": "-Exponential", "2": "+Exponential", "3": "+Linear"},
    0x0F: {"0": "Off", "1": "On"},
    0x10: {"0": "Off", "1": "On"},
    0x14: {"0": "Sawtooth", "1": "Square"},
    0x15: {"0": "Ratio", "1": "Fixed (Hz)"},
}

DX_OP_DEFAULTS: dict[int, int] = {
    0x00: 1,     # OP On
    0x01: 127,   # EG R1 (instant attack)
    0x02: 127,   # EG R2
    0x03: 127,   # EG R3
    0x04: 80,    # EG R4 (moderate release)
    0x05: 127,   # EG L1
    0x06: 127,   # EG L2
    0x07: 127,   # EG L3
    0x08: 0,     # EG L4
    0x09: 0,     # KSC-R
    0x0A: 0,     # KSC-L Left Depth
    0x0B: 0,     # KSC-L Right Depth
    0x0C: 0,     # KSC-L Left Curve
    0x0D: 0,     # KSC-L Right Curve
    0x0E: 0,     # LFO AMD
    0x0F: 1,     # LFO PMD On
    0x10: 1,     # PEG On
    0x11: 0,     # Velocity Sensitivity
    0x12: 0,     # Output Level (Op 1 overridden to 127 in Init Voice)
    0x13: 0,     # Feedback Level
    0x14: 0,     # Feedback Type = Sawtooth
    0x15: 0,     # Freq Mode = Ratio
    0x16: 1,     # Freq Coarse = 1.00
    0x17: 0,     # Freq Fine = .00
    0x18: 0x40,  # Detune = 0 (-64..+63 centered at 64)
}

# Mapping of DX front-panel CCs to block target + offset
DX_CC_TARGETS: dict[int, tuple[str, int | None, int]] = {
    80: ("voice_common", None, 0x10),  # Algorithm
    # Op 1 (p = 0)
    85: ("operator", 0, 0x12),
    86: ("operator", 0, 0x13),
    87: ("operator", 0, 0x14),
    88: ("operator", 0, 0x15),
    89: ("operator", 0, 0x16),
    90: ("operator", 0, 0x17),
    # Op 2 (p = 1)
    102: ("operator", 1, 0x12),
    103: ("operator", 1, 0x13),
    104: ("operator", 1, 0x14),
    105: ("operator", 1, 0x15),
    106: ("operator", 1, 0x16),
    107: ("operator", 1, 0x17),
    # Op 3 (p = 2)
    108: ("operator", 2, 0x12),
    109: ("operator", 2, 0x13),
    110: ("operator", 2, 0x14),
    111: ("operator", 2, 0x15),
    112: ("operator", 2, 0x16),
    113: ("operator", 2, 0x17),
    # Op 4 (p = 3)
    114: ("operator", 3, 0x12),
    115: ("operator", 3, 0x13),
    116: ("operator", 3, 0x14),
    117: ("operator", 3, 0x15),
    118: ("operator", 3, 0x16),
    119: ("operator", 3, 0x17),
}


def build_dx_data(pdf_path: Path) -> dict[str, Any]:
    words_p8 = extract_page_words(pdf_path, 8)
    words_p9 = extract_page_words(pdf_path, 9)

    # 1. Control Change table (page 8 left column)
    cc_raw = parse_cc_table(words_p8, y_min=130.0, y_max=575.0)
    cc_table: list[dict[str, Any]] = []
    for entry in cc_raw:
        cc_num = entry["cc"]
        if cc_num not in DX_CC_TARGETS:
            raise RuntimeError(f"Unexpected DX CC {cc_num} ({entry['name']})")
        block, op_idx, offset = DX_CC_TARGETS[cc_num]
        if block == "voice_common":
            addr = [0x30, 0x00, offset]
        else:
            assert op_idx is not None
            addr = [0x31, op_idx, offset]
        cc_item: dict[str, Any] = {
            "cc": cc_num,
            "name": entry["name"],
            "block": block,
            "operator": op_idx,
            "address": addr,
            "offset_in_block": offset,
        }
        if len(entry["steps"]) > 1:
            cc_item["cc_ranges"] = [
                {
                    "value": s["index"],
                    "label": s["label"],
                    "transmitted": s["transmitted"],
                    "recognized_min": s["recognized_min"],
                    "recognized_max": s["recognized_max"],
                }
                for s in entry["steps"]
            ]
        elif entry["steps"]:
            s0 = entry["steps"][0]
            cc_item["min"] = s0["recognized_min"]
            cc_item["max"] = s0["recognized_max"]
        cc_table.append(cc_item)

    # 2. System Parameter Table (page 8 right lower)
    sys_bounds = {
        "low": (340.0, 358.0),
        "size": (358.0, 371.0),
        "range": (371.0, 403.0),
        "name": (403.0, 451.0),
        "desc": (451.0, 505.0),
        "notes": (505.0, 565.0),
    }
    sys_raw = parse_param_table(
        words_p8, y_min=380.0, y_max=765.0, x_bounds=sys_bounds, base_ah=0x00, base_am=0x00
    )
    sys_params = []
    for p in sys_raw:
        off = p["offset_in_block"]
        meta = DX_SYSTEM_META.get(off, {})
        item: dict[str, Any] = {
            "name": p["name"],
            "address": p["address"],
            "size": p["size"],
            "offset_in_block": off,
            "min": p["min"],
            "max": p["max"],
            "reserved": p["reserved"],
            "control_kind": meta.get("control_kind", "range"),
        }
        if "default" in meta:
            item["default"] = meta["default"]
        if "enum_labels" in meta:
            item["enum_labels"] = meta["enum_labels"]
        if p["description"]:
            item["description"] = p["description"]
        sys_params.append(item)

    # 3. Voice Common Parameter Table (page 9 left column)
    common_bounds = {
        "low": (74.0, 91.0),
        "size": (91.0, 105.0),
        "range": (105.0, 129.0),
        "name": (129.0, 174.0),
        "desc": (174.0, 232.0),
        "notes": (232.0, 290.0),
    }
    common_raw = parse_param_table(
        words_p9, y_min=92.0, y_max=810.0, x_bounds=common_bounds, base_ah=0x30, base_am=0x00
    )
    common_params = []
    for p in common_raw:
        off = p["offset_in_block"]
        enum_labels = DX_COMMON_ENUM_LABELS.get(off)
        control_kind = "enum" if enum_labels is not None else "range"
        item = {
            "name": p["name"],
            "address": p["address"],
            "size": p["size"],
            "offset_in_block": off,
            "min": p["min"],
            "max": p["max"],
            "reserved": p["reserved"],
            "control_kind": control_kind,
        }
        if off in DX_COMMON_DEFAULTS:
            item["default"] = DX_COMMON_DEFAULTS[off]
        if enum_labels is not None:
            item["enum_labels"] = enum_labels
        if off == 0x10:
            item["midi_cc"] = 80
        if p["description"]:
            item["description"] = p["description"]
        if p["notes"]:
            item["notes"] = p["notes"]
        common_params.append(item)

    # 4. Operator Parameter Table template (page 9 right upper)
    op_bounds = {
        "low": (340.0, 358.0),
        "size": (358.0, 371.0),
        "range": (371.0, 396.0),
        "name": (396.0, 449.0),
        "desc": (449.0, 515.0),
        "notes": (515.0, 565.0),
    }
    op_raw = parse_param_table(
        words_p9, y_min=103.0, y_max=545.0, x_bounds=op_bounds, base_ah=0x31, base_am=0x00
    )
    op_params = []
    for p in op_raw:
        off = p["offset_in_block"]
        enum_labels = DX_OP_ENUM_LABELS.get(off)
        if enum_labels is not None:
            control_kind = "toggle" if len(enum_labels) == 2 else "enum"
        else:
            control_kind = "range"
        item = {
            "name": p["name"],
            "address_template": [0x31, "op", off],
            "address": p["address"],
            "size": p["size"],
            "offset_in_block": off,
            "min": p["min"],
            "max": p["max"],
            "reserved": p["reserved"],
            "control_kind": control_kind,
        }
        if off in DX_OP_DEFAULTS:
            item["default"] = DX_OP_DEFAULTS[off]
        if enum_labels is not None:
            item["enum_labels"] = enum_labels
        if p["description"]:
            item["description"] = p["description"]
        op_params.append(item)

    return {
        "device": "Yamaha Reface DX",
        "source_manual": "docs/reface_en_dl_b0.pdf (pp. 6-10)",
        "manufacturer_id": YAMAHA_MANUFACTURER_ID,
        "group_id": [REFACE_GROUP_HIGH, REFACE_GROUP_LOW],
        "model_id": MODEL_ID_DX,
        "blocks": {
            "system": {
                "base_address": [0x00, 0x00, 0x00],
                "data_size": 32,
                "bulk_byte_count": 0x0024,
            },
            "bulk_header": {
                "base_address": [0x0E, 0x0F, 0x00],
                "data_size": 0,
                "bulk_byte_count": 0x0004,
            },
            "voice_common": {
                "base_address": [0x30, 0x00, 0x00],
                "data_size": 38,
                "bulk_byte_count": 0x002A,
            },
            "operator": {
                "base_address_template": [0x31, "op", 0x00],
                "operator_count": 4,
                "data_size": 28,
                "bulk_byte_count": 0x0020,
            },
            "bulk_footer": {
                "base_address": [0x0F, 0x0F, 0x00],
                "data_size": 0,
                "bulk_byte_count": 0x0004,
            },
        },
        "program_change_banks": [
            {"bank": 1, "program_min": 0, "program_max": 7, "label": "Bank 1-1 .. 1-8"},
            {"bank": 2, "program_min": 8, "program_max": 15, "label": "Bank 2-1 .. 2-8"},
            {"bank": 3, "program_min": 16, "program_max": 23, "label": "Bank 3-1 .. 3-8"},
            {"bank": 4, "program_min": 24, "program_max": 31, "label": "Bank 4-1 .. 4-8"},
        ],
        "system_parameters": sys_params,
        "voice_common_parameters": common_params,
        "operator_parameters": op_params,
        "control_changes": cc_table,
        "effect_types": DX_EFFECT_TYPES,
    }


# ---------------------------------------------------------------------------
# Reface DX 12 FM Algorithms (4-operator topologies + normalized coordinates)
# ---------------------------------------------------------------------------

def build_dx_algorithms() -> dict[str, Any]:
    """Build all 12 Reface DX 4-operator FM topologies with vector layout coordinates.

    Operator indices are 1-based (1..=4). Coordinates (x, y) are normalized in [0.0, 1.0],
    with y=0.0 at top (modulators) and y=1.0 at bottom (carriers).
    Note: On Reface DX, EVERY operator has its own independent self-feedback loop.
    """
    algorithms = [
        {
            "id": 1,
            "name": "ALGO 1",
            "description": "4-op serial stack (4->3->2->1)",
            "carriers": [1],
            "edges": [[4, 3], [3, 2], [2, 1]],
            "layout": {
                "4": [0.50, 0.12],
                "3": [0.50, 0.37],
                "2": [0.50, 0.62],
                "1": [0.50, 0.87],
            },
        },
        {
            "id": 2,
            "name": "ALGO 2",
            "description": "Dual mods into 2-op stack ((3+4)->2->1)",
            "carriers": [1],
            "edges": [[4, 2], [3, 2], [2, 1]],
            "layout": {
                "3": [0.30, 0.18],
                "4": [0.70, 0.18],
                "2": [0.50, 0.52],
                "1": [0.50, 0.85],
            },
        },
        {
            "id": 3,
            "name": "ALGO 3",
            "description": "2-op stack + parallel mod into carrier ((4->3)+2->1)",
            "carriers": [1],
            "edges": [[4, 3], [3, 1], [2, 1]],
            "layout": {
                "4": [0.70, 0.18],
                "2": [0.30, 0.52],
                "3": [0.70, 0.52],
                "1": [0.50, 0.85],
            },
        },
        {
            "id": 4,
            "name": "ALGO 4",
            "description": "Diamond branch (4->(2,3)->1)",
            "carriers": [1],
            "edges": [[4, 2], [4, 3], [2, 1], [3, 1]],
            "layout": {
                "4": [0.50, 0.18],
                "2": [0.28, 0.52],
                "3": [0.72, 0.52],
                "1": [0.50, 0.85],
            },
        },
        {
            "id": 5,
            "name": "ALGO 5",
            "description": "3 parallel modulators into 1 carrier ((2+3+4)->1)",
            "carriers": [1],
            "edges": [[2, 1], [3, 1], [4, 1]],
            "layout": {
                "2": [0.20, 0.25],
                "3": [0.50, 0.25],
                "4": [0.80, 0.25],
                "1": [0.50, 0.80],
            },
        },
        {
            "id": 6,
            "name": "ALGO 6",
            "description": "3-op stack + standalone carrier ((3->2->1) + 4)",
            "carriers": [1, 4],
            "edges": [[3, 2], [2, 1]],
            "layout": {
                "3": [0.32, 0.18],
                "2": [0.32, 0.52],
                "1": [0.32, 0.85],
                "4": [0.72, 0.85],
            },
        },
        {
            "id": 7,
            "name": "ALGO 7",
            "description": "Dual-mod carrier + standalone carrier (((2+3)->1) + 4)",
            "carriers": [1, 4],
            "edges": [[2, 1], [3, 1]],
            "layout": {
                "2": [0.20, 0.28],
                "3": [0.50, 0.28],
                "1": [0.35, 0.80],
                "4": [0.80, 0.80],
            },
        },
        {
            "id": 8,
            "name": "ALGO 8",
            "description": "Two independent 2-op stacks ((2->1) + (4->3))",
            "carriers": [1, 3],
            "edges": [[2, 1], [4, 3]],
            "layout": {
                "2": [0.30, 0.28],
                "4": [0.70, 0.28],
                "1": [0.30, 0.80],
                "3": [0.70, 0.80],
            },
        },
        {
            "id": 9,
            "name": "ALGO 9",
            "description": "1 mod on carrier 1 + 2 standalone carriers ((4->1) + 2 + 3)",
            "carriers": [1, 2, 3],
            "edges": [[4, 1]],
            "layout": {
                "4": [0.22, 0.28],
                "1": [0.22, 0.80],
                "2": [0.52, 0.80],
                "3": [0.82, 0.80],
            },
        },
        {
            "id": 10,
            "name": "ALGO 10",
            "description": "Shared mod on 2 carriers + standalone carrier ((4->(1,2)) + 3)",
            "carriers": [1, 2, 3],
            "edges": [[4, 1], [4, 2]],
            "layout": {
                "4": [0.36, 0.28],
                "1": [0.20, 0.80],
                "2": [0.52, 0.80],
                "3": [0.82, 0.80],
            },
        },
        {
            "id": 11,
            "name": "ALGO 11",
            "description": "Shared mod driving all 3 carriers (4->(1,2,3))",
            "carriers": [1, 2, 3],
            "edges": [[4, 1], [4, 2], [4, 3]],
            "layout": {
                "4": [0.50, 0.28],
                "1": [0.20, 0.80],
                "2": [0.50, 0.80],
                "3": [0.80, 0.80],
            },
        },
        {
            "id": 12,
            "name": "ALGO 12",
            "description": "All 4 operators as independent carriers (1 + 2 + 3 + 4)",
            "carriers": [1, 2, 3, 4],
            "edges": [],
            "layout": {
                "1": [0.16, 0.72],
                "2": [0.39, 0.72],
                "3": [0.61, 0.72],
                "4": [0.84, 0.72],
            },
        },
    ]

    return {
        "device": "Yamaha Reface DX",
        "operator_count": 4,
        "all_operators_have_feedback": True,
        "algorithms": algorithms,
    }


def write_json(path: Path, payload: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    text = json.dumps(payload, indent=2, ensure_ascii=False) + "\n"
    path.write_text(text, encoding="utf-8")


def main(argv: list[str] | None = None) -> int:
    repo_root = Path(__file__).resolve().parent.parent
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--pdf",
        type=Path,
        default=repo_root / "docs" / "reface_en_dl_b0.pdf",
        help="Path to Yamaha Reface Data List PDF",
    )
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=repo_root / "data" / "reface",
        help="Output directory for generated JSON files",
    )
    args = parser.parse_args(argv)

    if not args.pdf.exists():
        raise FileNotFoundError(f"Missing PDF manual: {args.pdf}")

    cs_data = build_cs_data(args.pdf)
    dx_data = build_dx_data(args.pdf)
    dx_algos = build_dx_algorithms()

    write_json(args.out_dir / "cs_params.json", cs_data)
    write_json(args.out_dir / "dx_params.json", dx_data)
    write_json(args.out_dir / "dx_algorithms.json", dx_algos)

    print(
        f"Generated {args.out_dir / 'cs_params.json'} "
        f"({len(cs_data['system_parameters'])} system, {len(cs_data['tone_generator_parameters'])} TG entries)"
    )
    print(
        f"Generated {args.out_dir / 'dx_params.json'} "
        f"({len(dx_data['system_parameters'])} system, {len(dx_data['voice_common_parameters'])} common, "
        f"{len(dx_data['operator_parameters'])} operator, {len(dx_data['control_changes'])} CCs)"
    )
    print(
        f"Generated {args.out_dir / 'dx_algorithms.json'} "
        f"({len(dx_algos['algorithms'])} FM algorithms)"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
