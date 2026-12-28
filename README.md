# Orca Optimizer

![The app with a helmet: how it stands now on the left, the Balanced option lying on its side on the right, and the options below](docs/images/app.png)

*A helmet as placed, 4h29m, next to the Balanced option, 2h21m. These are the slicer's estimates, not prints.*

## TL;DR

Give it a Snapmaker Orca or OrcaSlicer project. It slices many variations with the slicer already on your computer,
measures each one, and shows which print faster with fewer supports, and which may fail.

**What it can do**

- **Find a better way up.** It turns the parts around X, Y and Z and slices each rotation.
- **Find faster settings.** For the rotation you pick, it makes a Careful, a Balanced and an Aggressive option.
- **Compare in 3D.** Each one is shown next to your current settings, with its time, supports and filament swaps.
- **Warn about likely failures:** parts that may come loose, plastic printed over air, and tool-change collisions. It never
  saves a project or G-code with a collision.
- **Test your own choices:** another support interface filament, no support gap (Z=0) or another layer height.
- **Save the result** as a new project or as G-code. Past runs are kept, so you can come back to them.

**Why it's useful**

- **It saves trial and error.** By hand, you would turn the part, change a setting, slice, note the time and start over. One
  run around a single axis does that 23 times.
- **It compares real slices.** Every time and weight comes from a file your slicer made, not from a rule of thumb.
- **It shows what a faster print costs you**, such as rougher undersides or a part that holds less firmly.
- **Your work stays safe.** The original project is never changed, and nothing is sent to the printer or the internet.

**Before you rely on it:** this is version 0.9.0, and none of its suggestions has been printed successfully yet. The warnings
are estimates too. Look each option over in Orca's preview and watch the first layers.

See [backlog.md](backlog.md) for what is open and [docs/design.md](docs/design.md) for how it works.

## Use

