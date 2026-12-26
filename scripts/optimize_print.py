#!/usr/bin/env python3
"""Find faster, lower-support settings for a Snapmaker Orca project (.3mf).

Slices copies of the project from the command line with one setting changed at a
time, measures the real result, then combines the changes that helped into up to
three options and saves each as a NEW .3mf. The original is never modified and
nothing is sent to the printer.

Usage:  python optimize_print.py project.3mf [--plate 1] [--jobs 4]
"""
import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_support_waste as waste
import check_toolchange_collision as collision

ORCA = r"C:\Program Files\Snapmaker_Orca\snapmaker-orca.exe"
SETTINGS = "Metadata/project_settings.config"
SUPPORT = ("support", "support transition", "support interface")
MIN_GAIN = 0.01       # ignore changes that improve the score by less than this

# (risk, group, description, what to watch for, settings). One change is picked per group.
# "@main" means the filament already used for the walls.
LEVERS = [
    ("low", "infill", "Infill 10%", "slightly weaker inside", {"sparse_infill_density": "10%"}),
    ("low", "angle", "Support angle 30", "steeper overhangs left unsupported", {"support_threshold_angle": "30"}),
    ("low", "prime", "Prime volume 40", "less nozzle priming", {"prime_volume": "40"}),
    ("medium", "angle", "Support angle 25", "some overhangs may droop", {"support_threshold_angle": "25"}),
    ("medium", "prime", "Prime volume 30", "possible weak lines after swaps", {"prime_volume": "30"}),
    ("medium", "top", "2 top interface layers", "slightly rougher undersides", {"support_interface_top_layers": "2"}),
    ("medium", "bottom", "No bottom interface", "marks where supports stand on the model", {"support_interface_bottom_layers": "0"}),
    ("high", "angle", "Support angle 20", "overhangs likely to droop", {"support_threshold_angle": "20"}),
    ("high", "plate", "Supports from bed only", "areas above the model get no support", {"support_on_build_plate_only": "1"}),
    ("high", "layer", "Layer height 0.16", "more visible layer lines", {"layer_height": "0.16"}),
    ("high", "interface", "No support PLA (main color, 0.2 gap)", "harder removal, rougher undersides",
     {"support_interface_filament": "@main", "support_top_z_distance": "0.2",
      "support_bottom_z_distance": "0.2", "support_interface_spacing": "0.5",
      "support_bottom_interface_spacing": "0.5"}),
]
TIERS = [("careful", ("low",)), ("balanced", ("low", "medium")), ("aggressive", ("low", "medium", "high"))]


def write_variant(source, target, changes):
    with zipfile.ZipFile(source) as zin, zipfile.ZipFile(target, "w", zipfile.ZIP_DEFLATED) as zout:
        for item in zin.infolist():
            data = zin.read(item.filename)
            if item.filename == SETTINGS and changes:
                config = json.loads(data)
                for key, value in changes.items():
                    if value == "@main":
                        value = str(config["wall_filament"])
                    old = config.get(key)
                    config[key] = [value] * len(old) if isinstance(old, list) else value
                changed = config.get("different_settings_to_system")
                if isinstance(changed, list) and changed:   # so Orca shows them as modified
                    changed[0] = ";".join(sorted(set(filter(None, changed[0].split(";"))) | set(changes)))
                data = json.dumps(config, ensure_ascii=False, indent=4).encode("utf-8")
            zout.writestr(item, data)


def seconds(text):
    units = {"d": 86400, "h": 3600, "m": 60, "s": 1}
    return sum(int(n) * units[u] for n, u in re.findall(r"(\d+)([dhms])", text))


