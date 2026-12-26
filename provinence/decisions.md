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
| D10 | 2026-12-25 | Search every 15° and every flat face, and slice the best 8 | Orca's rotation led to a failed print. The user asked for a search in steps | User | Active |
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
