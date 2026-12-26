# How the angle search was worked out

The one-off scripts and numbers from 2026-12-25, kept as evidence. The app does all of this itself now. The scripts read
files from a temporary folder that may be gone, so they need new paths to run again.

| File | What it is |
|---|---|
| `geo.py`, `geo.json` | Scores 350 directions of the plate 1 helmet from its mesh |
| `trial.py`, `trial.json`, `rots.json` | Slices the best 24, plus two for comparison |
| `trial2.py`, `trial2.json`, `rots2.json` | The orientation that failed, small tilts around the winner, and turns around Z |
| `final.py` | Made `200头-plate1-tilted.3mf` and compared brims |
| `bal.py`, `feet.py`, `feet.png` | Where the weight sits, and the shape of each foot |
| `look.py`, `support-marks.png` | Where supports touch the helmet |
| `over2.py` | Matches the photo of the failed print to the sliced plates |
| `draw.py`, `lay.py`, `meas.sh` | Helpers: read G-code, draw layouts, score files with the app |
| `final-run-0.4.0.txt` | Full output of the last run on all four plates |

In `trial.json`, `auto` is not the orientation that was printed. The real one is `autoCrit` in `trial2.json`.