1. Save your project in Orca (`.3mf`).
2. Double-click `run.cmd` and drop the project on the window.
3. Tick the plates to include, choose what to **Turn around** and press **Try rotations**. Tick **X**, **Y** and
   **Z** in any combination: the parts are turned all the way round each one, one axis at a time. **X and Y
   together** tilts them around both at once instead.
   To test with another support interface filament, Z=0 or another layer height, pick them under
   [**Options**](#options-to-pick-first) first.
4. Scroll through **Rotations tried** and click one. It appears next to your current settings
   in the preview, which stays in place while you scroll. Drag a picture to turn both, Ctrl +
   wheel to zoom. Pink is support interface: expect marks there.
5. Press **Make options for this rotation**. The app then looks for Careful, Balanced and
   Aggressive settings for that plate, standing that way. The rotation is marked **(has
   options)** and they are kept with the run. **As placed now** works too, if you don't want
   to turn anything.
6. Click an option to compare it. Those marked **may come loose** or **over air** have a known
   problem, so read the note above the buttons first.
7. **Save as new project** keeps the settings and the rotation shown, or **Slice to
   G-code** writes printable files. Check either in Orca's preview before printing.
8. After printing, [note how it went](#note-how-a-print-went).

Options are made for one plate at a time. Settings in an Orca project apply to every plate, so
from a project saved with an option, print only the plate it was made for. For several plates,
make options for each and use **Slice to G-code**.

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

## Options to pick first

The **Options** tab has three presets for the next test. **As in project** leaves a setting alone.

- **Support interface filament**: the filament where supports touch the part, one of those in your project.
- **Between support and part**: **Z=0** has no gap and no space between the interface lines, for support
  filament. **0.2 mm gap** is for supports in the part's own plastic.
- **Layer height**: 0.08 to 0.28 mm, as far as your nozzle allows. Thicker is faster, with more visible lines.

Every rotation and option is sliced with what you pick, and none of them changes it again. So with an interface
filament or Z=0 picked, Balanced and Aggressive no longer drop the support filament. **Current** stays your project
as it is, so you see what the presets gain. They go into the projects and G-code you save.

Balanced and Aggressive may leave out the interface where supports stand on the part. They then leave a gap of at least
0.2 mm there, so the support doesn't fuse to it. With Z=0 picked, that interface stays.

With Z=0 and a filament that isn't marked as support material in Orca, the app warns that supports may fuse to the
part. A part with its own value for one of these settings keeps it, and the app names it. Opening another project
clears the presets, and opening a past run brings back the ones it used.

## Which way up, and how firmly it stands

**Around X, Y or Z:** the app slices the plate at every 15 degrees around each axis you tick, 23 rotations
per axis, so all three take 69 slices of each plate and about three times as long as one. It puts the 5 best of
them all on top: those with a hold of 1 or more first, then by time, supports and swaps. Fewer are shown if the rest
may come loose easily or have a new problem. The other angles are listed below them, by axis. Each rotation is
around one axis only, so in Orca you enter one angle for each part. Angles count from how the part stands in your project, and
a flat side at an angle in between is missed. Turning around Z changes little about how firmly a part stands.

**Around X and Y together:** the app turns every part around both in steps of 90, 45, 30 and 15 degrees, and tries every
flat side it can stand on. It scores these directions from the shape alone, then slices the 5
most promising of each step size, 5 flat sides, and the rotation Orca suggests. With several
parts on a plate, it also combines the best way up of each. The best rotations are then sliced
again at 5 more angles around Z.

**Rotations tried** shows a picture of each one, with its time and hold. Click one to compare it
with your current settings. They all have full support, so an option with the same rotation can be
much faster. The angles are what to enter in Orca: first X, then Y, then Z. These
are for comparing. Some are bad ideas, such as anything that may come loose, so read the
warnings before you save one.

**Hold** says how firmly the least well held part on a plate stands. It grows with the area
and width of the part's own foot, falls with its height, and counts support contact for very
little, because supports are made to come off. Brims are not counted. Between similar options,
one where the part itself touches the bed is preferred.

- **1 or more**: sturdy.
- **Below 1**: marked "may come loose".
- **Below 0.5**: only offered if you pick a rotation that can't do better. A 55 mm helmet on a 3 x 10 mm
  foot scored 0.25, and that print failed.

The scale is an estimate based on that one failed print. It knows nothing about a dirty bed,
the wrong temperature or a filament that sticks badly. A tall part can also score well while
resting almost only on supports. That is marked **on supports only**, and comes after every
rotation with a real foot. A body that stood on a thin edge like this came out messy there. How well supports hold is a
guess, so pick another rotation if there is one.

## Swaps against stability

Each option strikes its own balance, in the rotation you picked:

- **Careful** wants every part sturdy, and keeps the support filament.
- **Balanced** wants every part sturdy too, but drops the support filament where that clearly
  saves time, material and swaps.
- **Aggressive** accepts less support, down to a hold of 0.5, if it is much faster.

If the rotation can't reach that, the best way found is used and the warning stays.

Without support filament, supports use the part's own filament with a 0.2 mm gap. They are
harder to remove and leave rougher undersides.

## Past runs

Finished runs are kept with their pictures and a copy of the project, so any option can
be saved or sliced again later. They are in `%LOCALAPPDATA%\OrcaOptimizer\runs`, about
20 to 40 MB per plate, and can be deleted from the **Past runs** tab.

Each run says what it turned around. Those before 0.7 all used X and Y. Runs made before version 0.6 show the options that were made for all plates together. Those before 0.5 do not show the rotations tried. Those before 0.4 were not checked for how firmly parts stand, and before 0.3 not
for parts printed over air. To check one, open it and choose **Test again** under **Plates**.

## Note how a print went

Open the run, select what you printed, pick its plate and press **Note a print...** beside the other buttons. That works
for an option, a rotation and your current settings. Pick how it went: **Went well**, **Came loose from the bed**,
**Printed, but with flaws** (such as rough undersides or supports that were hard to remove), or **Stopped or failed for
another reason**. Add what you saw if you like. The same result can have several prints, and a note can be changed or
removed later.

- A result shows its notes above the buttons, and the list of past runs says which runs have any.
- What came loose is marked **came loose when printed** wherever it is shown. It is marked on that plate of that run
  only, not on other options that stand the same way.
- The note is kept with what the app predicted for it: each part's hold and foot, and the warnings.
- Notes don't change any score or option. They are collected to check the hold score against later.
- Deleting a run deletes its notes too.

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
build tools, which are needed. They take administrator rights. Without them, use the GNU toolchain instead: start
the installer as `rustup-init.exe --default-host x86_64-pc-windows-gnu`, and add MinGW-w64, which it also needs:

    winget install BrechtSanders.WinLibs.POSIX.MSVCRT

Open a new terminal afterwards. Then, in this folder:

    cargo test --release
    cargo build --release

The app is then in `target/release`. `run.cmd` does the second step and starts the app. Without Rust, it starts the
last version that was built.

## Command line

    orca-optimizer --cli project.3mf [--plates 1,3] [--jobs N] [--orca PATH]
                   [--turn x,y,z|xy] [--interface N] [--gap 0|0.2] [--layer 0.16]
                   [--rotation best|now|ID] [--export balanced --to FOLDER]

`--turn` is what to turn around, X if you leave it out. Give one axis or several with commas, such as `x,y,z`, to try
each on its own. `xy` without a comma tilts around both at once. `--interface`, `--gap` and `--layer` are the presets of the
**Options** tab.
Without `--rotation` it only tries the rotations and lists them with their IDs.

## What is in this folder

| Path | Contents |
| --- | --- |
| `run.cmd` | Starts the app, and builds it first if Rust is installed |
| `target/release/` | The app itself, once built. Not on GitHub: [build it](#build-it) |
| `src/` | Its source |
| `scripts/` | The Python checks for Orca |
| `prints/` | G-code ready to try: plates 1, 2 and 4 of `200头` in Balanced. Not on GitHub |
| `samples/` | The print that failed, to test the hold score with |
| `docs/design.md` | How it works, and why |
| `backlog.md` | What is done and what is next |
| `AGENTS.md`, `.claude/` | Rules for coding agents |
| `provinence/` | Every session and decision |
