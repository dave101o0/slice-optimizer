# G-code check scripts

These stop Snapmaker Orca or OrcaSlicer from exporting G-code that could crash the
printer or waste support filament. They only read the G-code and never change it.
They need Python 3 and nothing else.

| Script | What it does |
| --- | --- |
| `check_all.py` | Runs both checks below. This is the one to add to Orca. |
| `check_toolchange_collision.py` | Blocks the export if the nozzle would change tools, or travel away from the prime tower, below the top of the print. |
| `check_support_waste.py` | Blocks the export if support filament prints tower walls or anything except support interface. Asks first if purging uses too much of it. |
| `optimize_print.py`, `.bat` | The first version of the optimizer, for one plate and without rotation. Orca Optimizer replaces it. |

Keep the scripts in the same folder, because they use each other.

## Add the checks to Orca

1. Find your Python path by running `py -3 -c "import sys; print(sys.executable)"`.
2. In Orca, turn on **Advanced** and open **Process > Others > Post-processing Scripts**.
3. Add one line, with your own two paths:

       "C:\path\to\python.exe" "C:\path\to\slice-optimizer\scripts\check_all.py"

4. Save the process profile. Repeat for each profile you use.

The checks run when you export or send the G-code, not when you slice. If you move this
folder, update the line in Orca.

## Check a file by hand

    py -3 check_all.py "C:\path\to\print.gcode"

The exit code is 0 if the file passes. Options:

- `--no-popup`: print the result without showing a window.
- `--max-purge G`: grams of support filament that may be purged before it asks.
- `--support-tool N`: the toolhead with support filament (1-4), if it is not detected.

## Test the checks

From the repository's main folder:

    py -3 -B -m unittest discover -s scripts

The tests use made-up G-code. They don't start the slicer or open a window.

## What causes the collision

**No sparse layers** (`wipe_tower_no_sparse_layers`) in the prime tower settings lets the
tower fall behind the height of the print. The nozzle then goes down to the tower, below
the top of the model, and can hit it. Leave that setting off.
