# Backlog

Tick an item only when it's built **and** its tests pass. Add new work at the bottom of its section.

**Pick up here:** print plate 1 with **Balanced** and record how it went. That shows whether the hold score can be
trusted, and most of the open work depends on it.

## For the user

- [ ] Find out why Windows crashed on 2026-12-26 at 15:02 (error 0x119, from the graphics driver) while the app was slicing
      with 3 slices at once. It is the first crash in the Windows log. The NVIDIA driver, dated 2026-11-27, logged 2 errors
      minutes before. Update or roll back the driver, and save other work before a long run
- [ ] Say which filament was in toolhead 4 for the failed print. The project expects matte yellow and the photo shows
      translucent white. If it was the support filament, that alone could explain the failure, and the hold scale has to
      be set again. On 2026-12-26 the user saw `headv6.gcode` print the whole
      model with head 2, though the file is right. So the failed print may have had the same swap: check which head each filament
      is matched to when a print is started
- [ ] Open `prints/200头-plate1-balanced.gcode` in Orca and look it over. Plates 2 and 4 are there too. Or make it yourself:
      open `200头.3mf` in the app, press **Try rotations**, then **Make options for this rotation**. Runs from before 0.4 don't have the hold check
- [ ] Load the yellow in toolhead 4, clean the bed, print it, and watch the first centimetre
- [ ] Don't print `200头-careful.3mf` again: its plate 1 is the one that failed. `200头-plate1-tilted.3mf` is better but
      not sturdy by the new score (0.52), so prefer Balanced
- [ ] Don't print plate 3 from the app yet: see **Fix first** below
- [ ] Check plate 3: the helmet there is set to the support filament, about 20 g of it. If that's a mistake, change the
      part's filament in Orca. Until then the export check stops that plate
- [ ] Repair drive G:, where this project lives. Windows reports "Full Repair Needed". Close everything that uses it,
      then run `chkdsk G: /f` as administrator
- [ ] After the repair, delete the old copies in `C:\Users\David\OrcaOptimizer` and `C:\Users\David\OrcaScripts`. Orca
      already uses the scripts on G:, in the profile `0.12 z=0 tree snapsupport`
- [ ] Replace the GitHub token in Charting's `.claude/settings.local.json`: it was printed into this conversation
- [x] Decide whether this folder becomes a Git repository. It is one now, at https://github.com/dave101o0/slice-optimizer
- [ ] Decide whether `samples/failed-plate1.zip` goes on the public GitHub repository. It contains Creality's model
      (CC BY-NC). Until then it is only on this computer, and Git ignores it

- [ ] Print `prints/200身-plate1-snug-fast.gcode` and say how the undersides look and how the supports come off, also where they stand
      on the part. Snug supports haven't been printed yet. `200身-plate1-upright-snug.gcode` is the slower one, with an interface there too

## Done

