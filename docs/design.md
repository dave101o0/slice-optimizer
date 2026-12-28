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
    B --> A[Single axes: slice every 15° around each]
    A --> M
    B --> R[Two axes: score every way up from the mesh]
    R --> S[Slice the 5 best of each step size, 5 flat sides and Orca's own]
    S --> M[Combine each part's best way up, slice again]
    M --> Z[Two axes: turn the best ones around Z, slice again]
    M --> U{User picks a rotation}
    Z --> U
    U --> L[In that rotation, slice every setting on its own]
    L --> C[Combine settings: Careful, Balanced, Aggressive]
    C --> F[Add support where something droops or is loose]
    F --> O[Try without support filament where it causes swaps]
    O --> E[Best way for each option]
```

This is two steps in `src/engine.rs`. `try_plates` does everything up to the user's pick, for all plates. `make_options`
does the rest, for one plate in one rotation, only when asked. Before 0.6 one run did it all: it chose the rotation
itself and tested every setting on the plate as it stood in the project. Now settings are tested in the rotation they
are for, because what helps in one can be useless in another.

The current settings are sliced three times because tree supports come out
a little different each time. Gains smaller than that spread are ignored.

## Presets

Before a run the user can pick a support interface filament, a gap (`Z=0` or 0.2 mm) and a layer height, in the
**Options** tab. `Preset` in `src/preset.rs` holds them, and the run stores them.

- **They go into every slice except the current settings.** So the comparison shows what they gain or cost, and the
  rotations are ranked with the settings they will be printed with.
- **No option changes them again.** `open_levers` leaves out each setting that would, and Balanced and Aggressive only try
  without support filament if that fits what was picked. With an interface filament or `Z=0` picked, it doesn't.
- **`Z=0`** sets the top and bottom distance and both interface spacings to 0, as the user's own "z=0" profiles in Orca do.
  The interface pattern stays as it is in the project.
- **Layer heights** are those Snapmaker has a profile for on the U1, from 0.08 to 0.28 mm, within the printer's limits and at
  most 70% of the smallest nozzle.
- **They're refused before anything is sliced** if the project has no such filament or the nozzle can't do the height.
- **They belong to one project.** Opening another clears them, because filament 2 can be something else there. A past run
  brings back its own.

With no gap, supports in ordinary filament can fuse to the part, and nothing in the sliced file shows it. The app warns when
the gap is 0 and the interface filament isn't marked as support material. This rests on that mark only: it doesn't know which
plastics stick to each other. Parts with their own value for a picked setting keep it, and the app names them.

Trying other presets takes a new run, rotations included.

## Modules

| File | Job |
|---|---|
| `project.rs` | Reads a `.3mf`, writes copies with other settings, per-part settings or rotations |
| `preset.rs` | The settings the user picks before a run, and what to know about them |
| `orient.rs` | Scores ways up from the mesh, and turns one into a placement with its X, Y and Z angles |
| `gcode.rs` | Reads G-code once: time, material, swaps, collisions. Feeds the next three |
| `air.rs` | Finds plastic printed over air |
| `hold.rs` | Estimates how firmly each part stands |
| `preview.rs` | Small 3D previews, drawn without a graphics card |
| `engine.rs` | Runs the slicer and chooses the options |
| `store.rs` | Past runs on disk |
| `notes.rs` | How prints of a run went, as the user noted it |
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
only accepted when the picked rotation has no better way. The looser rule was tried first, and Balanced kept the setup that had failed.

A plate can also carry a note that rules nothing out: **support ironing is on, but Orca left it out**. The app reads this from
the sliced file: the setting is on, there is a support interface, and it isn't ironed. Snapmaker Orca 2.4.3 has no
ironing for tree supports in the Slim, Strong or Hybrid style, and doesn't say so. Ironing of supports and of the part have the same
label. Supports are ironed right after they are printed, so ironing that follows a support counts as support.

**No bottom interface** always comes with a gap of at least 0.2 mm under the supports. Supports that stand on the part would otherwise be printed
straight onto it in the same filament, and can fuse. Balanced did that to the body `UG06_C-22`, whose project has no gap, on about 117 mm². With a
gap of 0.2 mm it was 0 to 1 mm², in Slim and Snug supports, at 0.16 and 0.28 mm layers. That was measured on that one part, with a script
that isn't part of the app: the app follows the settings and doesn't measure it in the sliced file.

- With layers above 0.28 mm, the thickest one measured, the gap has to be a full layer. The slicer makes gaps out of whole layers.
- It isn't offered when the user picked `Z=0`, or when a part has its own bottom distance, because then the gap can't be promised.
  For the same reason, a part with its own top or bottom distance, or layers above 0.28 mm, rules out dropping the support filament.
- Every choice gets a warning if supports can still touch a part below without an interface or a gap. That is worked out for each part on the plate from
  the settings it is sliced with: its own first, then the option's, then the project's. It uses the run's own copy of the project,
  so it also covers projects that already had the problem and options from older runs. If that copy can't be read, the window says so.

## Hold

The nozzle pushes a part sideways, and the push levers harder the taller the part gets. Hold is the resistance of the
contact area to tipping over its weakest side, divided by the part's height.

- The part's own first layer counts in full.
- Support contact counts for 2%, because it is made to break off.
- Brims don't count. In the failed print the brim stayed on the bed and the part tore away from it.
- A part relies on **supports only** when its own foot, scored without supports, holds less than 0.5. With less than 10 mm² on the
  bed it needs 1.0, which a low part can reach. Such a part is never called sturdy, and comes after every rotation that has a real
  foot, however quick it is. If no rotation has one, it is still offered, with the warning.

Before 2026-12-27 only the 10 mm² counted, and it didn't change the order. The body `UG06_C-22` turned Y 225° passed: it had
14 mm² on the bed, as an edge of two lines side by side, 14.5 mm long. Supports lifted its hold to 9.8, but its own foot scored 0.01.
It printed with a messy edge, and the user stopped it at about 30 of 116 mm. Of the 69 rotations tried for that part, 29 have a foot
that scores 0.5 or more, and all of those score at least 0.7. The one below them scores 0.12, so the exact limit hardly matters there.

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

Version 0.5.0 sliced 36 rotations of this plate, all with full support. The same way up can differ a little from the
table above, because the runs used different settings. The plain 90° turns, where the helmet as designed took 4h27m:

| Way up | Angles in Orca | Time | Swaps | Hold |
|---|---|---|---|---|
| Upside down | X 180° | 3h36m | 240 | 1.04 |
| On one side | Y 270° | 4h43m | 302 | 2.70 |
| On the other side | Y 90° | 4h39m | 322 | 2.57 |
| **On its back** | X 270° | 5h37m | 504 | 0.22 |
| On its face | X 90° | 6h10m | 520 | 0.57 |
| *Best sturdy one, for comparison* | X 181° Y 78° Z 30° | 4h17m | 288 | 3.61 |

On its back the helmet is 67 mm tall and rests on the ridge at the back of the head. That makes the most layers, so the
most swaps, and holds no better than the print that failed. Turning the best two around Z changed the time by 4 minutes
at most.

## Which way up

The user picks what to turn around before a run (`Turning`): any of **X**, **Y** and **Z**, each on its own, or **X and Y
together**. X is the default, and one axis always stays picked. The user doesn't think much of turning around two axes at
once, but wanted to keep it.

### Around single axes

Every 15° (`AXIS_STEP`) around each picked axis is sliced, so 23 rotations per axis and 69 for all three. That is few enough
to measure them all, so none is dropped because of an estimate. Axes are never combined in one rotation: every combination
of the three would be 13,823 slices. Only one axis changes: the part isn't turned around Z to save room, isn't laid on a flat side, and Orca's
own suggestion is left out, because all of these need a second axis. With several parts, all turn by the same angle
around the same axis, and then `mix` combines the best of each, which can be around different axes.

`rank` picks the 5 best (`TOP`) of all picked axes together from the measured results: those with a hold of 1.15 or more first, then 1.0, then 0.5,
and within each by `score`. A rotation is left out if it has a new problem, prints more over air than now, or has a hold
under 0.5. So there can be fewer than 5, and the ones below 1.0 keep their warning.

The angles count from how the part stands in the project. A flat side between two steps is missed. Around Z the part keeps
standing the same way, so hold hardly changes. If the part already stands well, rotations around Z can therefore fill
several of the 5 places. Half a turn around X and half a turn around Y also stand the same way, half a turn around Z apart.
Both are sliced.

### Around X and Y together

Orca's auto-orient gives one answer and doesn't say how well the part will stand. The app scores several hundred
directions from the mesh in about half a second: around X and Y in steps of 90°, 45°, 30° and 15° (`STEPS`), and every
flat face of 10 mm² or more. The flat faces matter. Tilting the helmet 8° off one cut its foot from 88 to 3 mm², so a
grid alone would miss it.

From each step size, and from the flat sides, 5 go on to be sliced (`PER_SOURCE`). They are chosen in turn for being
quick, quick while sturdy, and as firm as possible. Before 0.5 one list was made of everything and 8 were sliced. The
plain positions, such as the helmet on its back, ranked too low to be sliced and nothing showed that they had been
considered. Now every 90° turn is sliced, unless it is the same as a flat side.

X and Y already cover every way up. Z doesn't change what needs support, so only the best rotations are turned around Z:
5 more angles, 30° to 150°. Before that, Z is set to take the least room.

**Everything sliced is kept** as a `Trial`, with its preview, and shown under **Rotations tried**. A trial is an ordinary
choice for one plate, so it can be compared, saved and sliced. Unlike an option, it may be shaky or print over air. The
window says so and shows its warnings, and one with a collision can't be saved.

Trials are sliced with full support, so that a rotation can't look good because it droops. That makes some look slow:
plate 4's best rotation takes 47 minutes as a trial, and 27 in the options, where it doesn't need that support.

**The preview is pinned.** The pictures, options, warnings and buttons stay in place, and only the rotations and the table
scroll. The option cards have no picture of their own, to leave room.

Parts on one plate rarely all stand well in the same attempt. `mix` takes each part's own best result and slices that
combination too. It needs different part names, because Orca reports parts by name.

Two rotations are marked for each plate: the best sturdy one, which is selected first, and the quickest. The user decides.
A rotation with a new problem, such as a collision or a part off the bed, can't be picked for options. One that may come
loose can, and its options keep the warning.

## The options

| | Careful | Balanced | Aggressive | Rotate only |
|---|---|---|---|---|
| Settings it may change | Low risk | Low and medium | All | None |
| Wants every part sturdy | Yes | Yes | Down to 0.5 | Yes |
| Fixes what already prints over air | Yes | No | No | No |
| May drop support filament | No | If it gains about 10% | If it gains about 10% | No |

Presets are in all four, and don't count as a change.

These are goals: if the picked rotation can't reach them, the best way found is offered with its warning.

Options are kept in the run as `Options`, for one plate and one rotation. Most settings apply to the whole project, so a
project saved from an option is only right for its own plate, and the window says so. Rotation, extra support and
dropping support filament are saved on the parts. That only works if the plate shares no parts with another.

Support gets fuller in two steps: *Support critical regions only* off, then *Remove small overhangs* off too. Without
support filament, supports use the part's own filament with a 0.2 mm gap. Then a plate needs no swaps and no prime
tower, but supports are harder to remove and undersides are rougher.

## Results on the test project

`200头.3mf`, all four plates, version 0.4.0, about 7 minutes of slicing. These options were still made for all plates
together:

| | Time | Swaps | Over air | Lowest hold |
|---|---|---|---|---|
| Current settings | 10h12m | 735 | 203 mm² | 0.1 |
| Rotate only | 10h46m | 765 | 2 mm² | 1.5 |
| Careful | 10h05m | 767 | 2 mm² | 1.5 |
| Balanced | 7h51m | 457 | 2 mm² | 1.6 |
| Aggressive | 4h31m | 196 | 50 mm² | 0.5 |

Plate 1 in Balanced lies on its side without support filament: 2h29m and no swaps, against 4h30m and 276 now, with a hold
of 3.1. The exported plates passed the collision check. None of this has been printed.

Version 0.5.0 slices about 35 rotations for each plate instead of 10, and takes about 12 minutes for all four. Balanced
came out the same: 7h52m, 457 swaps and a lowest hold of 1.5. So on this project the wider search confirms the earlier
choice rather than beating it.

Version 0.6.0 makes options for one plate in one rotation. On the best sturdy rotation of two plates:

| | Now | Rotate only | Careful | Balanced | Aggressive |
|---|---|---|---|---|---|
| Plate 1, time | 4h30m | 4h20m | 4h02m | 2h23m | 1h45m |
| Plate 1, swaps | 276 | 288 | 288 | 0 | 0 |
| Plate 1, hold | 1.4 | 3.3 | 3.3 | 3.9 | 2.4 |
| Plate 4, time | 29m | 27m | 27m | 21m | 17m |
| Plate 4, swaps | 12 | 8 | 8 | 0 | 0 |
| Plate 4, hold | 5.3 | 5.3 | 5.3 | 5.3 | 3.1 |

For plate 1 the rotations took about 3 minutes, and its options a little over 1 more.

Version 0.7.0 turned plate 1 around X alone. The project had changed by then: the helmet stood 14.5° from the way up that
failed. The 5 best of 23, with full support:

| Around X | Time | Swaps | Own foot | Hold | |
|---|---|---|---|---|---|
| *As placed, own settings* | 2h05m | 78 | 4 mm² | 0.15 | 34 mm² over air |
| 345° | 3h54m | 274 | 3 mm² | 1.19 | On supports only |
| 180° | 4h38m | 302 | 9 mm² | 1.63 | On supports only |
| 165° | 5h12m | 364 | 7 mm² | 1.18 | On supports only |
| 195° | 5h01m | 316 | 0 mm² | 1.09 | On supports only |
| 15° | 3h28m | 236 | 43 mm² | 0.75 | The way up that failed, now with full support |

No angle around X gives this helmet both a foot of its own and a hold of 1.0. Lying on its side does, and that takes a
turn around Y.

### Support styles

`UG06_C-22`, 0.28 mm layers, a filament 2 interface with Z=0, *Support critical regions only* on. Nothing prints over air unless noted.
None of it has been printed, except the first row up to 30 mm.

| Way up | Supports | Angle | Time | Swaps | Own foot | Interface ironed |
|---|---|---|---|---|---|---|
| Y 225°, as printed | Slim tree | 32 | 6h27m | 234 | 14 mm² | No |
| The same with a wedge of support filament under the edge | Slim tree | 32 | 6h32m | 252 | 14 mm² and the wedge | No |
| As designed | Slim tree | 25 | 6h18m | 192 | 541 mm² | No |
| **As designed** | **Snug** | **25** | **6h10m** | **202** | **541 mm²** | **Yes** |
| As designed, 0.20 mm layers | Snug | 25 | 7h35m | 246 | 541 mm² | Yes |
| As designed, Z 45° | Organic | 32 | 7h29m | 184 | 556 mm² | Yes |
| As designed, Z 45° | Grid | 32 | 7h53m | 302 | 556 mm² | Yes |
| Y 90° | Snug | 30 | 6h22m | 266 | 1198 mm² | Yes |
| Y 90°, 5.5 mm² over air | Snug | 25 | 6h01m | 200 | 1198 mm² | Yes |
| Y 90° | Organic | 32 | 9h16m | 348 | 1198 mm² | Yes |

The way up matters more for smooth walls than the style. As designed, 49,000 mm² of the part is vertical or steep and 800 mm² of its
undersides slope gently, where layers show as wide steps. At Y 225° that is 32,000 and 4,500 mm².

## Things to know about Orca

- The command line refuses projects with post-processing scripts, so copies for slicing leave them out.
- Its own tower conflict check gives false alarms there. The app passes `--no-check` and uses its own.
- *Ironing Support Interface* does nothing for Slim, Strong and Hybrid tree supports in 2.4.3. It works for Organic, Snug and Grid.
  The source of 2.5.0 beta adds it for the others, which hasn't been tried.
- With Snug supports, one of the slices stopped with an error about the prime tower (`append_tcr2 unexpected toolchange`): turned Z 45°
  at a support angle of 32. The same at 25 worked.
- Ironing smooths each layer, not the steps between layers. On a face that slopes 11°, layers of 0.28 mm leave steps 1.4 mm wide,
  and layers of 0.16 mm leave 0.8 mm.
- *Support threshold angle* supports faces that slope less than that from flat, plus 1°. At 35 or lower, a 45° face gets nothing.
- Supports painted by hand turn with the part, and may end up in the wrong place.
- `--orient 1` prints the direction it chose to the log, but doesn't save it. The app works out the placement itself.

## Past runs

Each run is a folder in `%LOCALAPPDATA%\OrcaOptimizer\runs` with a copy of the project, `run.json`, and a preview for
every result, including every rotation tried. Options made later are added to the same run. If that is stopped or fails,
its previews are removed and the run stays as it was. Runs from older versions still open and say what they weren't checked for.

### How prints went

The hold scale rests on one failed print, so the user can note how a print went, on any result that was sliced: how it
ended (went well, came loose, printed with flaws, stopped or failed for another reason) and free text. Each note also keeps
its date, the plate, the result's id and name, and what was predicted then: every part's hold, own foot and height, and the
warnings. **Notes change no score, ranking or limit.** They are data for setting the scale later.

- **They have their own file, `notes.json`, in the run's folder.** Options are made from a copy of the run taken when they
  start, and that copy is written back over `run.json`. A note kept there, written meanwhile, would be lost. Only the window
  writes `notes.json`, so neither can undo the other, and deleting the run deletes it.
- A note is matched by plate and result id, because the current settings have the same id on every plate.
- **A file that can't be read is never written over.** The window says so and takes no new notes for that run. A single entry
  that can't be read, such as one from a newer version, is written back as it was.
- A run can't be noted while it is still being tested: stopping the test removes its folder.
- A result that came loose is marked wherever it is shown. It can still be the one selected first, since the notes don't
  change any ranking.
