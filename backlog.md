# Backlog

Tick an item only when it's built **and** its tests pass. Add new work at the bottom of its section.

**Pick up here:** the user has been printing. Record which files were printed and how each went, good ones too. That shows whether
the hold score can be trusted, and much of the open work depends on it.

## For the user

Items marked † were crossed off by the user on 2026-12-28, without the agent seeing the result.

- [ ] Say which files were printed since 2026-12-26 and how each went: did it stay on the bed, how the undersides look, how the supports
      came off
- [x] † Find out why Windows crashed on 2026-12-26 at 15:02 (error 0x119, from the graphics driver) while the app was slicing
      with 3 slices at once. It is the first crash in the Windows log. The NVIDIA driver, dated 2026-11-27, logged 2 errors
      minutes before. Update or roll back the driver, and save other work before a long run.
      On 2026-12-28 the driver was the same one, and Windows had not restarted since that crash
- [ ] Say which filament was in toolhead 4 for the failed print. The project expects matte yellow and the photo shows
      translucent white. If it was the support filament, that alone could explain the failure, and the hold scale has to
      be set again. On 2026-12-26 the user saw `headv6.gcode` print the whole
      model with head 2, though the file is right. So the failed print may have had the same swap: check which head each filament
      is matched to when a print is started
- [x] † Open `prints/200头-plate1-balanced.gcode` in Orca and look it over. Plates 2 and 4 are there too. Or make it yourself:
      open `200头.3mf` in the app, press **Try rotations**, then **Make options for this rotation**. Runs from before 0.4 don't have the hold check
- [x] † Load the yellow in toolhead 4, clean the bed, print it, and watch the first centimetre
- [x] † Don't print `200头-careful.3mf` again: its plate 1 is the one that failed. `200头-plate1-tilted.3mf` is better but
      not sturdy by the new score (0.52), so prefer Balanced
- [x] † Don't print plate 3 from the app yet: see **Fix first** below
- [ ] Check plate 3: the helmet there is set to the support filament, about 20 g of it. If that's a mistake, change the
      part's filament in Orca. Until then the export check stops that plate
- [x] † Repair drive G:, where this project lives. Windows reports "Full Repair Needed". Close everything that uses it,
      then run `chkdsk G: /f` as administrator.
      On 2026-12-28 Windows still reported it
- [x] † After the repair, delete the old copies in `C:\Users\David\OrcaOptimizer` and `C:\Users\David\OrcaScripts`. Orca
      already uses the scripts on G:, in the profile `0.12 z=0 tree snapsupport`.
      On 2026-12-28 both folders were still there
- [x] † Replace the GitHub token in Charting's `.claude/settings.local.json`: it was printed into this conversation
- [x] Decide whether this folder becomes a Git repository. It is one now, at https://github.com/dave101o0/slice-optimizer
- [ ] Decide whether `samples/failed-plate1.zip` goes on the public GitHub repository. It contains Creality's model
      (CC BY-NC). Until then it is only on this computer, and Git ignores it

- [x] † Print `prints/200身-plate1-snug-fast.gcode` and say how the undersides look and how the supports come off, also where they stand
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
- [x] Note in the app how a print went, kept with the run and with what the app predicted
- [x] Install Rust properly on this computer, without administrator rights
- [x] Tests for the scripts that Orca runs at export: 83, with Python only (`py -3 -B -m unittest discover -s scripts`)
- [x] **Options** tab: pick the support interface filament, Z=0 or a gap, and the layer height for a whole run

## Next

- [ ] Measure support laid straight on the part in the sliced file, and warn about it. The app now keeps a gap by its settings, which can't
      show a gap that the slicer rounds away. A script on a 0.4 mm grid found 117 mm² against 0 to 2 mm² with a gap
- [ ] Point out filament settings that cause swaps by themselves. `200身.3mf` sets walls, infill and prime tower to filament 4, while plate 1 is
      filament 1. That takes 602 swaps and 7h31m, against 202 and 6h10m with all of them on filament 1. The app says nothing about it
- [ ] Try the **Snug** support style as a setting when making options. On `UG06_C-22` it was 8 minutes quicker than Slim, and it is ironed.
      It was measured on one part, and one of the slices failed in Orca
- [ ] **Before the wedge:** don't count support filament under a part as its own foot. In the sliced file with the wedge made by hand, the part
      gets a foot of 125 mm² and would be called sturdy, while its own filament doesn't touch the bed
- [ ] A wedge of support filament under a part that stands on an edge, as an option marked untested. The spec is in
      `provinence/2026-12-28-wedge-spec.md`. Slice its test project first: if the part still has no first layer of its own, don't build it.
      The export check reports a wedge as support filament in the wrong place, so that has to change too
- [ ] Correct `docs/design.md`: the row with the wedge says "14 mm² and the wedge", but the part has nothing of its own on the bed there
- [ ] Close two gaps in the collision check. A move that leaves the prime tower below the top of the print is missed when it also pulls
      filament back, or when it rises on the way. `scripts/check_toolchange_collision.py` passes made-up G-code with both, 9 mm too low.
      `src/gcode.rs` has the same condition, so the app probably misses them too. No sliced file is known to have such a move. After the
      fix, the files in `prints/` must still pass
- [ ] Smaller gaps in the scripts: `--support-tool` outside 1 to 4 turns the waste check off, an empty `filament_is_support` passes, the first
      toolhead of a file is never checked, and a clearance of exactly 0.5 mm can be blocked by rounding
- [ ] **Fix first, and don't print plate 3 from the app until then:** its helmet stands on supports alone. Since 0.7 that gives a warning, but it is still picked. Careful and Balanced turn it to a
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
- [ ] The print note has had no separate review yet, and nobody has used it with a mouse and keyboard in the real window
- [ ] An option noted as "came loose" is marked, but can still be the one selected first. Decide whether the app should pass over it
- [ ] Make the README picture `docs/images/app.png` again. It doesn't show the button for print notes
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
