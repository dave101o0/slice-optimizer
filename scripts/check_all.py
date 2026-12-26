#!/usr/bin/env python3
"""Run every G-code check. Use this one script in Orca's Post-processing Scripts.

Exits with an error if any check fails, so the slicer can stop the export.
Usage:  python check_all.py [--no-popup] [--max-purge G] file.gcode
"""
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent


def main():
    args = sys.argv[1:]
    if not args:
        print(__doc__, file=sys.stderr)
        return 2
    gcode, options = args[-1], args[:-1]
    common = ["--no-popup"] if "--no-popup" in options else []
    waste_options = options      # --max-purge / --support-tool only apply here
    result = 0
    for script, extra in (("check_toolchange_collision.py", common),
                          ("check_support_waste.py", waste_options)):
        code = subprocess.run([sys.executable, str(HERE / script), *extra, gcode]).returncode
        result = result or code
    return result


if __name__ == "__main__":
    sys.exit(main())
