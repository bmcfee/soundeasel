#!/usr/bin/env python3
"""Extract Chapter 8 (Appendix) data from the Roland SC-88Pro Owner's Manual PDF.

Generates deterministic, version-controlled JSON files under data/sc88pro/:
  - tones.json     : Preset tones across SC-88Pro (Native), SC-88, and SC-55 maps
                     (including CM-64 Sound Map banks under SC-55 map)
  - drums.json     : Preset drum sets across all maps + default GS drum note names
  - efx.json       : All 64 Insertion Effect (EFX) algorithms + Effect Data Tables
  - gs_params.json : Roland GS Parameter Address Map (Reverb, Chorus, Delay, EQ,
                     EFX 40 03 00..1F, Patch Part 40 1x/2x/4x xx, Drum Part 41 xx xx)

Requires standard-library Python 3 plus poppler's `pdftotext` and MuPDF's `mutool`.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import Any

XHTML_NS = {"x": "http://www.w3.org/1999/xhtml"}

# PDF page offset: printed page N == PDF page N + 2
PDF_OFFSET = 2

# Bank Select LSB (CC#32) mapping per SC-88Pro manual p.199 (40 4x 00)
MAP_TO_BANK_LSB = {
    "sc88pro": 3,
    "sc88": 2,
    "sc55": 1,
}


# ---------------------------------------------------------------------------
# PDF extraction helpers
# ---------------------------------------------------------------------------

def run_pdftotext_bbox(pdf_path: Path, start_page: int, end_page: int) -> list[ET.Element]:
    """Return XML <page> elements from `pdftotext -bbox-layout`."""
    cmd = [
        "pdftotext",
        "-f", str(start_page),
        "-l", str(end_page),
        "-bbox-layout",
        str(pdf_path),
        "-",
    ]
    out = subprocess.check_output(cmd, text=True)
    root = ET.fromstring(out)
    return root.findall(".//x:page", XHTML_NS)


def run_mutool_stext(pdf_path: Path, page_spec: str) -> list[ET.Element]:
    """Return XML <page> elements from `mutool draw -F stext` (preserves font bolding)."""
    cmd = [
        "mutool",
        "draw",
        "-F", "stext",
        str(pdf_path),
        page_spec,
    ]
    out = subprocess.check_output(cmd, text=True, stderr=subprocess.DEVNULL)
    xml_start = out.index("<?xml")
    root = ET.fromstring(out[xml_start:])
    return root.findall("page")


def page_words(page: ET.Element) -> list[tuple[float, float, float, float, str]]:
    """Extract (xMin, yMin, xMax, yMax, text) tuples for all words on a bbox page."""
    result: list[tuple[float, float, float, float, str]] = []
    for w in page.findall(".//x:word", XHTML_NS):
        txt = w.text or ""
        if txt:
            result.append((
                float(w.attrib["xMin"]),
                float(w.attrib["yMin"]),
                float(w.attrib["xMax"]),
                float(w.attrib["yMax"]),
                txt,
            ))
    return result


def join_words_smart(words: list[tuple[float, float, float, float, str]], tight_gap: float = 1.0) -> str:
    """Join horizontally ordered words, merging tight kerning splits (gap < tight_gap)."""
    if not words:
        return ""
    ordered = sorted(words, key=lambda w: w[0])
    parts = [ordered[0][4]]
    prev_x1 = ordered[0][2]
    for w in ordered[1:]:
        gap = w[0] - prev_x1
        if gap < tight_gap:
            parts[-1] += w[4]
        else:
            parts.append(w[4])
        prev_x1 = w[2]
    return " ".join(parts).strip()


def group_rows_by_y(
    items: list[tuple[Any, ...]],
    y_index: int = 1,
    x_index: int = 0,
    tol: float = 2.5,
) -> list[list[tuple[Any, ...]]]:
    """Group items into horizontal rows using y tolerance."""
    ordered = sorted(items, key=lambda it: (it[y_index], it[x_index]))
    rows: list[list[tuple[Any, ...]]] = []
    for item in ordered:
        if not rows or abs(item[y_index] - rows[-1][0][y_index]) > tol:
            rows.append([item])
        else:
            rows[-1].append(item)
    for r in rows:
        r.sort(key=lambda it: it[x_index])
    return rows


# ---------------------------------------------------------------------------
# 1. Tones extraction (printed pp. 154-162 -> PDF pp. 156-164)
# ---------------------------------------------------------------------------

def _parse_voices_and_remarks(text: str) -> tuple[int, bool, bool, bool]:
    """Parse Voices column e.g. '1#', '2 * +', '1+' -> (voices, hash, star, plus)."""
    m = re.search(r"([12])", text)
    if not m:
        raise ValueError(f"Could not parse voices count from {text!r}")
    voices = int(m.group(1))
    return voices, ("#" in text), ("*" in text), ("+" in text)


def _clean_tone_name(raw_name: str) -> tuple[str, bool]:
    """Clean tone name and detect trailing ':' legato marker."""
    name = raw_name.strip()
    legato = False
    if name.endswith(":"):
        legato = True
        name = name[:-1].rstrip()
    return name, legato


def extract_tones(pdf_path: Path) -> dict[str, Any]:
    """Extract all preset tones from Chapter 8 Instrument list (pp. 154-162)."""
    pages_main = run_pdftotext_bbox(pdf_path, 154 + PDF_OFFSET, 161 + PDF_OFFSET)
    tones: list[dict[str, Any]] = []

    cur_category: str | None = None
    cur_pc_1based: int | None = None

    for pidx, page in enumerate(pages_main):
        printed_page = 154 + pidx
        words = page_words(page)
        pc_headers = sorted([w for w in words if w[4] == "PC" and w[1] < 100.0], key=lambda w: w[0])
        footnote_pcs = [w[1] for w in words if w[4] == "PC" and w[1] > 600.0]
        y_limit = min(footnote_pcs) - 5.0 if footnote_pcs else 780.0

        for hi, ph in enumerate(pc_headers):
            x0 = ph[0]
            x_end = pc_headers[hi + 1][0] - 2.0 if hi + 1 < len(pc_headers) else 595.0
            hwords = sorted(
                [w for w in words if abs(w[1] - ph[1]) < 2.0 and x0 - 2.0 <= w[0] < x_end],
                key=lambda w: w[0],
            )
            voices_xs = [w[0] for w in hwords if w[4] == "Voices"]
            cc00_x = [w[0] for w in hwords if w[4] == "CC00"][0]
            nat_x = [w[0] for w in hwords if w[4] == "Native"][0]
            s88_x = [w[0] for w in hwords if w[4] == "SC88"][0]
            s55_x = [w[0] for w in hwords if w[4] == "SC55"][0]
            v1_x, v2_x, v3_x = voices_xs[0], voices_xs[1], voices_xs[2]

            hw = [w for w in words if x0 - 2.0 <= w[0] < x_end and 65.0 <= w[1] < y_limit]
            rows = group_rows_by_y(hw, tol=2.5)

            for row in rows:
                row_txt = " ".join(w[4] for w in row)
                if row_txt.startswith("PC CC00"):
                    continue

                cc_words = [w for w in row if cc00_x - 3.0 <= w[0] < nat_x - 2.0]
                if not cc_words:
                    cur_category = join_words_smart(row)
                    continue

                if cur_category is None:
                    raise RuntimeError(f"Tone row before category on p.{printed_page}: {row_txt}")

                pc_words = [w for w in row if x0 - 2.0 <= w[0] < cc00_x - 2.0]
                if pc_words:
                    cur_pc_1based = int(pc_words[0][4])
                if cur_pc_1based is None:
                    raise RuntimeError(f"Tone row before PC on p.{printed_page}: {row_txt}")

                program = cur_pc_1based - 1
                bank_msb = int(cc_words[0][4])

                col_specs = [
                    ("sc88pro", nat_x - 2.0, v1_x - 1.0, s88_x - 1.0),
                    ("sc88", s88_x - 1.0, v2_x - 1.0, s55_x - 1.0),
                    ("sc55", s55_x - 1.0, v3_x - 1.0, x_end),
                ]
                for map_name, name_x0, v_x0, v_x1 in col_specs:
                    name_ws = [w for w in row if name_x0 <= w[0] < v_x0]
                    v_ws = [w for w in row if v_x0 <= w[0] < v_x1]
                    raw_name = join_words_smart(name_ws)
                    if not raw_name or raw_name == "-----":
                        continue
                    v_txt = " ".join(w[4] for w in v_ws)
                    voices, has_hash, has_star, has_plus = _parse_voices_and_remarks(v_txt)
                    clean_name, legato = _clean_tone_name(raw_name)

                    same_as_map: str | None = None
                    if map_name == "sc88pro" and has_hash:
                        same_as_map = "sc88"
                    elif map_name == "sc88" and has_star:
                        same_as_map = "sc55"

                    tones.append({
                        "map": map_name,
                        "bank_msb": bank_msb,
                        "bank_lsb": MAP_TO_BANK_LSB[map_name],
                        "program": program,
                        "name": clean_name,
                        "instrument_category": cur_category,
                        "voices": voices,
                        "legato": legato,
                        "percussive": has_plus,
                        "same_as_map": same_as_map,
                        "is_unique_sound": same_as_map is None,
                    })

    # Page 162 (PDF p.164): SC-55 MAP (CM-64 Sound Map), CC00=126 (aliases) & CC00=127 (unique LA tones)
    page_cm64 = run_pdftotext_bbox(pdf_path, 162 + PDF_OFFSET, 162 + PDF_OFFSET)[0]
    cm_words = page_words(page_cm64)
    cm_pcs = sorted([w for w in cm_words if w[4] == "PC"], key=lambda w: w[0])

    for ci, ph in enumerate(cm_pcs):
        x0 = ph[0]
        x_end = cm_pcs[ci + 1][0] - 2.0 if ci + 1 < len(cm_pcs) else 595.0
        hwords = sorted(
            [w for w in cm_words if abs(w[1] - ph[1]) < 2.0 and x0 - 2.0 <= w[0] < x_end],
            key=lambda w: w[0],
        )
        cc00_x = [w[0] for w in hwords if w[4] == "CC00"][0]
        no_x = [w[0] for w in hwords if w[4] == "No."][0]
        # Instrument data is left-aligned ~25pt right of cc00_x (header 'Instrument' is centered further right)
        inst_x0 = cc00_x + 18.0

        cw = [w for w in cm_words if x0 - 2.0 <= w[0] < x_end and ph[1] + 5.0 <= w[1] < 780.0]
        for row in group_rows_by_y(cw, tol=2.5):
            pc_ws = [w for w in row if x0 - 2.0 <= w[0] < cc00_x - 2.0]
            cc_ws = [w for w in row if cc00_x - 2.0 <= w[0] < inst_x0]
            if not pc_ws or not cc_ws:
                continue
            program = int(pc_ws[0][4]) - 1
            bank_msb = int(cc_ws[0][4])
            name_ws = [w for w in row if inst_x0 <= w[0] < no_x - 2.0]
            v_ws = [w for w in row if no_x - 2.0 <= w[0] < x_end]
            raw_name = join_words_smart(name_ws)
            v_txt = " ".join(w[4] for w in v_ws)
            voices, _, _, has_plus = _parse_voices_and_remarks(v_txt)
            clean_name, legato = _clean_tone_name(raw_name)

            # CC00=126 are CM-64 PCM aliases to SC-55 instruments; CC00=127 are the 128 unique MT-32/CM-64 LA sounds
            same_as_map = "sc55" if bank_msb == 126 else None
            tones.append({
                "map": "sc55",
                "bank_msb": bank_msb,
                "bank_lsb": MAP_TO_BANK_LSB["sc55"],
                "program": program,
                "name": clean_name,
                "instrument_category": "CM-64",
                "voices": voices,
                "legato": legato,
                "percussive": has_plus,
                "same_as_map": same_as_map,
                "is_unique_sound": bank_msb == 127,
            })

    map_order = {"sc88pro": 0, "sc88": 1, "sc55": 2}
    tones.sort(key=lambda t: (map_order[t["map"]], t["program"], t["bank_msb"]))

    unique_count = sum(1 for t in tones if t["is_unique_sound"])
    by_map = {
        m: sum(1 for t in tones if t["map"] == m)
        for m in ("sc88pro", "sc88", "sc55")
    }
    return {
        "device": "Roland SC-88Pro",
        "source": "docs/SC-88PRO_OM.pdf",
        "source_pages": "154-162",
        "counts": {
            "total_entries": len(tones),
            "unique_sounds": unique_count,
            "by_map": by_map,
        },
        "tones": tones,
    }


# ---------------------------------------------------------------------------
# 2. Drum sets & default GS drum note names (printed pp. 163-164, 170)
# ---------------------------------------------------------------------------

def _parse_drum_note_cell(raw_text: str) -> tuple[str, int, int | None, str | None]:
    """Parse drum note entry -> (clean_name, voices, exc_group, source_tag)."""
    txt = raw_text.strip()
    source_tag: str | None = None
    m_src = re.match(r"^\[(88|55)\]\s*(.+)$", txt)
    if m_src:
        source_tag = f"sc{m_src.group(1)}"
        txt = m_src.group(2).strip()

    exc_group: int | None = None
    m_exc = re.search(r"\[EXC(\d+)\]", txt)
    if m_exc:
        exc_group = int(m_exc.group(1))
        txt = re.sub(r"\s*\[EXC\d+\]", "", txt).strip()

    voices = 1
    if txt.endswith("*"):
        voices = 2
        txt = txt[:-1].strip()

    return txt, voices, exc_group, source_tag


def extract_drums(pdf_path: Path) -> dict[str, Any]:
    """Extract preset drum sets (p.163) and default GS STANDARD 1 note names (p.164, p.170)."""
    # Page 163 (PDF p.165): Drum set overview table
    page_list = run_pdftotext_bbox(pdf_path, 163 + PDF_OFFSET, 163 + PDF_OFFSET)[0]
    words = page_words(page_list)

    pc_hdr = [w for w in words if w[4] == "PC"][0]
    hdr_row = sorted([w for w in words if abs(w[1] - pc_hdr[1]) < 2.5], key=lambda w: w[0])
    nat_x = [w[0] for w in hdr_row if w[4] == "Native"][0]
    s88_x = [w[0] for w in hdr_row if w[4].startswith("SC-88")][0]
    s55_x = [w[0] for w in hdr_row if w[4].startswith("SC-55")][0]

    # Rows between header and footnotes ('# : Same as...')
    fn_ys = [w[1] for w in words if w[4] == "#" and w[0] < nat_x + 30.0]
    y_end = min(fn_ys) - 5.0 if fn_ys else 550.0
    table_ws = [w for w in words if pc_hdr[1] + 5.0 <= w[1] < y_end]

    drum_sets: list[dict[str, Any]] = []
    for row in group_rows_by_y(table_ws, tol=3.0):
        pc_ws = [w for w in row if pc_hdr[0] - 5.0 <= w[0] < nat_x - 5.0]
        if not pc_ws or not pc_ws[0][4].isdigit():
            continue
        program = int(pc_ws[0][4]) - 1

        nat_ws = [w for w in row if nat_x - 5.0 <= w[0] < s88_x - 5.0]
        s88_ws = [w for w in row if s88_x - 5.0 <= w[0] < s55_x - 5.0]
        s55_ws = [w for w in row if s55_x - 5.0 <= w[0]]

        # Native Map (sc88pro)
        nat_txt = " ".join(w[4] for w in nat_ws).strip()
        if nat_txt and nat_txt != "---":
            same_as_sc88 = "#" in nat_txt
            random_var = "*" in nat_txt
            clean = nat_txt.replace("#", "").replace("*", "").strip()
            drum_sets.append({
                "map": "sc88pro",
                "bank_lsb": MAP_TO_BANK_LSB["sc88pro"],
                "program": program,
                "name": clean,
                "same_as_map": "sc88" if same_as_sc88 else None,
                "is_unique": not same_as_sc88,
                "random_variation": random_var,
            })

        # SC-88 Map
        s88_txt = " ".join(w[4] for w in s88_ws).strip()
        if s88_txt and s88_txt != "---":
            drum_sets.append({
                "map": "sc88",
                "bank_lsb": MAP_TO_BANK_LSB["sc88"],
                "program": program,
                "name": s88_txt,
                "same_as_map": None,
                "is_unique": True,
                "random_variation": False,
            })

        # SC-55 Map
        s55_txt = " ".join(w[4] for w in s55_ws).strip()
        if s55_txt and s55_txt != "---":
            drum_sets.append({
                "map": "sc55",
                "bank_lsb": MAP_TO_BANK_LSB["sc55"],
                "program": program,
                "name": s55_txt,
                "same_as_map": None,
                "is_unique": True,
                "random_variation": False,
            })

    map_order = {"sc88pro": 0, "sc88": 1, "sc55": 2}
    drum_sets.sort(key=lambda d: (map_order[d["map"]], d["program"]))

    # Default GS drum note names from Native STANDARD 1 (p.164: notes 22-96, p.170: notes 0-19 & 97-127)
    notes_by_num: dict[int, dict[str, Any]] = {}

    # p.164 (PDF p.166): notes 22..96 in STANDARD 1 column
    page_std1 = run_pdftotext_bbox(pdf_path, 164 + PDF_OFFSET, 164 + PDF_OFFSET)[0]
    w164 = page_words(page_std1)
    pc1_hdr = [w for w in w164 if w[4] == "PC1"][0]
    pc2_hdr = [w for w in w164 if w[4] == "PC2"][0]
    s1_x0 = pc1_hdr[0] - 2.0
    s1_x1 = pc2_hdr[0] - 2.0
    # Find 'STANDARD 1' header y
    std_hdr_y = [w[1] for w in w164 if w[4] == "STANDARD" and s1_x0 <= w[0] < s1_x1][0]
    s1_ws = [w for w in w164 if s1_x0 <= w[0] < s1_x1 and std_hdr_y + 5.0 <= w[1] < 765.0]
    s1_rows = group_rows_by_y(s1_ws, tol=3.0)
    if len(s1_rows) != 75:  # notes 22..96 inclusive
        raise RuntimeError(f"Expected 75 rows (notes 22..96) in STANDARD 1 p.164, got {len(s1_rows)}")
    for idx, row in enumerate(s1_rows):
        note = 22 + idx
        raw = join_words_smart(row)
        if raw == "---":
            continue
        name, voices, exc_group, source_tag = _parse_drum_note_cell(raw)
        notes_by_num[note] = {
            "note": note,
            "name": name,
            "voices": voices,
            "exc_group": exc_group,
            "scope": "gs_standard",
        }

    # p.170 (PDF p.172): extended notes 0..19 and 97..127 in STANDARD 1 column
    page_ext = run_pdftotext_bbox(pdf_path, 170 + PDF_OFFSET, 170 + PDF_OFFSET)[0]
    w170 = page_words(page_ext)
    # Column 1 starts at 'PC1' / '[88] Standard 1 Kick 1' (~x=100), ends before column 2 (~x=185)
    col1_hdr = [w for w in w170 if w[4] == "PC1"][0]
    col2_hdr = [w for w in w170 if w[4] == "PC10"][0]
    ext_x0 = col1_hdr[0] - 2.0
    ext_x1 = col2_hdr[0] - 2.0
    # Find 'PC 17 POWER' line at bottom of header block
    power_y = [w[1] for w in w170 if w[4] == "POWER" and ext_x0 <= w[0] < ext_x1][0]
    # Find footer 'PC : Program Number' (starts around y=666 on p.170)
    foot_ys = [w[1] for w in w170 if w[4] == "Program" and w[1] > 600.0]
    ext_y_end = min(foot_ys) - 5.0 if foot_ys else 660.0
    ext_ws = [w for w in w170 if ext_x0 <= w[0] < ext_x1 and power_y + 5.0 <= w[1] < ext_y_end]
    # Filter out ':' ellipsis separator rows
    ext_rows = [r for r in group_rows_by_y(ext_ws, tol=3.0) if join_words_smart(r) != ":"]
    expected_ext_notes = list(range(0, 20)) + list(range(97, 128))
    if len(ext_rows) != len(expected_ext_notes):
        raise RuntimeError(
            f"Expected {len(expected_ext_notes)} extended rows on p.170, got {len(ext_rows)}"
        )
    for note, row in zip(expected_ext_notes, ext_rows):
        raw = join_words_smart(row)
        if raw == "---":
            continue
        name, voices, exc_group, _ = _parse_drum_note_cell(raw)
        notes_by_num[note] = {
            "note": note,
            "name": name,
            "voices": voices,
            "exc_group": exc_group,
            "scope": "sc88pro_extended",
        }

    default_notes = [notes_by_num[n] for n in sorted(notes_by_num)]
    unique_count = sum(1 for d in drum_sets if d["is_unique"])
    by_map = {m: sum(1 for d in drum_sets if d["map"] == m) for m in ("sc88pro", "sc88", "sc55")}

    return {
        "device": "Roland SC-88Pro",
        "source": "docs/SC-88PRO_OM.pdf",
        "source_pages": "163-175",
        "counts": {
            "total_entries": len(drum_sets),
            "unique_drum_sets": unique_count,
            "by_map": by_map,
            "default_gs_drum_notes": len(default_notes),
        },
        "drum_sets": drum_sets,
        "default_gs_drum_notes": default_notes,
    }


# ---------------------------------------------------------------------------
# 3. EFX algorithms & Effect Data Table (printed pp. 176-184 -> PDF pp. 178-186)
# ---------------------------------------------------------------------------

EFX_TABLE_META: dict[int, tuple[str, str | None]] = {
    1: ("Pre Delay Time", "ms"),
    2: ("Delay Time 1", "ms"),
    3: ("Delay Time 2", "ms"),
    4: ("Delay Time 3", "ms"),
    5: ("Delay Time 4", "ms"),
    6: ("Rate 1", "Hz"),
    7: ("Rate 2", "Hz"),
    8: ("HF Damp", "Hz"),
    9: ("Cutoff Freq", "Hz"),
    10: ("EQ Freq", "Hz"),
    11: ("LPF", "Hz"),
    12: ("Manual", "Hz"),
    13: ("Azimuth", "deg"),
    14: ("Accl", None),
}


def extract_efx_data_tables(pdf_path: Path) -> dict[int, dict[str, Any]]:
    """Parse the 14-column Effect Data Table from printed pp. 183-184 (PDF pp. 185-186)."""
    pages = run_pdftotext_bbox(pdf_path, 183 + PDF_OFFSET, 184 + PDF_OFFSET)
    tables: dict[int, dict[int, str]] = {i: {} for i in range(1, 15)}

    for page in pages:
        words = page_words(page)
        # Find column numbers 1..14 in header band (y < 75)
        col_nums = [w for w in words if w[1] < 75.0 and w[4].isdigit() and 1 <= int(w[4]) <= 14]
        col_centers = {int(w[4]): (w[0] + w[2]) / 2.0 for w in col_nums}
        if len(col_centers) != 14:
            raise RuntimeError(f"Expected 14 column headers in Effect Data Table, got {len(col_centers)}")

        # Find Value(H) column x
        val_hdr = [w for w in words if w[4] == "Value(H)"][0]
        val_x_max = val_hdr[2] + 8.0

        # Data rows start below y=100, end above y=775
        data_ws = [w for w in words if 100.0 <= w[1] < 775.0]
        for row in group_rows_by_y(data_ws, tol=3.0):
            hex_ws = [w for w in row if w[0] < val_x_max]
            if not hex_ws or not re.match(r"^[0-7][0-9A-Fa-f]$", hex_ws[0][4]):
                continue
            byte_val = int(hex_ws[0][4], 16)
            cell_ws = [w for w in row if w[0] >= val_x_max]
            for cw in cell_ws:
                cx = (cw[0] + cw[2]) / 2.0
                # Assign to nearest column center
                col_id = min(col_centers, key=lambda cid: abs(col_centers[cid] - cx))
                tok = cw[4]
                if tok == '"':
                    # Ditto mark: repeat previous byte_val's value
                    tok = tables[col_id][byte_val - 1]
                elif tok == "--":
                    continue
                tables[col_id][byte_val] = tok

    result: dict[int, dict[str, Any]] = {}
    for cid in range(1, 15):
        name, unit = EFX_TABLE_META[cid]
        vals = tables[cid]
        min_k = min(vals)
        max_k = max(vals)
        result[cid] = {
            "id": cid,
            "name": name,
            "unit": unit,
            "min": min_k,
            "max": max_k,
            "values": {str(k): vals[k] for k in sorted(vals)},
        }
    return result


def _normalize_table_display_token(tok: str) -> str:
    """Normalize a bold display token (e.g. '1.6k', '250m', '1sec', '0') for matching Effect Data Table."""
    t = tok.strip()
    if t.lower() == "bypass":
        return "Bypass"
    if t == "180":
        return "L180(=R180)"
    if re.match(r"^[LR]\d+$", t):
        return t
    if t.endswith("sec"):
        return str(int(float(t[:-3]) * 1000))
    if t.endswith("m"):
        t = t[:-1]
    if t.endswith("k"):
        val = float(t[:-1]) * 1000.0
        return str(int(val)) if val.is_integer() else str(val)
    return t


def _lookup_table_default(table: dict[str, Any], bold_tok: str) -> int:
    """Find MIDI byte value in an Effect Data Table matching the bold default token."""
    norm = _normalize_table_display_token(bold_tok)
    vals: dict[str, str] = table["values"]

    # Exact string match first (lowest matching MIDI byte for stepped tables)
    for k_str, v_str in vals.items():
        if v_str == norm:
            return int(k_str)

    # Numeric comparison (e.g. '0' == '0.0', '1.0' == '1', '0.5' == '0.5')
    try:
        target_num = float(norm)
    except ValueError:
        target_num = None
    if target_num is not None:
        for k_str, v_str in vals.items():
            try:
                if abs(float(v_str) - target_num) < 1e-6:
                    return int(k_str)
            except ValueError:
                continue

    raise ValueError(f"Could not find bold default {bold_tok!r} (norm={norm!r}) in table {table['id']} ({table['name']})")


def _expand_enum_labels(raw_dec: str, hex_vals: list[int]) -> list[str]:
    """Expand slash/comma-separated enum labels, handling Roland shorthand like Room1/2/Stage1/2/Hall1/2."""
    s = raw_dec.strip()
    # Clean PDF typo 'Smal/BltIn/ 2-Stk/3-Stk' -> 'Small/BltIn/2-Stk/3-Stk'
    s = s.replace("Smal/", "Small/").replace("/ ", "/")

    # Special case: Ratio '1/1.5,1/2,1/4,1/100' uses commas because labels contain '/'
    if "," in s:
        labels = [part.strip() for part in s.split(",")]
        if len(labels) == len(hex_vals):
            return labels

    parts = [p.strip() for p in s.split("/")]
    if len(parts) == len(hex_vals):
        # Expand shorthand like 'Room1/2/Stage1/2/Hall1/2' -> ['Room1', 'Room2', 'Stage1', 'Stage2', 'Hall1', 'Hall2']
        # and 'Norm/Reverse/Sweep1/2' -> ['Norm', 'Reverse', 'Sweep1', 'Sweep2']
        expanded: list[str] = []
        for idx, p in enumerate(parts):
            if idx > 0 and p.isdigit():
                m_prev = re.match(r"^(.*[A-Za-z])(\d+)$", expanded[-1])
                if m_prev and int(p) > int(m_prev.group(2)):
                    expanded.append(f"{m_prev.group(1)}{p}")
                    continue
            expanded.append(p)
        return expanded

    raise ValueError(f"Enum label count mismatch: {raw_dec!r} ({parts}) vs hex {hex_vals}")


def _resolve_enum_default(raw_dec: str, labels: list[str], hex_vals: list[int], bold_text: str) -> int:
    """Resolve the MIDI value of the bolded enum/toggle option."""
    b = bold_text.strip().strip("/,").strip()
    # Handle PDF typo 'Smal'
    if b == "Smal":
        b = "Small"

    # Match against raw split tokens first (handles shorthand '2' in 'Sweep1/2' -> index of 'Sweep2')
    s = raw_dec.strip().replace("Smal/", "Small/").replace("/ ", "/")
    raw_parts = [p.strip() for p in (s.split(",") if "," in s else s.split("/"))]

    matches = [i for i, p in enumerate(raw_parts) if p == b]
    if len(matches) == 1:
        return hex_vals[matches[0]]

    # Match against expanded labels
    exp_matches = [i for i, lbl in enumerate(labels) if lbl == b]
    if len(exp_matches) == 1:
        return hex_vals[exp_matches[0]]

    # If shorthand numeric token appears multiple times (e.g. '2' in Room1/2/Stage1/2/Hall1/2),
    # locate exact character position of bold in raw_dec
    raise ValueError(f"Ambiguous or unmatched bold enum default {bold_text!r} in {raw_dec!r}")


def _resolve_enum_default_from_spans(
    raw_dec: str,
    spans: list[tuple[str, str]],
    labels: list[str],
    hex_vals: list[int],
) -> int:
    """Resolve bold enum option using exact span character offset (handles repeated '2' in Room1/2/Stage1/2/Hall1/2)."""
    sep = "," if "," in raw_dec else "/"
    # Build character-level bold mask for the Value(Dec.) portion
    full = "".join(t for _, t in spans)
    # Trim to raw_dec substring if hex merged onto same line
    start_idx = full.find(raw_dec.strip())
    if start_idx == -1:
        # Fallback to bold text
        bold_txt = "".join(t for fn, t in spans if "Bold" in fn).strip()
        return _resolve_enum_default(raw_dec, labels, hex_vals, bold_txt)

    char_bold: list[bool] = []
    for fn, t in spans:
        is_b = "Bold" in fn
        char_bold.extend([is_b] * len(t))

    sub_str = full[start_idx : start_idx + len(raw_dec.strip())]
    sub_bold = char_bold[start_idx : start_idx + len(raw_dec.strip())]

    # Split sub_str by sep and find which segment has bold characters
    seg_idx = 0
    best_idx = None
    best_count = 0
    cur_count = 0
    for ch, is_b in zip(sub_str, sub_bold):
        if ch == sep:
            if cur_count > best_count:
                best_count = cur_count
                best_idx = seg_idx
            seg_idx += 1
            cur_count = 0
        elif is_b and not ch.isspace():
            cur_count += 1
    if cur_count > best_count:
        best_count = cur_count
        best_idx = seg_idx

    if best_idx is not None and 0 <= best_idx < len(hex_vals):
        return hex_vals[best_idx]

    bold_txt = "".join(t for fn, t in spans if "Bold" in fn).strip()
    return _resolve_enum_default(raw_dec, labels, hex_vals, bold_txt)


def _parse_range_default_and_formula(
    param_name: str,
    raw_dec: str,
    min_val: int,
    max_val: int,
    bold_tok: str,
) -> tuple[int, str | None, str | None]:
    """Return (default_midi_val, unit, display_formula) for a non-table numeric range."""
    b = bold_tok.strip()

    # 1. Balance D> 0E - D=E - D 0<E (00 - 7F) or L.Bal A> 0B - A=B - A 0<B (00 - 7F)
    if "D>" in raw_dec or "A>" in raw_dec:
        formula = "balance_a_b" if "A>" in raw_dec else "balance_d_e"
        if b in ("D=E", "A=B"):
            return 64, None, formula
        if b in ("D> 0E", "A> 0B"):
            return 0, None, formula
        if b in ("D 0<E", "A 0<B"):
            return 127, None, formula
        m_gt = re.match(r"^[DA]>\s*(\d+)[EB]$", b)
        if m_gt:
            pct = int(m_gt.group(1))
            return round(pct * 63.5 / 100.0), None, formula
        m_lt = re.match(r"^[DA]\s*(\d+)<[EB]$", b)
        if m_lt:
            pct = int(m_lt.group(1))
            return 127 - round(pct * 63.5 / 100.0), None, formula
        raise ValueError(f"Unrecognized Balance default {b!r} in {raw_dec!r}")

    # 2. Pan L63 - 0 - R63 (00 - 7F)
    if raw_dec.startswith("L63"):
        if b == "0":
            return 64, None, "pan_l63_r63"
        if b.startswith("L"):
            return 64 - int(b[1:]), None, "pan_l63_r63"
        if b.startswith("R"):
            return 64 + int(b[1:]), None, "pan_l63_r63"
        raise ValueError(f"Unrecognized Pan default {b!r}")

    # 3. Feedback -98% - ... - +98% (0F - 71, 2% steps, center 64)
    if min_val == 0x0F and max_val == 0x71 and "%" in raw_dec:
        pct = int(b.replace("%", "").replace("+", ""))
        return 64 + (pct // 2), "%", "(value - 64) * 2"

    # 4. Pitch Fine -100 - ... - +100 (0E - 72, 2 cent steps, center 64)
    if min_val == 0x0E and max_val == 0x72:
        cents = int(b.replace("+", ""))
        return 64 + (cents // 2), "cent", "(value - 64) * 2"

    # 5. Gain -12 - ... - +12 (34 - 4C, 1 dB steps, center 64)
    if min_val == 0x34 and max_val == 0x4C:
        db = int(b.replace("+", ""))
        return 64 + db, "dB", "value - 64"

    # 6. Pitch Coarse -24 - ... - +12 (28 - 4C, 1 semitone steps, center 64)
    if min_val == 0x28 and max_val == 0x4C:
        semi = int(b.replace("+", ""))
        return 64 + semi, "semitones", "value - 64"

    # 7. Depth Dev -20 - ... - +20 (2C - 54, center 64)
    if min_val == 0x2C and max_val == 0x54:
        dev = int(b.replace("+", ""))
        return 64 + dev, None, "value - 64"

    # 8. Phase 0 - 180 (00 - 5A, 2 deg steps)
    if min_val == 0x00 and max_val == 0x5A:
        deg = int(b)
        return deg // 2, "deg", "value * 2"

    # 9. Gate Time 5 - 500m (00 - 63, 5ms steps: (value + 1) * 5)
    if min_val == 0x00 and max_val == 0x63 and "Gate" in param_name:
        ms = int(b.replace("m", ""))
        return (ms // 5) - 1, "ms", "(value + 1) * 5"

    # 10. 1-indexed modes: 1-5 (00-04), 1-6 (00-05), 1-9 (00-08)
    if min_val == 0 and (raw_dec.startswith("1 -") or re.match(r"^1\s*-\s*\d+", raw_dec)):
        disp = int(b)
        return disp - 1, None, "value + 1"

    # 11. Direct 0..N ranges (0 - 127, 0 - 20, etc.)
    if min_val == 0 and re.match(r"^-?\d+$", b):
        return int(b), None, None

    raise ValueError(
        f"Unhandled range param {param_name!r}: dec={raw_dec!r}, hex={min_val:02X}-{max_val:02X}, bold={b!r}"
    )


def _split_dec_and_hex(row_lines: list[tuple[float, float, float, float, str, list[tuple[str, str]]]]) -> tuple[
    int | None, str, str, list[tuple[str, str]], str, int
]:
    """Parse an EFX parameter row into (efx_control, name, dec_str, dec_spans, hex_str, lsb_int)."""
    idx = 0
    efx_control: int | None = None
    if row_lines[0][4] == "+":
        efx_control = 1
        idx = 1
    elif row_lines[0][4] == "#":
        efx_control = 2
        idx = 1

    lsb_str = row_lines[-1][4].strip()
    lsb = int(lsb_str, 16)

    param_name = row_lines[idx][4].strip()
    if efx_control is None:
        if param_name.startswith("+"):
            efx_control = 1
            param_name = param_name[1:].strip()
        elif param_name.startswith("#"):
            efx_control = 2
            param_name = param_name[1:].strip()
    middle = row_lines[idx + 1 : -1]

    if len(middle) == 2:
        dec_str = middle[0][4].strip()
        dec_spans = middle[0][5]
        hex_str = middle[1][4].strip()
    elif len(middle) == 1:
        # Merged dec + hex on one line (e.g. '200m - 500m - 990m/1sec*2' or 'Room1/2/... 00/01/...')
        combined = middle[0][4].strip()
        dec_spans = middle[0][5]
        m_tbl = re.match(r"^(.+?)(\*\d+)$", combined)
        m_hex = re.match(r"^(.+?)\s+([0-9A-Fa-f]{2}(?:/[0-9A-Fa-f]{2,3})+)$", combined)
        if m_tbl:
            dec_str = m_tbl.group(1).strip()
            hex_str = m_tbl.group(2).strip()
        elif m_hex:
            dec_str = m_hex.group(1).strip()
            hex_str = m_hex.group(2).strip()
        else:
            raise ValueError(f"Could not split merged dec/hex: {combined!r} in {[l[4] for l in row_lines]}")
    else:
        raise ValueError(f"Unexpected EFX row structure: {[l[4] for l in row_lines]}")

    return efx_control, param_name, dec_str, dec_spans, hex_str, lsb


def extract_efx(pdf_path: Path) -> dict[str, Any]:
    """Extract all 64 Insertion Effect algorithms and Effect Data Tables (pp. 176-184)."""
    data_tables = extract_efx_data_tables(pdf_path)
    stext_pages = run_mutool_stext(pdf_path, f"{176 + PDF_OFFSET}-{182 + PDF_OFFSET}")

    thru_entry: dict[str, Any] | None = None
    algorithms: list[dict[str, Any]] = []
    cur_algo: dict[str, Any] | None = None
    cur_category: str = ""

    for pidx, page in enumerate(stext_pages):
        lines: list[tuple[float, float, float, float, str, list[tuple[str, str]]]] = []
        for line in page.findall(".//line"):
            x0, y0, x1, y1 = map(float, line.attrib["bbox"].split())
            spans: list[tuple[str, str]] = []
            for font in line.findall("font"):
                fn = font.attrib["name"]
                s = "".join(c.attrib["c"] for c in font.findall("char"))
                if s:
                    spans.append((fn, s))
            txt = "".join(s for _, s in spans).strip()
            if txt:
                lines.append((x0, y0, x1, y1, txt, spans))

        for cond in (lambda x: x < 295.0, lambda x: x >= 295.0):
            # Per-column footnote y_limit (right footnote sits slightly higher than left)
            fn_ys = [
                l[1]
                for l in lines
                if cond(l[0])
                and (
                    l[4].startswith("+: Effect control")
                    or l[4].startswith("The correspondence")
                )
            ]
            y_limit = min(fn_ys) - 3.0 if fn_ys else 780.0
            col_lines = [l for l in lines if cond(l[0]) and 65.0 <= l[1] < y_limit]
            rows = group_rows_by_y(col_lines, y_index=1, x_index=0, tol=3.0)

            for r in rows:
                joined = " ".join(l[4] for l in r).strip()
                if joined.startswith("Parameter "):
                    continue
                if joined.startswith("❍"):
                    cur_category = joined.lstrip("❍").strip()
                    continue
                # Continuation of wrapped category header
                if joined in ("type)", "effect in series (series 3 / series 4 / series 5)", "(series 2)", "lel (parallel 2)"):
                    if joined == "lel (parallel 2)" and cur_category.endswith("paral-"):
                        cur_category = cur_category[:-1] + "lel (parallel 2)"
                    else:
                        cur_category = f"{cur_category} {joined}".strip()
                    continue

                m_algo = re.match(r"^(\d+)\s*:\s*(.*)$", r[0][4])
                if m_algo:
                    algo_idx = int(m_algo.group(1))
                    # Reconstruct name and MSB/LSB bytes from header row
                    # Possible shapes:
                    #   ['0 :', 'Thru', '00', '00']
                    #   ['10 : Stereo Flanger', '01', '23']
                    #   ['35 : OD →Chorus', '02', '00']
                    type_msb = int(r[-2][4].strip(), 16)
                    type_lsb = int(r[-1][4].strip(), 16)
                    name_parts = [m_algo.group(2).strip()] + [l[4].strip() for l in r[1:-2]]
                    algo_name = " ".join(p for p in name_parts if p).strip()
                    # Normalize arrow spacing: 'OD →Chorus' -> 'OD → Chorus', 'Cho→Flanger' -> 'Cho → Flanger'
                    algo_name = re.sub(r"\s*→\s*", " → ", algo_name)

                    if algo_idx == 0:
                        thru_entry = {
                            "index": 0,
                            "type_msb": type_msb,
                            "type_lsb": type_lsb,
                            "name": algo_name,
                        }
                        cur_algo = None
                    else:
                        cur_algo = {
                            "index": algo_idx,
                            "type_msb": type_msb,
                            "type_lsb": type_lsb,
                            "name": algo_name,
                            "category": cur_category,
                            "parameters": [],
                        }
                        algorithms.append(cur_algo)
                    continue

                if cur_algo is None:
                    raise RuntimeError(f"Unexpected EFX line outside algorithm on p.{176 + pidx}: {joined!r}")

                efx_control, param_name, dec_str, dec_spans, hex_str, lsb = _split_dec_and_hex(r)
                param_index = lsb - 2  # 0x03 -> 1 .. 0x16 -> 20

                # Extract bold text from dec_spans
                bold_tok = "".join(s for fn, s in dec_spans if "Bold" in fn).strip()

                param_obj: dict[str, Any] = {
                    "param_index": param_index,
                    "roland_address_lsb": lsb,
                    "name": param_name,
                }

                # Case A: Effect Data Table reference (*1..*14)
                m_tbl = re.match(r"^\*(\d+)$", hex_str)
                if m_tbl:
                    tbl_id = int(m_tbl.group(1))
                    tbl = data_tables[tbl_id]
                    default_val = _lookup_table_default(tbl, bold_tok)
                    param_obj.update({
                        "control_kind": "range",
                        "min": tbl["min"],
                        "max": tbl["max"],
                        "default": default_val,
                        "unit": tbl["unit"],
                        "display_formula": f"table:*{tbl_id}",
                        "data_table_id": tbl_id,
                    })

                # Case B: Slash-separated discrete enum/toggle (e.g. '00/01', '00/7F', '00/01/02/03')
                # or 'Mono/Stereo' with '00 - 01'
                elif "/" in hex_str or (hex_str == "00 - 01" and "/" in dec_str):
                    if "/" in hex_str:
                        hex_vals = [int(tok, 16) for tok in hex_str.split("/")]
                    else:
                        hex_vals = [0, 1]
                    labels = _expand_enum_labels(dec_str, hex_vals)
                    default_val = _resolve_enum_default_from_spans(dec_str, dec_spans, labels, hex_vals)
                    control_kind = "toggle" if len(hex_vals) == 2 else "enum"
                    unit: str | None = None
                    if param_name in ("Low Freq", "Hi Freq"):
                        unit = "Hz"
                    elif param_name == "Post Gain":
                        unit = "dB"
                    param_obj.update({
                        "control_kind": control_kind,
                        "min": min(hex_vals),
                        "max": max(hex_vals),
                        "default": default_val,
                        "unit": unit,
                        "enum_labels": {str(v): lbl for v, lbl in zip(hex_vals, labels)},
                    })

                # Case C: Hex range 'AA - BB'
                else:
                    m_rng = re.match(r"^([0-9A-Fa-f]{2})\s*-\s*([0-9A-Fa-f]{2})$", hex_str)
                    if not m_rng:
                        raise ValueError(f"Unrecognized hex spec {hex_str!r} for {cur_algo['name']}.{param_name}")
                    min_val = int(m_rng.group(1), 16)
                    max_val = int(m_rng.group(2), 16)
                    default_val, unit, formula = _parse_range_default_and_formula(
                        param_name, dec_str, min_val, max_val, bold_tok
                    )
                    param_obj.update({
                        "control_kind": "range",
                        "min": min_val,
                        "max": max_val,
                        "default": default_val,
                        "unit": unit,
                    })
                    if formula is not None:
                        param_obj["display_formula"] = formula

                param_obj["efx_control"] = efx_control
                # Drop null unit if optional? Keep consistent schema or omit null optional keys:
                if param_obj.get("unit") is None:
                    param_obj.pop("unit", None)
                cur_algo["parameters"].append(param_obj)

    algorithms.sort(key=lambda a: a["index"])
    return {
        "device": "Roland SC-88Pro",
        "source": "docs/SC-88PRO_OM.pdf",
        "source_pages": "176-185",
        "thru": thru_entry,
        "data_tables": {str(k): v for k, v in data_tables.items()},
        "algorithms": algorithms,
    }


# ---------------------------------------------------------------------------
# 4. GS Parameter Address Map (printed pp. 194-199 -> PDF pp. 196-201)
# ---------------------------------------------------------------------------

def _classify_gs_section(addr_hex: str) -> str:
    """Classify a 40/41 parameter address into its logical GS section."""
    parts = addr_hex.split()
    a0, a1, a2 = parts[0], parts[1], parts[2]
    if a0 == "41":
        return "drum_part"
    if a0 == "40":
        if a1 == "00" or (a1 == "01" and int(a2, 16) < 0x30):
            return "patch_common"
        if a1 == "01":
            v2 = int(a2, 16)
            if 0x30 <= v2 <= 0x37:
                return "reverb"
            if 0x38 <= v2 <= 0x40:
                return "chorus"
            if 0x50 <= v2 <= 0x5A:
                return "delay"
        if a1 == "02":
            return "eq"
        if a1 == "03":
            return "efx"
        if a1 == "1x":
            return "patch_part"
        if a1 == "2x":
            return "patch_part_controllers"
        if a1 == "4x":
            return "patch_part_extensions"
    raise ValueError(f"Unclassified GS address: {addr_hex}")


def _extract_unit_from_desc(desc: str) -> str | None:
    m = re.search(r"\[(cent|semitones|Hz|%|ms|dB)\]", desc)
    if m:
        return m.group(1)
    if "dB" in desc:
        return "dB"
    if "Hz" in desc:
        return "Hz"
    if "%" in desc:
        return "%"
    if "ms" in desc:
        return "ms"
    return None


def _parse_gs_enum_labels(desc_lines: list[str], min_val: int, max_val: int) -> dict[str, str] | None:
    """Extract enum labels from multi-line descriptions like '00: Room 1' or 'OFF / ON' or '200Hz, 400Hz'."""
    joined = " ".join(desc_lines)
    # 1. Explicit hex/int colon or equals list: '00: Room 1', '0 = SINGLE', '00 : SELECTED'
    colon_map: dict[str, str] = {}
    for line in desc_lines:
        m = re.match(r"^([0-9A-Fa-f]{1,2})\s*[:=]\s*(.+)$", line.strip())
        if m:
            k = int(m.group(1), 16)
            v = m.group(2).strip()
            if v and not v.startswith("CC#") and not v.startswith("NRPN"):
                colon_map[str(k)] = v
    if colon_map:
        return colon_map

    # 2. OFF / ON or Mono / Poly toggles
    if re.search(r"\bOFF\s*/\s*ON\b", joined, re.IGNORECASE):
        return {"0": "OFF", "1": "ON"}
    if min_val == 0 and max_val == 1:
        if "Mono / Poly" in joined:
            return {"0": "Mono", "1": "Poly"}
        # Comma-separated 2-item enums like '200Hz, 400Hz' or '3kHz, 6kHz'
        m_two = re.match(r"^([^,]+),\s*([^,]+)$", desc_lines[0].strip())
        if m_two:
            return {"0": m_two.group(1).strip(), "1": m_two.group(2).strip()}

    return None


def _parse_gs_address_meta(addr_hex: str) -> dict[str, Any]:
    """Convert address string like '40 1x 19' or '41 m2 rr' into structured address fields."""
    parts = addr_hex.split()
    addr_bytes: list[int] = []
    template_vars: dict[str, int] = {}
    for i, tok in enumerate(parts):
        if re.match(r"^[0-9A-Fa-f]{2}$", tok):
            addr_bytes.append(int(tok, 16))
        elif tok.endswith("x") and len(tok) == 2:
            # e.g. '1x' -> base 0x10 + block_nibble (0..F)
            addr_bytes.append(int(tok[0], 16) << 4)
            template_vars["block_nibble_byte"] = i
        elif tok.startswith("m") and len(tok) == 2:
            # e.g. 'm2' -> base 0x02 + (drum_map << 4) where drum_map in {0, 1}
            addr_bytes.append(int(tok[1], 16))
            template_vars["drum_map_nibble_byte"] = i
        elif tok == "rr":
            addr_bytes.append(0)
            template_vars["note_byte"] = i
        else:
            raise ValueError(f"Unrecognized address token {tok!r} in {addr_hex!r}")

    out: dict[str, Any] = {
        "address_hex": addr_hex,
        "address_bytes": addr_bytes,
    }
    if template_vars:
        out["address_template_vars"] = template_vars
    return out


def _detect_bipolar_center(
    addr_hex: str,
    name: str,
    desc: str,
    min_val: int,
    max_val: int,
    default_val: Any,
) -> int | None:
    """Detect bipolar center (typically 64 / 0x40) for signed parameters."""
    if "Use nibblized" in desc:
        return None
    if addr_hex == "40 1x 2A":
        # 2-byte Pitch Fine Tune (00 00 - 40 00 - 7F 7F), center is 0x4000 (64 MSB)
        return 64
    if min_val <= 64 <= max_val:
        # Check for signed range notation in description: '-64 - +63', '-24 - +24', '-12 - +12',
        # '-63 (LEFT) - +63 (RIGHT)', '-100 - 0 - +100', '-9600 - +9600', '-10.0 - +10.0', '-100.0 - +100.0'
        if re.search(r"-\d+(?:\.\d+)?\s*(?:\([A-Z]+\))?\s*[-,]", desc) and "+" in desc:
            return 64
        if addr_hex == "41 m4 rr":  # Drum Panpot
            return 64
    return None


def extract_gs_params(pdf_path: Path) -> dict[str, Any]:
    """Extract GS Parameter Address Map from printed pp. 194-199 (PDF pp. 196-201)."""
    pages = run_pdftotext_bbox(pdf_path, 194 + PDF_OFFSET, 199 + PDF_OFFSET)

    # Track column boundaries relative to Address(H) x (handling odd/even page margin shift)
    # Default relative offsets from addr_x:
    rel_cols = {
        "size": 42.5,
        "data": 85.0,
        "param": 158.7,
        "desc": 269.3,
        "def_hex": 362.8,
        "def_desc": 419.5,
    }

    raw_entries: list[dict[str, Any]] = []
    cur_entry: dict[str, Any] | None = None
    in_patch_or_drum = False
    delay_time_table: list[dict[str, Any]] = []

    for pidx, page in enumerate(pages):
        printed_page = 194 + pidx
        words = page_words(page)
        # Filter out footer (y > 785)
        words = [w for w in words if w[1] < 785.0]
        rows = group_rows_by_y(words, tol=2.8)

        # Determine page left margin (57.7 on even printed pages, 71.1 on odd printed pages)
        page_x0 = 57.7 if printed_page % 2 == 0 else 71.1

        for row in rows:
            row_txt = " ".join(w[4] for w in row).strip()

            # Detect Delay Time Center resolution table on p.195
            if printed_page == 195 and re.match(r"^[0-7][0-9A-F]\s*-\s*[0-7][0-9A-F]\s+\d", row_txt):
                # Two pairs per row
                matches = re.findall(
                    r"([0-7][0-9A-F])\s*-\s*([0-7][0-9A-F])\s+(\d+(?:\.\d+)?)\s*-\s*(\d+(?:\.\d+)?)\s+(\d+(?:\.\d+)?)",
                    row_txt,
                )
                for h_lo, h_hi, t_lo, t_hi, res in matches:
                    delay_time_table.append({
                        "min_byte": int(h_lo, 16),
                        "max_byte": int(h_hi, 16),
                        "min_ms": float(t_lo),
                        "max_ms": float(t_hi),
                        "resolution_ms": float(res),
                    })
                continue

            # Section markers
            if "Patch common parameters" in row_txt:
                in_patch_or_drum = True
                cur_entry = None
                continue
            if not in_patch_or_drum:
                continue

            # Stop before footnotes / prose / section headers
            if row_txt.startswith("*") or row_txt.startswith("● ") or row_txt.startswith("❍ "):
                cur_entry = None
                continue
            if any(
                row_txt.startswith(p)
                for p in (
                    "In MODE-1", "This unit has", "If you use", "The Block",
                    "To specify", "Conversely,", "when specifying", "The relation",
                    "x...BLOCK", "Part ", "n... MIDI", "In the following",
                    "m: Map", "rr: drum", "DELAY TIME", "PORT B", "be set", "will be",
                    "set to the", "modules with", "can be used", "is a parameter",
                    "messages.", "tone ", "meter,", "same time", "ously.", "When ",
                    "been given", "the conventional", "(RPN #1)", "struck notes",
                    "use up to", "tial settings", "to normal", "when the",
                    '"System Mode', "the most", "will change", "will not",
                    "When you", "parameters will", "CHANNEL MSG", "In the case",
                )
            ):
                cur_entry = None
                continue

            # Update column boundaries on Address(H) header rows
            if row[0][4] == "Address(H)":
                addr_x = row[0][0]
                for w in row:
                    if w[4] == "Size(H)":
                        rel_cols["size"] = w[0] - addr_x
                    elif w[4] == "Data(H)":
                        rel_cols["data"] = w[0] - addr_x
                    elif w[4] == "Parameter":
                        rel_cols["param"] = w[0] - addr_x
                    elif w[4] == "Description" and (w[0] - addr_x) < 350.0:
                        rel_cols["desc"] = w[0] - addr_x
                    elif w[4] == "Default":
                        rel_cols["def_hex"] = w[0] - addr_x
                    elif w[4] in ("Description", "Descrip-tion") and (w[0] - addr_x) >= 350.0:
                        rel_cols["def_desc"] = w[0] - addr_x
                # Handle p.196 EFX Param table which omits Description header
                if not any(w[4] == "Description" and (w[0] - addr_x) < 350.0 for w in row):
                    rel_cols["desc"] = rel_cols["def_hex"] - 5.0
                # Handle p.199 Drum Setup table which omits Default columns
                if not any(w[4] == "Default" for w in row):
                    rel_cols["def_hex"] = 520.0
                    rel_cols["def_desc"] = 560.0
                cur_entry = None
                continue

            # Compute absolute column x boundaries for this page
            ax = page_x0
            c_size = ax + rel_cols["size"] - 3.0
            c_data = ax + rel_cols["data"] - 3.0
            c_param = ax + rel_cols["param"] - 3.0
            c_desc = ax + rel_cols["desc"] - 3.0
            c_defh = ax + rel_cols["def_hex"] - 3.0
            c_defd = ax + rel_cols["def_desc"] - 3.0

            addr_ws = [w for w in row if w[0] < c_size]
            size_ws = [w for w in row if c_size <= w[0] < c_data]
            data_ws = [w for w in row if c_data <= w[0] < c_param]
            param_ws = [w for w in row if c_param <= w[0] < c_desc]
            desc_ws = [w for w in row if c_desc <= w[0] < c_defh]
            defh_ws = [w for w in row if c_defh <= w[0] < c_defd]
            defd_ws = [w for w in row if c_defd <= w[0]]

            addr_str = " ".join(w[4] for w in addr_ws).strip()
            size_str = " ".join(w[4] for w in size_ws).strip()
            data_str = " ".join(w[4] for w in data_ws).strip()
            param_str = " ".join(w[4] for w in param_ws).strip()
            desc_str = " ".join(w[4] for w in desc_ws).strip()
            defh_str = " ".join(w[4] for w in defh_ws).strip()
            defd_str = " ".join(w[4] for w in defd_ws).strip()

            # Check if this is a new parameter entry (starts with '40 ' or '41 ' and NOT ending with '#')
            if re.match(r"^4[01]\s+[0-9A-Fa-fmx]{2}\s+[0-9A-Fa-fr]{2}$", addr_str):
                # Pull out [88] / [Pro] generation tag if it sits at end of param_str or start of desc_str
                generation = "gs"
                for tag, gen_name in (("[Pro]", "sc88pro"), ("[88]", "sc88")):
                    if tag in param_str:
                        generation = gen_name
                        param_str = param_str.replace(tag, "").strip()
                    if tag in desc_str:
                        generation = gen_name
                        desc_str = desc_str.replace(tag, "").strip()

                cur_entry = {
                    "addr_hex": addr_str,
                    "size_str": size_str,
                    "data_str": data_str,
                    "param_lines": [param_str] if param_str else [],
                    "desc_lines": [desc_str] if desc_str else [],
                    "defh_lines": [defh_str] if defh_str else [],
                    "defd_lines": [defd_str] if defd_str else [],
                    "generation": generation,
                    "printed_page": printed_page,
                }
                raw_entries.append(cur_entry)

            elif addr_str.endswith("#") or addr_str in (":", "|#", "40 01 : #", "41 m0 0B#"):
                # Continuation address line (e.g. '40 1x 41# SCALE TUNING C#', or '40 00 01# Use nibblized data.')
                if cur_entry is not None:
                    if desc_str and not addr_str.startswith("40 1x 4"):
                        cur_entry["desc_lines"].append(desc_str)
                    if param_str and cur_entry["addr_hex"] == "40 1x 40":
                        # Scale Tuning C..B is a 12-byte block starting at 40 1x 40; keep description clean
                        pass
            elif cur_entry is not None:
                # Continuation lines for current parameter (enum labels, subtitle like 'Vibrato Rate', default variants)
                if param_str:
                    cur_entry["param_lines"].append(param_str)
                if desc_str:
                    cur_entry["desc_lines"].append(desc_str)
                if defh_str:
                    cur_entry["defh_lines"].append(defh_str)
                if defd_str:
                    cur_entry["defd_lines"].append(defd_str)

    delay_time_table.sort(key=lambda r: r["min_byte"])

    # Convert raw entries into structured parameter records grouped by section
    sections: dict[str, list[dict[str, Any]]] = {
        "patch_common": [],
        "reverb": [],
        "chorus": [],
        "delay": [],
        "eq": [],
        "efx": [],
        "patch_part": [],
        "patch_part_controllers": [],
        "patch_part_extensions": [],
        "drum_part": [],
    }

    for raw in raw_entries:
        addr_hex = raw["addr_hex"]
        sec = _classify_gs_section(addr_hex)
        size_bytes = [int(b, 16) for b in raw["size_str"].split()]
        # Roland 3-byte size (7-bit per byte)
        size_len = (size_bytes[0] << 14) | (size_bytes[1] << 7) | size_bytes[2]

        # Clean name (combine subtitle for TONE MODIFY1..8, exclude parenthetical aliases)
        name = raw["param_lines"][0]
        extra_param_notes = []
        for pl in raw["param_lines"][1:]:
            if pl.startswith("(="):
                extra_param_notes.append(pl)
            elif name.startswith("TONE MODIFY"):
                name = f"{name} ({pl})"
            else:
                extra_param_notes.append(pl)
        if addr_hex == "40 1x 40":
            name = "SCALE TUNING (C - B)"

        desc_lines = raw["desc_lines"]
        desc = "; ".join(desc_lines + extra_param_notes)
        data_str = raw["data_str"].strip()
        defh_raw = " ".join(raw["defh_lines"]).strip()

        # Parse min / max / nibblized / multi-byte
        nibblized = "Use nibblized" in desc
        min_val: int
        max_val: int
        raw_range_hex: str | None = None

        if nibblized:
            # Nibblized values transmit 4-bit nibbles (0x00..0x0F per MIDI byte)
            min_val = 0x00
            max_val = 0x0F
            raw_range_hex = data_str
        elif re.match(r"^[0-9A-Fa-f]{2}\s*-\s*[0-9A-Fa-f]{2}$", data_str):
            lo_s, hi_s = [s.strip() for s in data_str.split("-")]
            min_val = int(lo_s, 16)
            max_val = int(hi_s, 16)
        elif re.match(r"^[0-9A-Fa-f]{2}$", data_str):
            min_val = max_val = int(data_str, 16)
        elif data_str == "00 00 - 40 00 - 7F 7F":
            # 2-byte Pitch Fine Tune (each MIDI byte 0x00..0x7F)
            min_val = 0x00
            max_val = 0x7F
            raw_range_hex = data_str
        else:
            raise ValueError(f"Unrecognized Data(H) {data_str!r} for {addr_hex} ({name})")

        # Parse default value(s) strictly within 0x00..0x7F
        default_val: int | list[int] | None = None
        default_notes: str | None = None
        if defh_raw:
            if re.match(r"^[0-9A-Fa-f]{2}$", defh_raw):
                default_val = int(defh_raw, 16)
            elif re.match(r"^\([0-9A-Fa-f]{2}\)$", defh_raw):
                # e.g. '(03)' for TONE MAP-0 NUMBER
                default_val = int(defh_raw[1:3], 16)
            elif re.match(r"^[0-9A-Fa-f]{2}(?:\s+[0-9A-Fa-f]{2})+$", defh_raw):
                default_val = [int(b, 16) for b in defh_raw.split()]
            elif re.match(r"^([0-9A-Fa-f]{2})\(([0-9A-Fa-f]{2})\*\)$", defh_raw):
                # e.g. '00(01*)' for Rx. NRPN (GM=0, GS=1), '01(00*)' for Rx. BANK SELECT (GS=1, GM=0)
                m_gs = re.match(r"^([0-9A-Fa-f]{2})\(([0-9A-Fa-f]{2})\*\)$", defh_raw)
                assert m_gs is not None
                # Use GS Reset default (1 for both Rx. NRPN and Rx. BANK SELECT)
                default_val = 1 if addr_hex in ("40 1x 0A", "40 1x 23") else int(m_gs.group(1), 16)
                default_notes = f"manual={defh_raw} ({' '.join(raw['defd_lines'])})"
            else:
                # Conditional defaults (e.g. ASSIGN MODE, USE FOR RHYTHM PART)
                if addr_hex == "40 1x 14":
                    default_val = 1  # LIMITED-MULTI for SC-88/Native and normal parts
                elif addr_hex == "40 1x 15":
                    default_val = 0  # OFF for normal parts (1 at x=0 Part 10)
                default_notes = f"{defh_raw} | {' '.join(raw['defd_lines'])}".strip()

        # For 2-byte TONE NUMBER (40 1x 00), default is [0, 0]
        if addr_hex == "40 1x 00":
            default_val = [0, 0]
        # For 12-byte SCALE TUNING (40 1x 40), default is 0x40 (64) per semitone
        if addr_hex == "40 1x 40":
            default_val = 64

        bipolar_center = _detect_bipolar_center(addr_hex, name, desc, min_val, max_val, default_val)
        unit = _extract_unit_from_desc(desc)
        enum_labels = _parse_gs_enum_labels(desc_lines, min_val, max_val)

        entry: dict[str, Any] = _parse_gs_address_meta(addr_hex)
        entry.update({
            "size": size_len,
            "size_bytes": size_bytes,
            "name": name,
            "min": min_val,
            "max": max_val,
            "default": default_val,
            "bipolar_center": bipolar_center,
            "generation": raw["generation"],
            "description": desc,
        })
        if nibblized:
            entry["nibblized"] = True
        if raw_range_hex is not None:
            entry["raw_range_hex"] = raw_range_hex
        if unit is not None:
            entry["unit"] = unit
        if enum_labels is not None:
            entry["enum_labels"] = enum_labels
        if default_notes is not None:
            entry["default_notes"] = default_notes

        sections[sec].append(entry)

    return {
        "device": "Roland SC-88Pro",
        "source": "docs/SC-88PRO_OM.pdf",
        "source_pages": "194-199",
        "model_id": 0x42,
        "manufacturer_id": 0x41,
        "port_b_address_msb": 0x50,
        "block_number_mapping": {
            "part_1_to_9": "x = part_number (1..9)",
            "part_10": "x = 0",
            "part_11_to_16": "x = part_number - 1 (0xA..0xF)",
        },
        "sections": sections,
        "delay_time_center_table": delay_time_table,
    }


# ---------------------------------------------------------------------------
# CLI entry point
# ---------------------------------------------------------------------------

def write_json(path: Path, data: Any) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    text = json.dumps(data, indent=2, ensure_ascii=False) + "\n"
    path.write_text(text, encoding="utf-8")


def main(argv: list[str] | None = None) -> int:
    repo_root = Path(__file__).resolve().parent.parent
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--pdf",
        type=Path,
        default=repo_root / "docs" / "SC-88PRO_OM.pdf",
        help="Path to SC-88PRO_OM.pdf",
    )
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=repo_root / "data" / "sc88pro",
        help="Output directory for JSON files",
    )
    args = parser.parse_args(argv)

    if not args.pdf.exists():
        print(f"ERROR: PDF not found at {args.pdf}", file=sys.stderr)
        return 1

    print(f"Extracting from {args.pdf} -> {args.out_dir}")

    tones = extract_tones(args.pdf)
    write_json(args.out_dir / "tones.json", tones)
    print(
        f"  tones.json     : {tones['counts']['total_entries']} entries "
        f"({tones['counts']['unique_sounds']} unique sounds)"
    )

    drums = extract_drums(args.pdf)
    write_json(args.out_dir / "drums.json", drums)
    print(
        f"  drums.json     : {drums['counts']['total_entries']} entries "
        f"({drums['counts']['unique_drum_sets']} unique drum sets, "
        f"{drums['counts']['default_gs_drum_notes']} default GS drum notes)"
    )

    efx = extract_efx(args.pdf)
    write_json(args.out_dir / "efx.json", efx)
    total_efx_params = sum(len(a["parameters"]) for a in efx["algorithms"])
    print(
        f"  efx.json       : {len(efx['algorithms'])} algorithms "
        f"(+ Thru), {total_efx_params} parameter slots, {len(efx['data_tables'])} data tables"
    )

    gs_params = extract_gs_params(args.pdf)
    write_json(args.out_dir / "gs_params.json", gs_params)
    sec_summary = ", ".join(f"{k}={len(v)}" for k, v in gs_params["sections"].items())
    print(f"  gs_params.json : {sec_summary}")

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
