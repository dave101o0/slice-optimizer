# Decisions

Add rows, don't rewrite them. If a decision changes, add a new row and mark the old one "Replaced by Dn".
"User" means the user asked for it or accepted it in chat. "Agent" means the agent chose it.
The rows for 2026-12-25 were written at the end of that day, from the conversation.

| Id | Date | Decision | Why | By | Status |
|---|---|---|---|---|---|
| D1 | 2026-12-25 | Python scripts check G-code when Orca exports it | *No sparse layers* let the prime tower lag behind and the nozzle hit the print | User | Active |
| D2 | 2026-12-25 | Support filament only for support interface, never tower walls | It is expensive | User | Active |
| D3 | 2026-12-25 | A desktop app in Rust that handles several plates and runs elsewhere | The user's request. It replaces `optimize_print.py` | User | Active |
| D4 | 2026-12-25 | Use the installed Orca's command line instead of slicing in the app | What is recommended has really been sliced | Agent | Active |
| D5 | 2026-12-25 | Never change the original project or send anything to the printer | A mistake there can't be undone | Agent | Active |
| D6 | 2026-12-25 | Keep past runs with previews, to look at and slice again | User request | User | Active |
| D7 | 2026-12-25 | The project and the scripts live in `G:\claude\slice-optimizer` | User request | User | Active |
| D8 | 2026-12-25 | Check for plastic printed over air. Careful must have none | Careful had been called low risk without a check | User | Active |
| D9 | 2026-12-25 | Use Orca's auto-orient for rotation | It was built in | Agent | Replaced by D10 |
| D10 | 2026-12-25 | Search every 15° and every flat face, and slice the best 8 | Orca's rotation led to a failed print. The user asked for a search in steps | User | Replaced by D21 |
| D11 | 2026-12-25 | Measure how firmly parts stand. 1.0 is sturdy, 0.5 is the least offered | The failed print scored 0.25. The scale is the agent's estimate | Agent | Active |
| D12 | 2026-12-25 | Weigh swaps against stability, for each plate | User request | User | Active |
| D13 | 2026-12-25 | Balanced must be sturdy too, and saves time by dropping support filament where it pays | Otherwise it kept the helmet on the foot that failed | Agent | Active |
| D14 | 2026-12-25 | Prefer a part's own foot over supports alone when options are close | How well supports hold is only a guess | Agent | Active |
| D15 | 2026-12-25 | Take over the Charting project's agent rules, except those about AWS, sign-in, client data and the web app | User asked for the applicable ones. That leaves out the security auditor | User | Active |
| D16 | 2026-12-25 | Keep the old copy in `C:\Users\David\OrcaOptimizer` for now | Windows reports that drive G: needs a full repair | Agent | Active |
| D17 | 2026-12-25 | Keep the project in Git and push it to `github.com/dave101o0/slice-optimizer`, which is public | User request. It also gives a copy off drive G: | User | Active |
| D18 | 2026-12-25 | Ignore every `settings.local.json` | It holds a private key | User | Active |
| D19 | 2026-12-25 | Commit with the GitHub no-reply address | The repository is public, so a real address would be too | Agent | Active |
| D20 | 2026-12-25 | Leave `samples/failed-plate1.zip` off GitHub until the user decides | It contains Creality's model (CC BY-NC), and publishing is hard to undo | Agent | Active |
| D21 | 2026-12-25 | Slice the 5 best rotations for each step size (90°, 45°, 30°, 15°), and 5 flat sides | User request. One list of 8 left out plain positions, such as the helmet on its back | User | Active |
| D22 | 2026-12-25 | Turn only the sturdiest and the quickest rotation around Z, at 5 angles | The user asked for all 3 axes. Z doesn't change what needs support, so doing it for every rotation would cost much time for nothing | Agent | Active |
| D23 | 2026-12-25 | Keep and show every rotation tried, also bad ones. They can be saved, with their warnings, but never with a collision | The user wants to see the simulations. They are for comparing, not suggestions | Agent | Active |
| D24 | 2026-12-25 | Make Careful, Balanced and Aggressive only for a rotation the user picks | User request. It replaces the app choosing the rotation for each option | User | Active |
| D25 | 2026-12-25 | Clicking a rotation only previews it. A button makes its options | It takes minutes of slicing, and browsing the gallery is done by clicking | Agent | Active |
| D26 | 2026-12-25 | Make options for one plate at a time, and test every setting in the picked rotation | Rotations are picked per plate, and what helps depends on how the part stands. The cost: no single project with the best of all plates | Agent | Active |
| D27 | 2026-12-25 | Pin the preview together with the options, warnings and buttons, and leave the pictures off the option cards | The user wants to see the preview from anywhere in the list. Options above the list would be out of sight | Agent | Active |
| D28 | 2026-12-26 | Keep every `.exe` off GitHub, and ignore them all in Git | User request. They can be built from the source | User | Active |
| D29 | 2026-12-26 | Keep every `.gcode` file off GitHub, and ignore them all in Git, with the zip that holds the failed print | User request for the G-code. The agent added the zip because it has G-code inside | User | Active |
| D30 | 2026-12-26 | Let the user pick one axis, slice every 15° around it, and put the 5 best on top | User request | User | Active |
| D31 | 2026-12-26 | Keep turning around X and Y together as a choice, and make X alone the default | The user doubts two axes help, but wants to keep the option. X is the axis they asked about | User, default by agent | Active |
| D32 | 2026-12-26 | Around one axis, slice all 23 angles and rank them by what was measured | There are few enough, so nothing is dropped on an estimate from the shape | Agent | Active |
| D33 | 2026-12-26 | Around one axis, change nothing else: no turn around Z, no flat sides, no suggestion from Orca | Each needs a second axis | Agent | Active |
| D34 | 2026-12-26 | Mark parts that stand on supports alone and never call them sturdy, but leave the order as it is | 4 of the 5 best around X did, and their score rests on a guess. Changing what is picked is left to the user | Agent | Order replaced by D48 |
| D35 | 2026-12-26 | Stop slicing after Windows crashed, until the user agrees | It crashed during a run. Another crash could cost unsaved work, and drive G: needs repair | Agent | Replaced by D47 |
| D36 | 2026-12-26 | An **Options** tab to pick the support interface filament, Z=0 and the layer height as presets | User request | User | Active |
| D37 | 2026-12-26 | Slice everything but the current settings with the presets, and let no option change them again | The user picked them, and the comparison should show what they do | Agent | Active |
| D38 | 2026-12-26 | Z=0 means a top and bottom distance of 0 and an interface spacing of 0. Offer a 0.2 mm gap next to it | The user's own "z=0" profiles have these values. Ordinary filament needs a gap | Agent | Active |
| D39 | 2026-12-26 | Warn, but don't refuse, when Z=0 is used with filament that isn't marked as support material | Supports may fuse to the part, but some plastics don't stick to each other, and the app can't tell | Agent | Active |
| D40 | 2026-12-26 | Clear the presets when another project is opened | The same filament number can be something else there | Agent | Active |
| D41 | 2026-12-26 | Let X, Y and Z be picked in any combination, and slice every 15° around each on its own as one set. The 5 best are of the whole set | User request. The agent read "as a set" this way, because every combination of three angles would be 13,823 slices | User, reading by agent | Active |
| D42 | 2026-12-26 | Keep X and Y together as a separate choice that replaces the single axes, and always leave one axis picked | It is a different search, and with nothing picked there is nothing to try | Agent | Active |
| D43 | 2026-12-26 | Trust `G:/claude/slice-optimizer` in the global Git settings, and no other folder | Drive G: does not record who owns a file, so Git refused to work there | User | Active |
| D44 | 2026-12-26 | Show the Gundam helmet in the README picture, with credit and its license under it | Every stored run has this model. CC BY-NC allows sharing with credit where nothing is sold | Agent | Replaced by D45 |
| D45 | 2026-12-26 | Keep the helmet picture in the README without the credit line | The user took the line out of the README. No reason was given. The license, CC BY-NC, asks for credit, and the agent told the user so | User | Active |
| D46 | 2026-12-27 | Say so when support ironing is on but missing from the sliced file. Rule nothing out for it | The user asked to iron supports that were already set to be ironed. Orca 2.4.3 skips it for their support style without a word. It affects looks, not safety | Agent | Active |
| D47 | 2026-12-27 | Slice again, one at a time at low priority | The agent asked and the user agreed. No crash in about 30 slices | User | Active |
| D48 | 2026-12-27 | Rank rotations that stand on supports alone after every one with a real foot | User request: flag it "so I won't select it again" | User | Active |
| D49 | 2026-12-27 | A foot counts only if it scores 0.5 by itself, not by its area | The body had 14 mm² on the bed and scored 0.01. The rotations tried for it leave a wide gap around 0.5 | Agent | Active |
| D50 | 2026-12-27 | Suggest the upright body with Snug supports instead of the wedge | It is 22 minutes quicker, stands on 541 mm² and its undersides are ironed. The wedge was made too, because the user asked | Agent | Active |
| D51 | 2026-12-27 | Suggest Snug supports with a 0.28 mm gap under them and no bottom interface for the body, not the app's Balanced | Balanced takes 5h47m, but lays about 117 mm² of support on the part with no gap in the same filament. This one takes 5h58m, has none of that, and is ironed | Agent | Active |
| D52 | 2026-12-27 | Never take the bottom interface away without at least 0.2 mm under the supports. Don't offer it where that can't be promised, and warn about older options | The user agreed to the fix. Balanced laid support straight on the part in the same filament. 0.2 mm is what the app already uses without support filament, and left no contact in the slices tried | User, details by agent | Active |
| D53 | 2026-12-27 | Use subagents without being asked, each with a problem, an outcome, and a model and effort that fit the job | User request, "so I don't have to keep asking this". Replaces the rule in `AGENTS.md` to start one only when asked | User | Active |
| D54 | 2026-12-27 | Keep jobs that take longer to explain than to do with the main agent. `haiku` for finding, `sonnet` for clear work, `opus` for what decides if a print is safe | A mistake about safety costs a print. The table in `AGENTS.md` is a first guess, not measured | Agent | Active |
| D55 | 2026-12-28 | Cross off the drive, the old copies, the crash, the token and the prints on the user's word, with a mark that the agent didn't see the result | The user asked. Windows still reported the drive and both copies were still there, so the backlog says that too. The warning about plate 3 stays in **Fix first**, because the app still offers it | User, mark by agent | Active |
| D56 | 2026-12-28 | Install Rust first, then build the print note, Snug supports and the wedge one after the other | Nothing can be built without Rust. All three change the same files, and only one agent builds or slices at a time | Agent | Active |
| D57 | 2026-12-28 | Use Rust's GNU toolchain with MinGW-w64 from WinLibs, not Visual Studio's | Visual Studio's build tools need administrator rights. This one installs for the user alone, and the app needs none of its files to run | Agent | Active |
| D58 | 2026-12-28 | Stop counting support filament under a part as its own foot before anything else about the wedge. Then slice one test, and only build the option if the part keeps its own first layer | The app would call the wedge made by hand sturdy, while the part doesn't touch the bed. No print has shown that a wedge holds | Agent | Active |
| D59 | 2026-12-28 | Keep notes on prints in their own file, `notes.json`, and let them change no score | Making options writes a copy of the run back over `run.json`, which could lose a note. The scale should be set from several prints, not shift with each one | Agent | Active |
