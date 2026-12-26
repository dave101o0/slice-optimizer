# Session 1: from a printer crash to the slice optimizer

2026-12-25. Agent: Claude Code (Opus 5.6). Written at the end of the conversation, which was long enough to be summarized
along the way. Messages are verbatim except where marked.

## 1. The crash

> Read this gcode file, at around 49-51 percent, my snapmaker U1 crashed, jumped and then started air printing. Can you find why? Is it because this model originally came from a  different slicer/

Cause: *No sparse layers* (`wipe_tower_no_sparse_layers`) was on. The prime tower fell behind the print, and the nozzle
went down to it below the top of the model.

> Can you write a python script or any script to warn me if this happens, so it never happens again? how can I integrate it into my orca slicer

> Test the script with the -good file I have open

> Tool head 2 is support PLA and 4 is the main print color. Can you check the gcode to make sure I didn't overuse the support PLA? It should not be used for the wall of the prime tower.

> Create a second script so I don't waste the support material

Wrote `check_toolchange_collision.py`, `check_support_waste.py` and `check_all.py`, for Orca's Post-processing Scripts.

## 2. The app

> Another idea - can snapmaker orca interact via mcp or similar commands? I want you to write a script to sprint up print time and minimize supports. Is that possible?

> Can you make a UI for it?

> What if there are multiple plates ?
>
> Make it a rust app I can run else where.

> Continue from where you left off.

> Continue, vscode crashed

> Move the rust code and project to G:\claude\slice-optimizer

> Does it show a preview of the rotation for each option? i want to see where the interface layers are. Can it store the list of runs and images as preview for me to select and reslice ?

> Move the orca check scripts to the slice optimizer too. And include a readme.md

Built the script, then the Rust app with several plates, previews and stored runs (0.2.0). Moved everything to G:.

## 3. Printing over air

> Will the careful setting cause any drop or are the angles safe enough for PLA

The angles were fine, but Careful's rotation printed about 35 mm² of the helmet over air. Calling it low risk without
checking was wrong.

> Yes, add the option

Added the over-air check, and support where a plate needs it (0.3.0).

## 4. The failed print

> I printed using the high setting and it failed like this

With a photo, now [docs/images/failed-print.jpg](../docs/images/failed-print.jpg). It best matches plate 1 of the project
saved from Careful in 0.2.0. Orca's rotation stood the 55 mm helmet on a 3 x 10 mm foot, and it probably came loose. Not
ruled out: the project expects matte yellow in toolhead 4, but the photo shows translucent white. The user hasn't said
what was loaded.

> Can we actually rotate the part on plate 1, try in 15-30 degree increments to find the best combination, x, y, z. that seems better than using the automatic

Scored about 350 directions, sliced the best 24, and saved `200头-plate1-tilted.3mf` next to the user's projects.
**Correction:** the agent called this tilt the best found. The hold score, built afterwards, puts it at 0.52: better than
the failed print, but well below lying the helmet on its side (2.9).

> Built this angle search into the optmizer, balance swaps to stability. Can you do that programatically in the app? if yes, build it

Built version 0.4.0: angle search, hold score, combining the best way up of each part, dropping support filament for each
plate, and projects with post-processing scripts. The session was cut off during the last run.

## 5. Closing out

> Update the readme.md in the G: folder, move any remaining work to my slice-optimizer.
>
> Next, copy the agents.md in the lambda project and any applicable rules there.
> Next, add a backlog.md to close out this conversation so I can pick it up from there. Summarize the design to docs/design.md and link it from agents.md

- Moved 0.4.0 to this folder, with the README updated.
- Took the rules from `G:\claude\charting`: `AGENTS.md`, the coding style, the reviewer and `provinence/`.
- Wrote `docs/design.md`, `backlog.md`, the decisions and this file.
- Finished the run that was cut off. 46 tests pass, and the four Balanced plates exported without a collision. The support
  check stops plate 3, because its helmet is set to the support filament.
- Found one problem and left it open: in Careful and Balanced, plate 3's helmet stands on 2 mm² of its own without a
  warning. It is the first item under **Next** in the backlog.

> Migrate any left over to the G:\claude\slice-optimizer?

- Brought over what was only in a temporary folder: G-code to try (`prints/`), the failed print (`samples/`), and the
  scripts and numbers behind the angle search ([2026-12-25-angle-search](2026-12-25-angle-search/README.md)).
- Left where they are: the user's projects, past runs in `%LOCALAPPDATA%`, the backup copies on C:, and the temporary copy
  of Rust.

Also on that day:

- While reading those rules, the agent's command also printed a GitHub token from Charting's `settings.local.json` into
  the conversation. It isn't recorded here. The user was told to replace it.
