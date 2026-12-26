# Design

How the slice optimizer works, and why. The [README](../README.md) is for using it. Reasons and dates for each choice
are in [decisions.md](../provinence/decisions.md).

## The idea

Orca is already on the computer and has a command line. So the app doesn't slice anything itself: it writes changed
copies of a project, has Orca slice them, measures the G-code, and picks the best. Whatever it recommends has really
been sliced.

```mermaid
flowchart TD
    P[Project .3mf] --> B[Slice the current settings 3 times]
    B --> R[Score every way up from the mesh]
    R --> S[Slice the 8 best and Orca's own]
    S --> M[Combine each part's best way up, slice again]
    M --> L[Slice every setting on its own]
    L --> C[Combine settings: Careful, Balanced, Aggressive]
    C --> F[Add support where something droops or is loose]
    F --> O[Try without support filament where it causes swaps]
    O --> E[Best way for each plate and option]
```

All of this is `optimise` in `src/engine.rs`. The current settings are sliced three times because tree supports come out
a little different each time. Gains smaller than that spread are ignored.

## Modules

| File | Job |
|---|---|
| `project.rs` | Reads a `.3mf`, writes copies with other settings, per-part settings or rotations |
| `orient.rs` | Scores ways up from the mesh, and turns one into a placement |
| `gcode.rs` | Reads G-code once: time, material, swaps, collisions. Feeds the next three |
| `air.rs` | Finds plastic printed over air |
| `hold.rs` | Estimates how firmly each part stands |
| `preview.rs` | Small 3D previews, drawn without a graphics card |
| `engine.rs` | Runs the slicer and chooses the options |
| `store.rs` | Past runs on disk |
| `app.rs`, `main.rs` | The window and the command line |

## What an option costs

`score` compares a plate with the current settings, which are 1.0. Lower is better:

    0.4 x time + 0.4 x (supports + prime tower) + 0.2 x filament swaps

Swaps count by themselves, on top of the time and material they use, because each is a chance for something to go wrong.
Without swaps or supports to compare, the rest is reweighted. A plate that isn't sturdy costs up to twice as much, or up
to 30% more in Aggressive.

## Checks that can rule an option out

| Check | Limit | Where it comes from |
|---|---|---|
| Tool change near or below the top of the print | Never offered | The first crash: *No sparse layers* let the tower lag behind |
| Parts or tower overlapping, or off the bed | Not if the current settings don't | Turning parts can cause it |
| Printed over air | 3 mm² on a plate | Smaller areas didn't matter. Bridges up to 10 mm are left out |
| Hold | 1.0 is sturdy, 0.5 is the least offered | The print that failed scored 0.25 |

For most checks, an option passes if it's no worse than the current settings. Hold is stricter: being as bad as now is
only accepted when no better way was found. The looser rule was tried first, and Balanced kept the setup that had failed.

## Hold

The nozzle pushes a part sideways, and the push levers harder the taller the part gets. Hold is the resistance of the
contact area to tipping over its weakest side, divided by the part's height.

- The part's own first layer counts in full.
- Support contact counts for 2%, because it is made to break off.
- Brims don't count. In the failed print the brim stayed on the bed and the part tore away from it.
- A part with less than 10 mm² of its own on the bed relies on supports alone. That counts against it a little, even
  with a good score. It turned out too little to change plate 3, see [backlog.md](../backlog.md).

**How far to trust it:** the scale rests on one failed print, and the 2% is a guess. Lying the helmet on its side came
first at every weight tried from 0 to 30%, but the order below that changed. It can't see a dirty bed, a wrong
temperature or a filament that doesn't stick.

![The failed print: support pads and brim still on the bed, the helmet gone](images/failed-print.jpg)

Plate 1 of the test project, a 55 mm tall helmet, full support unless noted:

| Way up | Time | Swaps | Own foot | Hold |
|---|---|---|---|---|
| Orca's rotation, critical supports only: **failed** | 1h49m | 36 | 43 mm² | 0.25 |
| Orca's rotation | 2h46m | 172 | 43 mm² | 0.67 |
| Tilted back on its collar | 3h03m | 194 | 97 mm² | 0.52 |
| On its side | 4h00m | 282 | 113 mm² | 2.9 |
| As designed | 4h21m | 294 | 9 mm² | 1.5 |

## Which way up

Orca's auto-orient gives one answer and doesn't say how well the part will stand. The app scores about 400 directions
from the mesh in under half a second: every 15° around X and Y, and every flat face of 10 mm² or more. The flat faces
matter. Tilting the helmet 8° off one cut its foot from 88 to 3 mm², so a grid alone would miss it.

Eight go on to be sliced, chosen in turn for being quick, quick while sturdy, and as firm as possible. Turning around Z
barely changed time or hold, so it is only used to make a turned part take less room.

Parts on one plate rarely all stand well in the same attempt. `mix` takes each part's own best result and slices that
combination too. It needs different part names, because Orca reports parts by name.

Two rotations are kept for each plate: the sturdiest good one, and the quickest for Aggressive.

## The options

| | Careful | Balanced | Aggressive | Rotate only |
|---|---|---|---|---|
| Settings it may change | Low risk | Low and medium | All | None |
| Every part sturdy | Yes | Yes | Down to 0.5 | Yes |
| Fixes what already prints over air | Yes | No | No | No |
| May drop support filament on a plate | No | If it gains about 10% | If it gains about 10% | No |

These are goals: if no way to print a plate reaches them, the best one found is offered with its warning.

Most settings apply to the whole project. Rotation, extra support and dropping support filament are decided for each
plate, and saved on the parts. That only works if the plate shares no parts with another.

Support gets fuller in two steps: *Support critical regions only* off, then *Remove small overhangs* off too. Without
support filament, supports use the part's own filament with a 0.2 mm gap. Then a plate needs no swaps and no prime
tower, but supports are harder to remove and undersides are rougher.

## Results on the test project

`200头.3mf`, all four plates, version 0.4.0, about 7 minutes of slicing:

| | Time | Swaps | Over air | Lowest hold |
|---|---|---|---|---|
| Current settings | 10h12m | 735 | 203 mm² | 0.1 |
| Rotate only | 10h46m | 765 | 2 mm² | 1.5 |
| Careful | 10h05m | 767 | 2 mm² | 1.5 |
| Balanced | 7h51m | 457 | 2 mm² | 1.6 |
| Aggressive | 4h31m | 196 | 50 mm² | 0.5 |

Plate 1 in Balanced lies on its side without support filament: 2h29m and no swaps, against 4h30m and 276 now, with a hold
of 3.1. The exported plates passed the collision check. None of this has been printed.

## Things to know about Orca

- The command line refuses projects with post-processing scripts, so copies for slicing leave them out.
- Its own tower conflict check gives false alarms there. The app passes `--no-check` and uses its own.
- Supports painted by hand turn with the part, and may end up in the wrong place.
- `--orient 1` prints the direction it chose to the log, but doesn't save it. The app works out the placement itself.

## Past runs

Each run is a folder in `%LOCALAPPDATA%\OrcaOptimizer\runs` with a copy of the project, `run.json`, and a preview for
every result. Runs from older versions still open and say what they weren't checked for.
