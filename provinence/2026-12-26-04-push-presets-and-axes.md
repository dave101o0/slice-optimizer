# Session 6: put 0.8.0 and 0.9.0 on GitHub

2026-12-26. Agent: Claude Code (Opus 5.6). Messages are verbatim.

## 1. Commit and push

> git add and push

This answers the open question of session 5, whether to commit 0.8.0 and 0.9.0.

**Done**

- Committed the **Options** tab (0.8.0) and turning around several axes (0.9.0) together, with their records, and pushed to
  `main`. They change the same files, so they are one commit.
- Used the GitHub no-reply address, as before, because the repository is public.
- Git refused drive G: because it doesn't record who owns a file. The exception was given to each command, so the user's
  Git settings are unchanged.

**Verified before the commit**

- 116 tests pass, and the four Python scripts parse.
- A search for common kinds of keys, email addresses and Windows user paths found nothing in the changes.
- `settings.local.json`, programs, G-code and the failed print are still ignored.

**Not verified**

- Nothing was sliced with the presets or with several axes (D35), and nothing has been printed.

**Open:** whether to go on slicing after the Windows crash.
