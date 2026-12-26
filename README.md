# Orca Optimizer

Finds faster, lower-support settings for a Snapmaker Orca or OrcaSlicer project.
It slices variations of your project with the slicer already on the computer,
measures each one, and lets you save the best as a new project. The original file
is never changed and nothing is sent to the printer.

Version 0.4.0. None of its suggestions has been printed successfully yet, so look each one
over in Orca's preview and watch the first layers. See [backlog.md](backlog.md) for what is
open and [docs/design.md](docs/design.md) for how it works.

## Use

1. Save your project in Orca (`.3mf`).
2. Run `orca-optimizer.exe` and drop the project on the window.
3. Tick the plates to include and press **Find faster settings**.
4. Click an option to compare it with your current settings. Drag a picture to turn
   both, Ctrl + wheel to zoom. Pink is support interface: expect marks there.
5. Options marked **may come loose** or **over air** have a known problem. Read the note
   under the pictures first.
6. **Save as new project** keeps the settings and the rotation shown, or **Slice to
   G-code** writes printable files. Check either in Orca's preview before printing.

All plates in a project share one set of settings, so options are chosen for the
ticked plates together. To tune one plate by itself, tick only that plate. Rotation is
decided for each plate separately.

## Parts printed over air

Every slice is checked for plastic that is printed with nothing under it, because it may
droop. These areas are orange in the pictures and listed under the option, with a **Show**
button. Straight bridges up to 10 mm are left out, and so are areas under 3 mm² on a plate.

- **Careful** also fixes areas that your current settings already print over air, so some
  plates may take longer than now.
- **Every other option** only fixes areas that your current settings do not have.

Where an option would droop, the app slices that plate again with *Support critical regions
only* turned off, then with *Remove small overhangs* off too, and keeps the best result that
no longer droops. The change is saved for the parts on that plate only. If neither helps,
the option keeps its warning.

Anything within 0.4 mm above a support or the bed counts as held up. The check works from
the sliced file, so it cannot tell how well your printer cools or bridges.

## Which way up, and how firmly it stands

The app tries every part in 15 degree steps around X and Y, and on every flat face it can
stand on. It scores a few hundred directions from the shape alone, then slices the 8 most
promising ones and the rotation Orca suggests. With several parts on a plate, it also combines
the best way up of each. Parts are turned around Z only to take up less room.

**Hold** says how firmly the least well held part on a plate stands. It grows with the area
and width of the part's own foot, falls with its height, and counts support contact for very
little, because supports are made to come off. Brims are not counted. Between similar options,
one where the part itself touches the bed is preferred.

- **1 or more**: sturdy.
- **Below 1**: marked "may come loose".
- **Below 0.5**: only offered when nothing better was found. A 55 mm helmet on a 3 x 10 mm
  foot scored 0.25, and that print failed.

The scale is an estimate based on that one failed print. It knows nothing about a dirty bed,
the wrong temperature or a filament that sticks badly. A tall part can also score well while
resting almost only on supports, without a warning, so check the first layer in Orca.

## Swaps against stability

Each option strikes its own balance, for each plate separately:

- **Careful** wants every part sturdy, and keeps the support filament.
- **Balanced** wants every part sturdy too, but drops the support filament on plates where
  that clearly saves time, material and swaps.
- **Aggressive** accepts a less firm position, down to a hold of 0.5, if it is much faster.

If no way to print a plate reaches that, the best one found is used and the warning stays.

Without support filament, supports use the part's own filament with a 0.2 mm gap. They are
harder to remove and leave rougher undersides.

## Past runs

Finished runs are kept with their pictures and a copy of the project, so any option can
be saved or sliced again later. They are in `%LOCALAPPDATA%\OrcaOptimizer\runs`, about
7 MB per plate, and can be deleted from the **Past runs** tab.

Runs made before version 0.4 were not checked for how firmly parts stand, and before 0.3 not
for parts printed over air. To check one, open it and choose **Test again** under **Plates**.

## Check scripts

[scripts](scripts/README.md) holds the Python checks that Orca can run at each export, to
block G-code with a tool-change collision or wasted support filament. The app has its own
collision check built in and does not need them.

The slicer's command line refuses projects with post-processing scripts, so the app leaves
them out while testing and in **Slice to G-code**. **Save as new project** keeps them.

## Move it to another computer

On 64-bit Windows, copy `orca-optimizer.exe`. It needs Snapmaker Orca or OrcaSlicer
installed there; if it is not found, use **Change...** to point to it.

Only Windows with Snapmaker Orca 2.4.3 has been tested. For macOS or Linux, build it there.

## Build it

Install Rust from https://rustup.rs. On Windows its installer also offers the Visual Studio
build tools, which are needed. Then, in this folder:

    cargo test --release
    cargo build --release

The app is then in `target/release`. Copy it to this folder to replace the old one.

## Command line

    orca-optimizer --cli project.3mf [--plates 1,3] [--jobs N] [--orca PATH]
                   [--export balanced --to FOLDER]

## What is in this folder

| Path | Contents |
| --- | --- |
| `orca-optimizer.exe` | The app |
| `src/` | Its source |
| `scripts/` | The Python checks for Orca |
| `prints/` | G-code ready to try: plates 1, 2 and 4 of `200头` in Balanced |
| `samples/` | The print that failed, to test the hold score with |
| `docs/design.md` | How it works, and why |
| `backlog.md` | What is done and what is next |
| `AGENTS.md`, `.claude/` | Rules for coding agents |
| `provinence/` | Every session and decision |