def tower_overlap(path):
    """True if any model/support line enters the tower's bounding box (conservative)."""
    axis = re.compile(r"([XYE])(-?(?:\d+\.?\d*|\.\d+))")
    x = y = 0.0
    kind = ""
    tower, model = [], []
    with open(path, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            if line.startswith(";TYPE:"):
                kind = line[6:].strip().lower()
            elif line.startswith("G1 "):
                v = dict(axis.findall(line.split(";", 1)[0]))
                nx, ny = float(v.get("X", x)), float(v.get("Y", y))
                if ("X" in v or "Y" in v) and float(v.get("E", 0)) > 0 and kind not in ("", "custom"):
                    (tower if kind in waste.TOWER else model).append((x, y, nx, ny))
                x, y = nx, ny
    if not tower:
        return False
    x0 = min(min(s[0], s[2]) for s in tower); x1 = max(max(s[0], s[2]) for s in tower)
    y0 = min(min(s[1], s[3]) for s in tower); y1 = max(max(s[1], s[3]) for s in tower)
    return any(max(a, c) > x0 and min(a, c) < x1 and max(b, d) > y0 and min(b, d) < y1
               for a, b, c, d in model)


def slice_and_measure(job):
    name, source, changes, plate, orca, orient = job
    folder = Path(tempfile.mkdtemp(prefix="orca_opt_"))
    try:
        project = folder / "p.3mf"
        write_variant(source, project, changes)
        # --no-check: the CLI reports false tower conflicts; tower_overlap() replaces it.
        try:
            run = subprocess.run([orca, "--debug", "1", "--no-check",
                                  *(["--orient", "1"] if orient else []), "--slice", str(plate),
                                  "--outputdir", str(folder), str(project)],
                                 capture_output=True, text=True, errors="replace", timeout=600)
        except subprocess.TimeoutExpired:
            return {"name": name, "error": "slicing took over 10 minutes"}
        gcode = folder / f"plate_{plate}.gcode"
        if run.returncode or not gcode.exists():
            lines = [l for l in (run.stdout + run.stderr).splitlines() if l.strip()]
            return {"name": name, "error": lines[-1][:150] if lines else f"exit {run.returncode}"}

        text = gcode.read_text(encoding="utf-8", errors="replace")
        found = re.search(r"; estimated printing time \(normal mode\) = (.+)", text)
        total = re.search(r"; total filament used \[g\] = ([\d.]+)", text)
        swaps = re.search(r"; total filament change = (\d+)", text)
        if not found or not total:
            return {"name": name, "error": "no time estimate in the G-code"}
        settings, used, _ = waste.analyse(gcode)
        density = waste.numbers(settings["filament_density"])
        soluble = [i for i, v in enumerate(waste.numbers(settings.get("filament_is_support", ""))) if v]

        def grams(tool, mm):
            return mm * 2.40528 / 1000 * density[tool]
        problems = collision.analyse(gcode, 0.5)[0]
        warnings = (["COLLISION RISK"] if problems else []) + (["TOWER OVERLAP"] if tower_overlap(gcode) else [])
        return {
            "name": name, "error": None, "time": seconds(found.group(1)),
            "total": float(total.group(1)),
            "support": sum(grams(t, mm) for (t, f), mm in used.items() if f in SUPPORT),
            "tower": sum(grams(t, mm) for (t, f), mm in used.items() if f.startswith("tower")),
            "special": sum(grams(t, mm) for (t, f), mm in used.items() if t in soluble),
            "swaps": int(swaps.group(1)) if swaps else 0, "warnings": warnings,
        }
    except Exception as error:
        return {"name": name, "error": f"{type(error).__name__}: {error}"}
    finally:
        shutil.rmtree(folder, ignore_errors=True)


def score(result, base):
    """Lower is better: half print time, half support plus tower material."""
    material = (result["support"] + result["tower"]) / max(base["support"] + base["tower"], 0.01)
    return 0.5 * result["time"] / base["time"] + 0.5 * material


def row(result, base):
    if result["error"]:
        return f"{result['name']:<38} FAILED: {result['error']}"
    minutes = round(result["time"] / 60)
    delta = round((result["time"] - base["time"]) / 60)
    return (f"{result['name']:<38} {minutes // 60}h{minutes % 60:02d}m {delta:>+5}m "
            f"{result['support']:>8.1f} {result['special']:>8.1f} {result['tower']:>7.1f} "
            f"{result['total']:>7.1f} {result['swaps']:>6}  {' '.join(result['warnings'])}")


def main():
    for stream in (sys.stdout, sys.stderr):
        stream.reconfigure(encoding="utf-8", errors="replace")
    parser = argparse.ArgumentParser()
    parser.add_argument("project", type=Path)
    parser.add_argument("--plate", type=int, default=1)
    parser.add_argument("--jobs", type=int, default=min(5, max(1, (os.cpu_count() or 3) // 3)))
    parser.add_argument("--orca", default=ORCA)
    args = parser.parse_args()
    if args.project.suffix.lower() != ".3mf" or not args.project.is_file():
        parser.error("give a .3mf project saved from Snapmaker Orca")
    with zipfile.ZipFile(args.project) as archive:
        if SETTINGS not in archive.namelist():
            parser.error("this .3mf has no saved print settings; save it as a project in Orca first")

    source = str(args.project.resolve())
    print(f"Testing {len(LEVERS)} changes on plate {args.plate}. Please wait...\n", flush=True)
    header = (f"{'':<38} {'time':>5} {'change':>6} {'support':>8} {'supPLA':>8} {'tower':>7} "
              f"{'total g':>7} {'swaps':>6}")
    with ProcessPoolExecutor(args.jobs) as pool:
        jobs = [("Current settings", source, {}, args.plate, args.orca, False),
                ("Auto-orient only", source, {}, args.plate, args.orca, True)]
        jobs += [(l[2], source, l[4], args.plate, args.orca, False) for l in LEVERS]
        base, oriented, *results = pool.map(slice_and_measure, jobs)
        if base["error"]:
            print(f"Could not slice the original project: {base['error']}", file=sys.stderr)
            return 1
        print(header)
        print(row(base, base))
        print(row(oriented, base))
        for result in results:
            print(row(result, base), flush=True)

        plans, seen = [], set()
        for tier, risks in TIERS:
            best = {}
            for lever, result in zip(LEVERS, results):
                if lever[0] not in risks or result["error"] or result["warnings"]:
                    continue
                gain = 1 - score(result, base)
                if gain >= MIN_GAIN and gain > best.get(lever[1], (0,))[0]:
                    best[lever[1]] = (gain, lever)
            if "interface" in best:      # no support PLA means nothing to prime
                best.pop("prime", None)
            chosen = [lever for _, lever in best.values()]
            key = tuple(sorted(l[2] for l in chosen))
            if chosen and key not in seen:
                seen.add(key)
                plans.append((tier, chosen, {k: v for l in chosen for k, v in l[4].items()}))
        final = [(t.upper(), source, c, args.plate, args.orca, False) for t, _, c in plans]
        final += [("  + auto-orient", source, c, args.plate, args.orca, True) for _, _, c in plans]
        measured = list(pool.map(slice_and_measure, final))
        combined, combined_oriented = measured[:len(plans)], measured[len(plans):]

    print("\nCOMBINED OPTIONS\n" + header)
    for (tier, chosen, changes), result, turned in zip(plans, combined, combined_oriented):
        print("\n" + row(result, base))
        print(row(turned, base))
        for lever in chosen:
            print(f"    - {lever[2]}: {lever[3]}")
        if result["error"] or result["warnings"]:
            print("    NOT SAVED because of the problem above.")
            continue
        target = args.project.with_name(f"{args.project.stem}-plate{args.plate}-{tier}.3mf")
        number = 2
        while target.exists():
            target = args.project.with_name(f"{args.project.stem}-plate{args.plate}-{tier}-{number}.3mf")
            number += 1
        write_variant(source, target, changes)
        print(f"    Saved: {target}")
    print("\nsupport / tower / supPLA are grams; supPLA includes its purge. Open an option in "
          "Orca,\ncheck the overhangs in the preview, then slice and export it as usual.\n"
          "Saved files are NOT rotated. To get the auto-orient result, select the parts in Orca "
          "and\nuse its Auto orient button, then check bed contact and where the support marks will be.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
