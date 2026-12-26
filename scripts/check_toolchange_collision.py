#!/usr/bin/env python3
"""Snapmaker Orca / OrcaSlicer post-processing check for tool-change collisions.

Simulates nozzle height through the sliced G-code and blocks the export
(exit code 1) if the nozzle is not safely above the printed model when it leaves
for the tool dock, or if it travels away from the prime tower below the model top.

The G-code is only read, never changed.

Usage:  python check_toolchange_collision.py [--no-popup] [--min-clearance MM] file.gcode
"""
import argparse
import re
import sys

AXIS = re.compile(r"([XYZE])([-+]?(?:\d+\.?\d*|\.\d+))")
TOOL = re.compile(r"T\d+$")
MOVES = ("G0", "G1", "G2", "G3")
TRAVEL_TOLERANCE = 0.3   # mm below the model top before a travel move counts
TOWER_MARGIN = 3.0       # mm around the tower that still counts as "at the tower"


def analyse(path, min_clearance):
    x = y = z = None
    relative = e_relative = by_object = no_sparse = False
    e_pos = 0.0
    top = 0.0            # highest model/support extrusion so far
    kind = ""            # current ;TYPE:
    tool = None
    percent = 0
    changes = 0
    model_moves = 0
    tower = None         # xmin, ymin, xmax, ymax
    problems = []

    def at_tower(px, py):
        if tower is None or px is None or py is None:
            return False
        return (tower[0] - TOWER_MARGIN <= px <= tower[2] + TOWER_MARGIN
                and tower[1] - TOWER_MARGIN <= py <= tower[3] + TOWER_MARGIN)

    with open(path, encoding="utf-8", errors="replace") as handle:
        for number, raw in enumerate(handle, 1):
            line = raw.strip()
            if not line:
                continue
            if line[0] == ";":
                if line.startswith(";TYPE:"):
                    kind = line[6:].strip().lower()
                elif line.startswith("; print_sequence") and "by object" in line:
                    by_object = True
                elif re.match(r"; wipe_tower_no_sparse_layers\s*=\s*1", line):
                    no_sparse = True
                continue

            code = line.split(";", 1)[0].strip()
            if not code:
                continue
            command = code.split(None, 1)[0]

            if command == "G90":
                relative = False
            elif command == "G91":
                relative = True
            elif command == "M82":
                e_relative = False
            elif command == "M83":
                e_relative = True
            elif command == "G92":
                values = dict(AXIS.findall(code))
                if "E" in values:
                    e_pos = float(values["E"])
            elif command == "M73":
                match = re.search(r"P(\d+)", code)
                if match:
                    percent = int(match.group(1))
            elif TOOL.match(command):
                if tool is not None and command != tool:
                    changes += 1
                    if top > 0 and z is not None and z - top < min_clearance:
                        problems.append(("tool change", number, percent, z, top))
                tool = command
            elif command in MOVES:
                values = {k: float(v) for k, v in AXIS.findall(code)}
                old_x, old_y = x, y
                if relative:
                    x = (x or 0.0) + values["X"] if "X" in values else x
                    y = (y or 0.0) + values["Y"] if "Y" in values else y
                    z = (z or 0.0) + values["Z"] if "Z" in values else z
                else:
                    x = values.get("X", x)
                    y = values.get("Y", y)
                    z = values.get("Z", z)
                extruded = 0.0
                if "E" in values:
                    if e_relative:
                        extruded = values["E"]
                    else:
                        extruded = values["E"] - e_pos
                        e_pos = values["E"]
                if ("X" not in values and "Y" not in values) or z is None:
                    continue
                if extruded > 0:
                    if kind in ("prime tower", "wipe tower"):
                        if x is not None and y is not None:
                            tower = ([x, y, x, y] if tower is None else
                                     [min(tower[0], x), min(tower[1], y),
                                      max(tower[2], x), max(tower[3], y)])
                    elif kind not in ("", "custom"):
                        model_moves += 1
                        top = max(top, z)
                elif (extruded == 0 and top > 0 and z < top - TRAVEL_TOLERANCE
                      and at_tower(old_x, old_y) and not at_tower(x, y)):
                    problems.append(("travel move", number, percent, z, top))

    if by_object:   # finished objects are legitimately taller than the current one
        problems = [p for p in problems if p[0] == "tool change"]
    return problems, changes, no_sparse, model_moves


def show(message, popup):
    print(message, file=sys.stderr)
    if popup and sys.platform == "win32":
        import ctypes
        # OK button + error icon + foreground + topmost
        ctypes.windll.user32.MessageBoxW(
            None, message, "Tool-change collision check", 0x10 | 0x10000 | 0x40000)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("gcode")
    parser.add_argument("--no-popup", action="store_true")
    parser.add_argument("--min-clearance", type=float, default=0.5,
                        help="required nozzle height above the model, mm (default 0.5)")
    args = parser.parse_args()
    popup = not args.no_popup

    try:
        problems, changes, no_sparse, model_moves = analyse(args.gcode, args.min_clearance)
    except Exception as error:
        show(f"The collision check could not run, so this file is NOT verified.\n\n{error}", popup)
        return 2
    if model_moves == 0:
        show("The collision check found no model moves it recognises, "
             "so this file is NOT verified.", popup)
        return 2

    if not problems:
        print(f"Collision check passed ({changes} tool changes checked).")
        return 0

    what, number, percent, z, top = problems[0]
    worst = min(problems, key=lambda p: p[3] - p[4])
    message = (
        "DO NOT PRINT: the nozzle may hit the model.\n\n"
        f"Problem moves: {len(problems)} (of {changes} tool changes)\n"
        f"First: {what} at about {percent}% (G-code line {number})\n"
        f"   Nozzle Z {z:.2f} mm, model top {top:.2f} mm\n"
        f"Worst: nozzle {worst[3] - worst[4]:+.2f} mm relative to the model top\n\n")
    if no_sparse:
        message += "Fix: turn OFF \"No sparse layers\" in the prime tower settings, then slice again."
    else:
        message += "Check the prime tower and the change-filament G-code, then slice again."
    show(message, popup)
    return 1


if __name__ == "__main__":
    sys.exit(main())
