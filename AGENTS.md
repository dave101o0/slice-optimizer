# Slice optimizer: instructions for coding agents

A Windows desktop app in Rust for one person and their Snapmaker U1. It slices variations of an Orca project,
measures each one, and offers faster options that still print safely. Python scripts beside it check G-code when
Orca exports it. Nothing is sent to the printer or the internet.

Start with [docs/design.md](docs/design.md) for how it works and why, then [backlog.md](backlog.md) for what is next.

## What matters most

**A failed print costs more than a slow one.** One option the app called Careful came loose from the bed, because
nothing checked how it stood. So:

- Never call an option safe because it is likely to be. Name the check that shows it.
- Say what hasn't been tested. A slice that passes every check is still not a print.
- When a print fails, first make the app recognise that failure in the sliced file, then fix the choice.

## Record everything in `provinence/`

The user wants every interaction and decision kept. The folder name is spelled that way on purpose.

- **Each session:** create `provinence/YYYY-MM-DD-NN-<topic>.md`, where NN is the next number that day. For
  every user message, add the message **verbatim**, then a short summary of what was done, what was verified
  and what is still open. Update it before finishing each turn.
- **Each decision:** add a row to `provinence/decisions.md` with the reason and who decided. If a decision
  changes, add a new row and mark the old one as replaced. Never rewrite history.
- Never edit a past transcript. Never record secrets: write `[redacted]`.

## Follow the coding style

Read [.claude/skills/coding-style/SKILL.md](.claude/skills/coding-style/SKILL.md) before writing or changing code.
In short: small functions with one job, clear inputs and outputs, no import cycles, and deciding kept apart from slicing.

## Keep `backlog.md` current

Tick an item only when it's built and its tests pass. Add new work you find or are asked for.

## Test minimum, maximum and edge cases

**Every change to code comes with tests for these.** A change without them isn't finished.

- **Limits:** the value itself, and one just past it on each side.
- **Edge cases**, whichever apply: no parts, one part, several parts, two parts with the same name; supports off; one
  filament; a mirrored part; a part without a mesh; settings missing or written as a list; a project that already has
  the problem; a run stored by an older version.
- Use the named constants in tests. Don't repeat the number.
- If something can't be tested here, say so in `backlog.md`. Don't weaken a test to make it pass.

Unit tests don't start the slicer. After changing how options are chosen, also run a real project (below).

## Where things are

| Path | Contents |
|---|---|
| `docs/design.md` | The spec: how it works, the limits and why they have those values |
| `src/` | The app. The design lists what each module does |
| `scripts/` | Python checks that Orca runs at export. They have their own README |
| `samples/` | Prints with a known outcome, to check the hold score against |
| `prints/` | G-code made for the user to try. Not source |
| `.claude/` | For coding agents: `skills/` has the coding style, `agents/` the reviewer |
| `provinence/` | Every session and decision |
| `%LOCALAPPDATA%\OrcaOptimizer\runs` | The user's past runs. Not test data |

## Build and test

    cargo test --release
    cargo build --release        # the user starts target\release\orca-optimizer.exe with run.cmd

Try a real project without touching the user's runs, by pointing `LOCALAPPDATA` at a temporary folder (Git Bash):

    LOCALAPPDATA="C:/some/temp" target/release/orca-optimizer.exe --cli project.3mf --plates 1

Four tests are marked `#[ignore]`: they are tools, not checks. Each has its command in a comment above it.
`draw_window` draws the real window to a PNG, `measure_files` scores G-code files, and `show_stances` lists the
rotations worth slicing.

## Subagents

**Use them without being asked.** Hand over every piece of work that can be described on its own: a review, a search through many
files, research, a measurement, a separate change. Start independent ones together. Do it yourself only when explaining it
would take longer than doing it, or when it needs what only this conversation knows.

**Say what is wrong and what done looks like.** A subagent knows nothing of the conversation, so each brief has:

- **Problem:** what is wrong or unknown, for which print or file, and what is already known or ruled out.
- **Outcome:** what must be true at the end, and the check that shows it. Not a list of steps.
- **Limits:** the files it may change, and the rules below that apply. Say whether it may slice.
- **Report:** what to send back, and that it has to say what it did not check.

**Pick the model and the effort for each job**, and set both when starting it:

| Job | Model | Effort |
|---|---|---|
| Find, list or count something | `haiku` | `low` |
| Run checks or slices and collect the numbers, change docs, make a small clear change | `sonnet` | `medium` |
| Review code or usability, write tests, make a change in one module | `sonnet` | `high` |
| Anything that decides whether a print is safe, a bug with an unknown cause, a design choice | `opus` | `high` |

If the result falls short, fix the brief or go one row down. Don't repeat the same request.

- Use `reviewer` for reviews. After every change to what the app offers or warns about, have it reviewed.
- Subagents report and the main agent answers for the result: check each finding yourself before acting on it.
- Two agents never change the same file, and only one builds or slices at a time. The limit on slices counts for all of them together.
- A subagent can't approve anything on the user's behalf, and doesn't start others.

## Rules

- The design is the spec. If you change behaviour, change the doc, the code and the tests in the same turn.
- Never change the user's project. Work on a copy, and refuse to save over the original.
- Never send anything to the printer.
- Never offer G-code with a tool-change collision, whatever the current settings do.
- `run.json` files from older versions must still open. New fields need `#[serde(default)]`.
- Don't run the app with an option it doesn't know, such as `--help`: it opens its window on the user's desktop.
- Pass `--no-popup` when you run the scripts yourself. Otherwise they open a window and wait.
- Slice at low priority and only a few at once. The user is working on this computer.
- Tell the user about new options in terms of their print: time, marks, what could go wrong.
