#!/usr/bin/env python3
"""Snapmaker Orca / OrcaSlicer post-processing check for wasted support filament.

Finds filaments marked as support material and measures where they are used.
  BLOCKS the export (exit 1) if support filament prints prime-tower walls or
  anything other than support interface (model, infill, main supports, brim).
  ASKS whether to export if purging in the tower exceeds --max-purge grams.

The G-code is only read, never changed.

Usage:  python check_support_waste.py [--no-popup] [--max-purge G]
                                      [--support-tool N] file.gcode
        N is the toolhead number shown in Orca (1-4); normally auto-detected.
"""
import argparse
import math
import re
import sys
from collections import defaultdict

AXIS = re.compile(r"([XYE])([-+]?(?:\d+\.?\d*|\.\d+))")
TOOL = re.compile(r"T(\d+)$")
SETTING = re.compile(r"; (filament_is_support|filament_density|filament_diameter|prime_volume"
                     r"|wipe_tower_filament)\s*=\s*(.*)")
TOWER = ("prime tower", "wipe tower")
ALLOWED = ("support interface", "support ironing")
IGNORED = ("", "custom")      # start-up priming
WASTE_TOLERANCE = 0.05        # grams


def analyse(path):
    settings = {}
    used = defaultdict(float)     # (tool, feature) -> mm of filament
    visits = defaultdict(int)
    tool = 0
    kind = section = ""
    e_relative = False
    e_pos = 0.0
    with open(path, encoding="utf-8", errors="replace") as handle:
        for raw in handle:
            line = raw.strip()
            if not line:
                continue
            if line[0] == ";":
                if line.startswith(";TYPE:"):
                    label = line[6:].strip().lower()
                    # Orca labels ironing of supports and of the part the same. Supports are ironed right after printing.
                    ironed = label == "ironing" and kind.startswith("support")
                    kind = "support ironing" if ironed else label
                elif line.startswith("; CP ") or line.startswith("; WIPE_TOWER"):
                    section = line[2:]
                else:
                    match = SETTING.match(line)
                    if match:
                        settings[match.group(1)] = match.group(2).strip()
                continue
            code = line.split(";", 1)[0].strip()
            if not code:
                continue
            command = code.split(None, 1)[0]
            match = TOOL.match(command)
            if match:
                if int(match.group(1)) != tool:
                    visits[int(match.group(1))] += 1
                tool = int(match.group(1))
            elif command == "M82":
                e_relative = False
            elif command == "M83":
                e_relative = True
            elif command in ("G0", "G1", "G2", "G3", "G92"):
                values = dict(AXIS.findall(code))
                if "E" not in values:
                    continue
                e = float(values["E"])
                if command == "G92":
                    e_pos = e
                    continue
                if not e_relative:
                    e, e_pos = e - e_pos, e
                if e > 0 and ("X" in values or "Y" in values):
                    feature = kind
                    if kind in TOWER:
                        purge = section.startswith(("CP TOOLCHANGE UNLOAD", "CP TOOLCHANGE WIPE"))
                        feature = "tower purge" if purge else "tower wall"
                    used[tool, feature] += e
    return settings, used, visits


def numbers(text):
    return [float(v) for v in re.split(r"[,;]", text) if v.strip()]


def popup_box(message, flags):
    import ctypes
    return ctypes.windll.user32.MessageBoxW(
        None, message, "Support filament check", flags | 0x10000 | 0x40000)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("gcode")
    parser.add_argument("--no-popup", action="store_true")
    parser.add_argument("--max-purge", type=float, default=8.0,
                        help="ask if support filament purged exceeds this many grams (default 8)")
    parser.add_argument("--support-tool", type=int, help="toolhead number 1-4")
    args = parser.parse_args()
    popup = not args.no_popup and sys.platform == "win32"

    try:
        settings, used, visits = analyse(args.gcode)
        if args.support_tool:
            tools = [args.support_tool - 1]
        elif "filament_is_support" in settings:
            tools = [i for i, v in enumerate(numbers(settings["filament_is_support"])) if v]
        else:
            raise ValueError("The file does not say which filament is support material.")
        if not used:
            raise ValueError("No printing moves were recognised.")
        density = numbers(settings.get("filament_density", ""))
        diameter = numbers(settings.get("filament_diameter", ""))
    except Exception as error:
        message = f"The support filament check could not run, so this file is NOT verified.\n\n{error}"
        print(message, file=sys.stderr)
        if popup:
            popup_box(message, 0x10)
        return 2

    blocked, heavy, summary = [], [], []
    for t in tools:
        def grams(mm):
            d = diameter[t] if t < len(diameter) else 1.75
            rho = density[t] if t < len(density) else 1.24
            return mm * math.pi * (d / 2) ** 2 / 1000 * rho
        features = {f: grams(mm) for (tool, f), mm in used.items() if tool == t}
        if not features:
            continue
        purge = features.get("tower purge", 0.0)
        useful = sum(features.get(f, 0.0) for f in ALLOWED)
        summary.append(f"Toolhead {t + 1}: {useful:.2f} g support interface, "
                       f"{purge:.2f} g purge, {visits[t]} swaps")
        for feature, g in sorted(features.items(), key=lambda item: -item[1]):
            if feature not in ALLOWED + IGNORED + ("tower purge",) and g > WASTE_TOLERANCE:
                blocked.append(f"Toolhead {t + 1}: {g:.2f} g used for {feature}")
        if purge > args.max_purge:
            heavy.append(f"Toolhead {t + 1}: {purge:.2f} g purged (limit {args.max_purge:g} g)")

    if not summary:
        print("Support filament check passed (no support filament used).")
        return 0
    report = "\n".join(summary)
    prime = settings.get("prime_volume", "unknown")
    if blocked:
        message = ("SUPPORT FILAMENT USED IN THE WRONG PLACE\n\n" + "\n".join(blocked + heavy)
                   + "\n\n" + report + "\n\nFix: set the prime tower, wall, infill and support base "
                   "filaments to your main color, then slice again.\nOnly support interface "
                   "should use the support filament.")
        print(message, file=sys.stderr)
        if popup:
            popup_box(message, 0x10)
        return 1
    if heavy:
        message = ("HIGH SUPPORT FILAMENT PURGE\n\n" + "\n".join(heavy) + "\n\n" + report
                   + f"\n\nTo reduce it: lower the prime volume (now {prime} mm3) or use fewer "
                   "interface layers.")
        print(message, file=sys.stderr)
        if popup and popup_box(message + "\n\nExport anyway?", 0x4 | 0x30 | 0x100) != 6:
            return 1
        return 0
    print("Support filament check passed.\n" + report)
    return 0


if __name__ == "__main__":
    sys.exit(main())