- [x] Never take the bottom interface away without a gap under the supports, and warn about older options that did
- [x] Find the cause of the first crash: *No sparse layers*
- [x] Scripts that stop Orca exporting a collision or wasted support filament
- [x] App in Rust: several plates, 3D previews with the interface layers, past runs that can be sliced again
- [x] Warn about plastic printed over air, and add support where it's needed
- [x] Find ways up in 15° steps and on every flat face, not only Orca's own
- [x] Measure how firmly each part stands, and warn when it may come loose
- [x] Weigh swaps against stability for each plate, and drop the support filament where it pays
- [x] Combine the best way up of each part on a plate
- [x] Test projects that have post-processing scripts
- [x] Full run of 0.4.0 on all four plates ([results](docs/design.md#results-on-the-test-project))
- [x] Agent rules, design, decisions and session records
- [x] Slice the 5 best rotations for each step size (90°, 45°, 30°, 15°), then turn the best around Z
- [x] Show every rotation tried in the window, with its picture, time and hold
- [x] Keep the preview in place while the rotations scroll
- [x] Make Careful, Balanced and Aggressive only for the rotation the user picks
- [x] Pick one axis to turn around, slice every 15° around it, and put the 5 best on top
- [x] Pick several axes at once, slice every 15° around each on its own, and put the 5 best of them all on top
- [x] Warn when a part stands on supports alone, and don't call it sturdy
- [x] Say so when support ironing is on but Orca left it out
- [x] Mark parts that start on a thin edge as standing on supports only, and rank them after every rotation with a real foot
- [x] Count ironed supports as support, not as part of the model
- [x] **Options** tab: pick the support interface filament, Z=0 or a gap, and the layer height for a whole run

## Next

- [ ] Measure support laid straight on the part in the sliced file, and warn about it. The app now keeps a gap by its settings, which can't
      show a gap that the slicer rounds away. A script on a 0.4 mm grid found 117 mm² against 0 to 2 mm² with a gap
- [ ] Point out filament settings that cause swaps by themselves. `200身.3mf` sets walls, infill and prime tower to filament 4, while plate 1 is
      filament 1. That takes 602 swaps and 7h31m, against 202 and 6h10m with all of them on filament 1. The app says nothing about it
- [ ] Try the **Snug** support style as a setting when making options. On `UG06_C-22` it was 8 minutes quicker than Slim, and it is ironed.
      It was measured on one part, and one of the slices failed in Orca
- [ ] Options for a plate where every rotation stands on an edge: put a wedge of support filament under it. Done by hand for `UG06_C-22`
      (`prints/200身-plate1-wedge.3mf`). The export check reports such a wedge as support filament in the wrong place
- [ ] A test for `scripts/`. They have none, so the change for ironed supports was only checked on four sliced files
- [ ] **Fix first:** plate 3's helmet stands on supports alone. Since 0.7 that gives a warning, but it is still picked. Careful and Balanced turn it to a
      position with 2 mm² of its own on the bed, because support contact lifts its hold to 1.6. `shakiness` prefers a real
      foot, but too weakly to change the pick. A position on its side with a hold of about 3.5 was among those sliced.
      Decide whether a tall part needs a foot of its own to count as sturdy. The same decides the order of the 5 best
      around X on plate 1, where 4 stand on supports alone
- [ ] Slice a real project with presets, once the user agrees to slicing again (D35). So far only tests and pictures of the
      window show that they work. Check that Orca takes each interface filament, and that the times change as expected
- [ ] Try other presets on a rotation that was already found, without slicing all rotations again
- [ ] Slice a real project around X, Y and Z in one run, once the user agrees to slicing again (D35). Only tests and drawn
      pictures of the window show that it works. Watch whether rotations around Z crowd others out of the 5 best
- [ ] Slice a plate with several parts around one axis, and run **Make options** on one of those rotations. Only the parts
      in between were tested: the real run stopped when Windows crashed
- [ ] Around one axis, also try the angles where a flat side meets the bed. Steps of 15° count from how the part stands, so
      a project that was tilted by hand can miss them all
- [ ] In a tile, "over air" hides "may come loose". Plate 1 as placed has a hold of 0.15 and doesn't say so in words
- [ ] Careful barely saves time on the test project (10h05m, now 10h12m), because it keeps every swap. Decide whether it
      should be shown when Balanced is as sturdy and much faster
- [ ] Set the hold scale from real prints. `STURDY`, `SHAKY` and `SUPPORT_SHARE` in `src/hold.rs` rest on one failed
      print. After each print, compare its score with how it went, and
      add it to `samples/`
- [ ] A way to note in the app how a print went, next to the past run. That gives the data for the item above
- [ ] Install Rust properly on this computer. The copy used so far is in a temporary folder and may disappear
- [ ] Try the 0.6.0 window by hand, and open a saved project with per-plate support in Orca. So far only tests and
      drawn pictures of the window have been checked
- [ ] Remove the import cycle between `project` and `orient` (move `Part` and `Rotation` to a module below both)
- [ ] Remove the import cycle between `engine` and `store` (move `Report` and `Choice` below both)
- [ ] A test that fails when a module uses one above it, as Charting has
- [ ] Save the options picked for several plates as one project. Their settings differ and most apply to the whole
      project, so today each plate needs its own project or G-code
- [ ] Split `engine.rs`. At over 1,400 lines it slices, decides and exports

## Later

- [ ] Make room when a turned part would touch another part or the tower. Today that rotation is dropped
- [ ] Combine rotations when two parts on a plate have the same name. Orca reports parts by name, so they're skipped
- [ ] Warn when hand-painted supports turn with a part and may no longer be where they're needed
- [ ] Weigh up where support marks show, so a face or visor stays clean
- [ ] Try OrcaSlicer, macOS and Linux. Only Snapmaker Orca 2.4.3 on Windows has been tested
- [ ] Remove `scripts/optimize_print.py` and `.bat`: the app replaces them
