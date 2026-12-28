---
name: coding-style
description: How code in the slice optimizer is structured. Read before writing, changing or reviewing any Rust, Python or test code here.
---

# Coding style

Build it like Lego: small blocks that do one thing, and short functions that click them together.

## The rules

1. **One job per function.** If you need "and" to say what it does, split it. The exception is a connecting
   function, whose one job is to call blocks in order.
2. **Clear input, clear output.** Everything a function needs is a parameter, and its result is the return value.
   Don't read settings, globals or the clock deep inside logic.
3. **Separate deciding from doing.** Decisions are pure functions over measured results, like `Rules::best` and
   `mix`. Starting the slicer and reading files is a thin layer around them.
4. **No cycles.** Imports only point down the layers. If two modules need each other, move the shared part down.
5. **Failures are values.** Return `Result<_, String>` with words the user can act on. Panic only for something that
   can't happen.
6. **Refuse early.** Check everything before the first write.
7. **Say why, not what.** Names explain what code does. Comments are for reasons, traps and promises.
8. **Don't build for later.** No option, layer or helper without a caller today.
9. **Name every limit.** A number that decides what is offered is a constant, with a comment on where it comes from.
   Say so if it's a guess.

## Layers in `src`

A module may only use ones above it in this table, or to its left in the same row.

| Layer | Modules | May |
|---|---|---|
| Blocks | `preview` `hold` | Compute. `preview` also stores its own files |
| Measuring | `air` `gcode` | Turn G-code text into numbers |
| The project | `project` `orient` `preset` | Read and write `.3mf` files, place parts, and hold what the user picked |
| Running | `engine` `store` `notes` | Start the slicer, choose options, keep runs and how prints went |
| Programs | `app` `main` | Show things and pass on clicks |

Two cycles exist today, within one layer each: `project` and `orient`, and `engine` and `store`. They are in
`backlog.md`. Don't add another. No test checks this yet.

## Tests

| To test | Use | Where |
|---|---|---|
| A pure block | A few inputs and expected outputs: the limit, just past it, edge cases | Next to it |
| Which option wins | Made-up measurements, as in the `engine` tests | `engine` |
| What a person sees | The `Screen` helper, which clicks on text without opening a window | `app` |
| That real slices agree | A real project with `--cli` | By hand |

If something is hard to test, that's a design problem: it's probably deciding and doing at once. Split it before
reaching for a bigger test.

## Before you finish

- [ ] Can you describe each new function in one short sentence without "and"?
- [ ] Is every new rule tested without the slicer?
- [ ] Do `cargo test --release` and `cargo build --release` pass without warnings?
- [ ] If choosing changed, did a real project give sensible options?
- [ ] Is `docs/design.md` still true?
