# Spec: a wedge under a part that stands on an edge

For the agent that builds it. Nothing here was sliced or built for this spec. Labels used below:

- **Sliced**: read from a G-code file that already existed, from the session of 2026-12-27.
- **Source**: read in the source of Snapmaker Orca, tag `v2.4.3`. Not tried.
- **Mesh**: calculated on the real mesh of `UG06_C-22`.
- **Guess**: no evidence. Say so in the comment on the constant.

Helper files, all in `C:/Users/David/AppData/Local/Temp/claude/s/769439910009/scratchpad/` (a temporary folder: copy what you need first):

| File | What it is |
|---|---|
| `wedge.py` | Working reference of the geometry in section 1. Port it |
| `try.py`, `mesh.py`, `contact.py` | Run it on the real mesh in every 15° step around X and Y |
| `make.py`, `wedge-S1.3mf` | Writes the file of section 3; the test project for slice S1, ready to slice |
| `meter.py` | Port of `hold.rs`, with and without the change in section 4 |
| `g.py`, `layer1.py` | List what is printed per layer, filament and feature |
| `check_support_waste_wedge.py`, `check.diff` | The changed export check of section 6 |

## 0. Verdict

**Offer it, but only as an experiment.** One extra option for a rotation the user picked, never preselected, never ranked, never
called sturdy, and named *With a wedge (untested)*. Reasons:

- No print has shown that a wedge helps, holds, or comes off.
- For the only part it was made for, a better answer exists: upright takes 5h47m to 6h10m on 541 to 548 mm² of its own foot. The wedge took 6h32m.
- The cause of the messy tip was never proven. It follows from comparing a photo with the model.

**Three findings change what was believed.** Fix the first even if the wedge is never built:

1. **The app would call the hand-made wedge sturdy.** It has the same object label as the part, so its first layer counts as the part's own
   foot. Sliced file `sl/wedge`: foot 124.7 mm², own score 1.13, so `on_supports()` is false and no warning shows. Without the wedge the
   same part scores 0.012. Opening `prints/200身-plate1-wedge.3mf` in today's app does this.
2. **In the hand-made file the part doesn't touch the bed at all.** Sliced: layer 1 has 0 mm of the part's own filament at the edge,
   against 28 mm of line (14.1 mm²) without the wedge. The edge starts on layer 2, over a 0.2 mm slot between two walls of support
   filament. So the design's "14 mm² and the wedge" is wrong: it is 0 mm² and the wedge. **Don't suggest printing that file.**
   Why (source, `fix_slicing_errors`): Orca copies layer 2 onto an empty first layer, but only if *every* volume there is
   empty. The part's own slice at 0.1 mm is 0.2 mm wide, too thin to print. The wedge makes the layer not empty, so the copy is skipped.
3. **The hand-made wedge is 5 mm on one side, where only 57% of its length touches the part** beyond 2.9 mm, because the face has a notch (mesh).
   The algorithm below stops at 2.9 mm on both sides.

## 1. Geometry

### Module

New `src/wedge.rs`, in the layer *The project* (next to `orient`). It uses `project::{Part, Addition, Solid}` and nothing above it.
`project.rs` only holds and writes the plain data, so there is no cycle.

    /// The edge a part stands on.                      (private)
    struct Edge { start: [f64; 2], along: [f64; 2], out: [f64; 2], length: f64, width: f64 }
    /// How the part rises on one side of its edge.      (private)
    struct Side { sign: f64, slope: f64, reach: f64 }

    /// Solids that hold a part's edge, or why there is no wedge for it.
    pub fn under(part: &Part, transform: &[[f64; 3]; 4], first_layer: f64, filament: u32) -> Result<Addition, String>

`Part` needs one new field, `object: String`, the id it already looks up in `Project::parts`.
`transform` is the placement that will be sliced: parsed from `Rotation::transform`, or `part.transform` if the part isn't turned.

### Constants

| Name | Value | From |
|---|---|---|
| `TOUCH` | 0.05 mm | Guess. A vertex this close to the lowest one is on the bed. A 14 mm edge tilted 0.2° still counts |
| `WIDEST_EDGE` | 1.0 mm | Guess. About two lines. Wider is a foot |
| `SHORTEST_EDGE` | 5.0 mm | Guess. Shorter is a point. The only edge tried is 14.4 mm |
| `ALONG` / `OUT` | 0.5 / 0.1 mm | Sampling. 0.1 is a quarter of a line |
| `STRIP` | 0.7 mm | Sliced: Orca printed this edge 0.68 mm wide by itself, as two lines |
| `BESIDE` | 0.1 mm | Guess. Room next to a flat that the edge has of its own |
| `LEAST_REACH` | 2.0 mm | Guess. Less is about 4 lines and little to lean on |
| `HIGHEST` | 5.0 mm | The hand-made one, not confirmed. Every wedge layer costs about one more swap |
| `FLATTEST`, `STEEPEST` | 30°, 60° from flat | Guess. Only 45° was sliced. Flatter faces get ordinary supports; steeper ones give a thin blade |
| `CONTACT` | 0.1 mm | Guess. A quarter of a line |
| `SHARE` | 0.9 | Guess. This much of the length must touch, so a notch or a curve ends the wedge |

### Algorithm

1. **Place** every vertex with `transform`. Subtract the lowest Z, and keep it to undo later.
2. **Edge.** Take the vertices below `TOUCH`. The two farthest apart give start, direction and `length`. (From any point go to the farthest,
   from there to the farthest again.) `width` is the spread across that direction, and the middle of the spread is the middle line.
   Point the direction so that X is positive, or Y if X is 0, so the result is the same every time.
3. **It must be one edge.** Every `ALONG`, from half a step inside each end, look straight up from the bed at the middle line. The lowest surface has
   to be under 2 x `TOUCH` at `SHARE` of these places.
4. **Each side.** With `b = width/2`, the wedge starts at `inner = max(STRIP/2, b + BESIDE)` from the middle.
   - `h(a, d)` is the height of the lowest surface above the point `a` along and `d` out. Cast a vertical line through the triangles. Keep only those with a corner below
     `HIGHEST + 1` and within reach, or it is slow on 74,000 triangles.
   - Slope = the smallest `h / (d - b)` over all places from `inner` to `b + LEAST_REACH`. The smallest, so the wedge never enters the part.
   - Go further out in steps of `OUT` while the top, `slope x (d - b)`, is at most `HIGHEST`, the surface is never more than 0.02 mm below that line,
     and it is within `CONTACT` of it at `SHARE` of the places. `reach` is the last good `d - b`.
5. **Solids.** Each is a closed prism along the edge, `length` long, over a convex outline of (out, up) points:
   - **Strip**, only if `width < STRIP`: (-0.35, 0), (0.35, 0), (0.35, `first_layer`), (-0.35, `first_layer`). In the *part's own* filament.
     It gives the part back the first layer that Orca would drop. It is no wider than what Orca prints without a wedge.
   - **Wedge**, one each side: (`inner`, 0), (`b + reach`, 0), (`b + reach`, slope x reach), (`inner`, slope x (`inner` - b)). In support filament.
     Cutting off the tip also avoids an edge with no thickness.
6. **Back to the part's own coordinates.** Undo step 1's shift, then the placement: `(p - row 4) x inverse(rows 1 to 3)`.
   Then flip all triangles if the volume is negative *there*. That covers mirrored parts and parts scaled by 2, as this one is.

The solids don't overlap in different filaments, on purpose: which one wins depends on a developer setting (`enable_overlap_area_carving`, source).

### Checked on the real mesh

| Turned | Edge | Left / right | Up to | Solid volume |
|---|---|---|---|---|
| **Y 225°**, as printed | 14.36 mm | 45°, 2.85 mm / 45°, 2.85 mm | 2.85 mm | 57 + 57 mm³ |
| Hand-made, for comparison | 15.2 mm (0.4 past each end) | 2.9 mm / 5 mm | 5 mm | 64 + 190 mm³ |
| Y 45° | 65.8 mm | 45°, 2.2 mm / 50°, 4.2 mm | 4.9 mm | 148 + 665 mm³ |
| X 45°, X 315° | 34.7 mm | 45°, 4.9 mm / 55°, 2.9 mm | 5.0 mm | 423 + 198 mm³ |
| X 60°, X 300° | 34.7 mm | 60°, 2.9 mm / 40°, 3.9 mm | 4.9 mm | 240 + 213 mm³ |

All solids were closed, with every triangle edge used once each way. Mirrored and turned 30° around Z give the same wedge at Y 225°.
The other 42 of 48 steps are refused, for the reasons below. A cradle at 2.85 mm is about 10 layers of 0.28 mm.

### When to refuse

Checked before anything is sliced, in this order. `{}` is the part's name.

| Case | How it is seen | What to say |
|---|---|---|
| Good foot | `!hold.on_supports()` in the sliced rotation | Nothing. No option and no note |
| Without a mesh | No triangles | "{}: its shape can't be read." |
| Shared with another plate, or several copies | `!stands_alone(plate)`, or `Plate::instances` of all plates name the object more than once | "{}: this part is also used elsewhere, and a wedge would be added there too." |
| Several pieces, or negative parts | The object has more than one `<part>` in `model_settings.config` | "{}: it is made of several pieces." |
| Colour-painted | `paint_color` in its mesh | "{}: it is painted in several colours." |
| Two parts with one name on the plate | As in `mix` | "Two parts have the same name, so they can't be told apart." |
| Supports off, a raft, or spiral mode | `enable_support` not 1 for the part, `raft_layers` > 0, `spiral_mode` 1 | "Supports are off." and so on |
| No real support filament | Section 2 | Section 2 |
| A point | `length < SHORTEST_EDGE` | "{} stands on a point, not an edge." |
| A foot, a curved edge, or several edges side by side | `width > WIDEST_EDGE` | "{} touches the bed in more than one straight edge." |
| Several edges in one line | Step 3 fails | The same |
| Slope outside the limits | Step 4 | "The faces beside the edge are too flat or too steep for a wedge." |
| Notched, curved, or nothing above | `reach < LEAST_REACH` on either side. A wedge on one side only pushes the part over | "The faces beside the edge are too uneven for a wedge." |

**Two parts on the plate:** each part without a foot needs its own wedge. If one of them is refused, there is no option. Parts with a foot are left alone.

**No room, or the tower in the way:** needs no check of its own. The wedge touches the part above it, so it stays inside the part's outline seen from above.
If something is there, the slice shows it: a wedge line keeps counting for *parts overlap*, *tower touches model* and *off the bed*.

## 2. Contact

- **No gap.** The wedge touches the part's faces. Sliced: in the hand-made file the walls of both lie 0.42 mm apart, one line width, in the same layer.
  A gap would leave the edge as loose as before, and Orca can make supports with a gap itself.
- **Contact area** at Y 225° is about 100 mm². The faces there will have the marks of any `Z=0` interface.
- **Only in filament marked as support material** (`Filament.support`). Marked filament is made to let go of the part. The app can't see whether it does:
  it knows the mark, not which plastics stick. The user's *Generic Support For PLA* at `Z=0` is what the supports already use.
- **Refuse, always, with ordinary filament.** Without a gap, walls of the same plastic side by side are simply one part. There is no option to override it.

Which filament: `support_interface_filament`, as the preset then the project then the part's own setting give it. Refuse if:

- it is 0 or not marked as support: "A wedge has to be in support filament, or it fuses to the part. Pick a support interface filament under Options."
- the part itself, or its walls or infill, use a filament marked as support (plate 3's helmet): "The part is set to support filament itself."

The option never combines with *No support filament* (`own_filament`), which would leave the wedge as the only thing in filament 2.
The *0.2 mm gap* preset doesn't matter for the wedge: it keeps touching.

## 3. The file

### What the hand-made file has

It changes three entries. **Sliced** once from the command line without errors, so keep this form:

1. `3D/Objects/<part>.model`, the file that holds the part's mesh: two more `<object id type="model"><mesh>` before the part's.
2. `3D/3dmodel.model`, in the part's `<object>`: two more `<component>` **before** the part's own, with `p:path` to that same file and an identity transform.
3. `Metadata/model_settings.config`, in the part's `<object>`: two more `<part id=".." subtype="normal_part">` before the part's, with `name`, `matrix` and `extruder`.

It has no walls, infill, brim or support settings of its own, and no `p:UUID` or `mesh_stat`. Neither is needed on the command line. Whether Orca's *window* opens it was not checked.

### What to write

    /// A closed solid in a part's own coordinates.
    pub struct Solid { name: String, vertices: Vec<[f64; 3]>, triangles: Vec<[u32; 3]>, filament: Option<u32> }
    /// Solids added to one part, printed as pieces of it.
    pub struct Addition { item: usize, object: String, solids: Vec<Solid>, top: f64 }   // both: Clone, PartialEq, Serialize, Deserialize

- **Extra volumes of the same object**, not a separate object. A separate one would get false *parts overlap* warnings, because `gcode.rs` compares 1 mm cells between
  objects, and the part's supports wouldn't keep clear of it.
- Order: strip, wedge 1, wedge 2, then the part. Names `edge strip`, `wedge 1`, `wedge 2`.
- **Strip:** no `extruder`, so it follows the object. Also copy every setting the part's own `<part>` has, except `name`, `matrix` and `source_*`. Then Orca prints both as one piece.
- **Wedge:** `extruder` = the support filament. Source: a volume's `extruder` is applied last and covers its walls and all infill. The slice checks it anyway (section 5).
- **No other settings.** Walls, infill and brim follow the project, as in the file that was sliced. A solid wedge may be better; it hasn't been tried.
- **Ids:** the highest `<object id>` or `<part id>` in *any* file of the package plus 1. They must be unique in the whole package, because Orca looks up shared meshes by number alone (source).
- **`notes`** in `project_settings.config`: append, never replace, one line per filament (section 6). Add `notes` to `different_settings_to_system`, as other changes do.
- - Refuse, before writing, when the object's component has no `p:path`: "This project isn't stored the way Orca stores it."

`write_copy` today streams every entry unchanged except settings, scene and model settings. It now also rewrites the one mesh file per added part.
Three more pure functions next to `set_part_values`, each `(&str, ..) -> Option<String>`: insert meshes, insert components, insert parts.
Replace the loose arguments of `save_copy`, `slicing_copy` and `write_copy` by `Edits { changes, by_plate, rotations, added }` with `Default`. Callers: `candidates`, `measure`, `run_export` and `app::save_project`.
Leave the *is it the same file* check in `save_copy` as it is. The user's project is only read.

`make.py` does all of this and checks that the XML parses, the solids are closed and the vertices land where they should.

## 4. Measuring

### Today, with a wedge in the file (sliced, `sl/wedge`)

| | Sees the wedge as | Right? |
|---|---|---|
| `gcode.rs` material | A part in support filament (`misused_g`, 0.27 g) | Harmless. Only the current settings get that note |
| `gcode.rs` overlaps | The part itself, same object label | Yes |
| `air.rs` | Model. The part above it counts as held, and nothing is over air | Yes. No change |
| `hold.rs` | **The part's own foot** | **No, and unsafe** |
| `preview.rs` | The part's colour | Misleading |

### The change

A **helper** is a line that prints model (not support, brim or tower), in a filament marked as support, in an object that is also printed in unmarked filament.
Decide it from the sliced file, not from what the app added. Then a wedge made by hand counts the same.

- `gcode.rs`: two small functions that look through the text first: `support_tools(text) -> Vec<bool>`, from the last `; filament_is_support = ` line, because it comes at the end of the file;
  and `mixed_objects(text, &support_tools) -> HashSet<&str>`. Lines outside any object count as one object.
- For a helper line: call `meter.line` with `support = true`. Show it as `Layer::Interface`. Leave `kind` alone, or ironing of the part after it is taken for support ironing.
- New `Metrics.wedge_g`, `#[serde(default)]`, for the weight of helper lines.
- `hold.rs` itself doesn't change. A wedge then counts like support contact: 2%, and nothing for the part's own foot.
- A part printed *entirely* in support filament is not mixed, so it keeps its foot. A part with only its infill or walls set to support filament loses some of its foot. That errs on the safe side, and `misuse_notes` already points at the mistake.

| Plate 1, Y 225° | Foot | Own score | Hold | On supports only |
|---|---|---|---|---|
| No wedge | 14.1 mm² | 0.012 | 8.93 | Yes |
| Hand-made wedge, app today | 124.7 mm² | 1.13 | 9.27 | **No** |
| Hand-made wedge, with the change | 0 mm² | 0.000 | 8.74 | Yes |
| Wedge of this spec, expected | about 14 mm² | about 0.012 | about 8.9 | Yes |

### What the score can say about a wedge

**Nothing.** 0.012 is a wedge that does nothing, and 1.13 is one that is one piece with the part. The truth is in between and no print has shown where. The scale itself rests on one failed print.
So the hold stays what it is without the wedge, and the part stays *on supports only*.

| The app may say | Checked by |
|---|---|
| A wedge of support filament lies against both sides of the edge, up to 2.9 mm | The algorithm, and `wedge_g` in the sliced file |
| The part still has its own line on the bed | Foot in the sliced file |
| It costs so much time and so many swaps | The slice |
| No collision, nothing new over air | The existing checks |

**It may not say** that the wedge holds the part, prevents a messy tip, makes it safe or sturdy, or comes off cleanly.

The warning, always shown, in the window, on the command line and after saving G-code (`wedge_notes(choice)`):

> Plate 1: a wedge of support filament lies under the edge of UG06_C-22, up to 2.9 mm high. No print has shown yet that it holds the part or comes off
> cleanly. The part is still 116 mm tall and stands on its supports. Watch the first centimetre, and stop if the edge moves or looks messy.

`support_notes` and `hold_notes` stay on as well.

## 5. The choice

**Where:** in `make_options`, after `settle`, as a last step. Not in `try_plates`: a wedge doesn't change which rotation is best, and slicing one for every rotation costs minutes.
So rotations keep their order (D48), and a wedge can never lift one.

**From what:** the settled *plain* choice (*Rotate only*), with its changes, turns and extra support, so the only difference is the wedge. Take it before `distinct`, which can drop it for the plate as placed.

    fn with_wedge(runner, at: &Setup, plain: &Choice, seen: &Metrics) -> Result<Option<Choice>, String>
    // Ok(None): the part has a real foot. Err: why there is no wedge. One slice.
    fn wedge_came_out(new: &Metrics, plain: &Metrics, added: &[Addition], base: &Metrics) -> Result<(), String>     // pure

`wedge_came_out` rejects the slice, so the option isn't shown, when:

| Check | Limit | Why |
|---|---|---|
| `safe(new, base)` is false, or `more_air(new, plain)` | As elsewhere | |
| The part's own foot (matched by `Hold::name`) is too small | Under `FOOT_KEPT` (0.8, a guess) x strip area | The hand-made file: the part no longer touches the bed. Skip if there is no strip; then 0.8 x the foot without a wedge |
| The part's own foot is too big | Over 2 x (foot without a wedge + strip area), a guess | The wedge was printed in ordinary filament and would fuse. At Y 225° the limit is 48 mm², and such a wedge gives at least 80 |
| `wedge_g` is 0 | | The wedge wasn't printed |
| `on_supports()` is false for a part with a wedge | | Then the measuring is wrong. Never show it as sturdy |

`run_export` slices again, so it runs the same check again and refuses to save if it fails.

**Stored:** `Choice.added: Vec<Addition>` with `#[serde(default)]`. The finished solids are kept, not the settings that made them, so an option saves the same file after the constants change.
`Options.no_wedge: String` with `#[serde(default)]` holds the reason when there is none. `Variant` gets `added` too. Older runs open with both empty, and show nothing about wedges.

**Shown:**

- A card like the others, last in the row: **With a wedge (untested)**. The name carries the doubt into the table, the command line and the file name. `suggested: true`, id `<rotation>-wedge`.
- `best_choice` in `app.rs` must skip choices with `added`. That covers the preselected card and the time shown in the list of runs.
- What it changes: "Adds a wedge of support filament under the edge, 2.9 mm high: 3 min and 11 swaps more than Rotate only."
- With a reason in `no_wedge`, a weak line under the cards: "No wedge for this rotation: ...".
- The button's help text says "about 20 variations". That stays true.

## 6. The export check

`check_support_waste.py` blocks it today. Run on the sliced file: "0.11 g used for outer wall, 0.08 g used for inner wall". The collision check passes (252 changes).

**The project declares the wedge, and the script holds it to that.** Orca copies the project's `notes` to the G-code as `; notes = ...` (sliced: the line is there, empty; source: "This text will be added to the G-code"). The app writes:

    [orca-optimizer wedge: filament 2, up to 2.85 mm, 115 mm3]

The volume is that of the wedges without the strip. For that filament only, walls, infill and surfaces are allowed if **all** of this is true:

- they all lie at or below the declared top, plus half a layer (0.15 mm);
- together they are at most 1.1 x the declared volume;
- brim in that filament is at most 100 mm³. Sliced: Orca gives the wedge its brim in filament 2.

If any fails, everything is reported as before. Tower walls and support base in support filament are never allowed. The summary adds "0.27 g wedge".

The change is ready in `check_support_waste_wedge.py`. Run on the real sliced wedge with a declaration put in by hand:

| Declared | Result |
|---|---|
| Nothing | Blocked |
| Filament 2, 4.95 mm, 254 mm³ (true) | Passes |
| Filament 3, or 4.5 mm, or 150 mm³ | Blocked |
| True, with infill of the part also in filament 2 | Blocked |

The file without a wedge still passes. **Its limit:** a wedge made by hand stays blocked, which is right for `200身-plate1-wedge.3mf`. If the user deletes the wedge in Orca, the
note stays and would let up to 0.15 g through. Update `scripts/README.md`. Another agent added `scripts/test_*.py` today: put these tests there.

## 7. Tests

Use the constants, not their numbers. The mesh is a prism with a V-shaped underside, built in the test, with slopes and length as arguments.

**`wedge.rs`**

- Limits, each at the value and just past it on both sides where there are two: `SHORTEST_EDGE`, `WIDEST_EDGE`, `FLATTEST`, `STEEPEST`, `LEAST_REACH`, `HIGHEST` (a long face ends the wedge there), `SHARE` (a notch just under and just over a tenth of the length), `CONTACT`, `TOUCH` (an edge tilted a little).
- Refused: a cone (point), a flat foot, two edges side by side, two in one line with a gap, a curved edge, one side vertical, no triangles.
- Width at `STRIP`: strip just below, no strip at it.
- Every solid: closed, positive volume, never inside the part, lowest point on the bed after placing.
- The same wedge for: a mirrored part, a part scaled by 2, any turn around Z, triangles in another order.

**`project.rs`**

- Without additions the copy is the same as before. With one: read it back with `Project::parts`. The new solids come before the part, ids are new in the whole package, the other parts don't change.
- Ids when another file has the highest one. A part whose `<part>` has settings of its own: they are on the strip, not on the wedge.
- `notes`: empty, already filled, missing. Settings as a list. A component without `p:path` is refused before a file is made. The original keeps its bytes.
- The file is refused as target if it is the original, also with a wedge.

**`gcode.rs`, `hold.rs`**

- A wedge is no foot: part and block in one object, the block in support filament. Foot, `own` and `on_supports` equal those without the block. **Write this one first: it fails today.**
- Object entirely in support filament: unchanged. No filament marked, the setting missing, one filament: unchanged. Two objects, one of them all in support filament. No object labels.
- A label without printing. Ironing of the part right after a wedge line is still the part.

**`engine.rs`**

- `wedge_came_out`: each limit, and just past it. The hand-made case (foot 0) and the fused case (foot 85) are refused.
- No wedge for: a real foot, supports off, interface filament 0, one filament, filament not marked, a part in support filament, a plate that shares a part, two parts with one name, one of two parts refused. Two footless parts get one each.
- Preset with an interface filament: that one is used. A `run.json` without the new fields opens, and one with them comes back the same.
- `wedge_notes` for every choice with `added`, none without. A failed or stopped slice leaves the other options and the run as they were.

**`app.rs`** (`Screen`): the card and its warning show; it is never preselected, also when it is quickest or the only one; the reason shows when there is none; an old run shows neither.

**`check_support_waste.py`**: the table in section 6, each limit and just past it, two declarations for one filament, a broken declaration, other text in the notes.

**What tests can't show** goes in `backlog.md`: whether the wedge holds, whether it comes off, and whether Orca's window opens the file.

### Slices

One at a time, at low priority. Compare with the same print without a wedge (sliced): 6h26m41s, 234 swaps, foot 14.1 mm².

| | Slice | It settles | Pass |
|---|---|---|---|
| **S1, before writing any Rust** | `wedge-S1.3mf`, plate 1: `snapmaker-orca.exe --debug 1 --no-check --slice 1 --outputdir OUT wedge-S1.3mf` | Whether the strip gives the part its first layer back, and `notes` reaches the G-code | `layer1.py`: on layer 1, filament 1 near x 165.9 and filament 2 on both sides. `meter.py helper`: foot 8 to 48 mm², own under 0.5. Both scripts in section 6 pass |
| S2 | The same with `layer_height` 0.12 | Thin layers | The same |
| S3, at the end | `prints/200身-filament1.3mf`, below | The whole feature | Below |

If S1 has no filament 1 on layer 1, **stop and don't build the option**: the wedge then costs the part its only grip on the bed. Next thing to try: remove the strip and start the wedges at
`first_layer` instead of 0. Source: layer 1 is then empty in every volume, so Orca copies layer 2 for each of them.

S3, in a temporary folder:

    LOCALAPPDATA="C:/some/temp" target/release/orca-optimizer.exe --cli "prints/200身-filament1.3mf" --plates 1 --turn y --layer 0.28 --jobs 1 --rotation rotation14a-1

`rotation14a-1` should be Y 225°: check that in the list. Expected, against *Rotate only* of the same run: about 11 more swaps and 3 to 4 minutes more (17 layers of hand-made wedge cost 18 swaps and 5m18s), foot between 8 and 48 mm²,
own under 0.5, *on supports only*, the warning, and both scripts pass on the exported G-code. Y 225° still isn't among the 5 best.
Then the same with `--rotation best`: no wedge and no note about one, if that rotation has a real foot.

## 8. Size

Build in this order. Each step is useful alone:

1. **The measuring fix** (section 4). Small, and it closes a false *sturdy*. Do this even if the rest waits.
2. **S1.** Seconds of slicing that decide whether to go on.
3. **The export check** (section 6).
4. **The smallest option:** one straight edge, both sides, one solid per side, only from *Rotate only*, only on the rotation the user picked. This is sections 1, 2, 3 and 5.

Update `docs/design.md`: a section on the wedge, the module table, *Checks that can rule an option out*, and the wrong row under *Support styles*. Also `README.md`, `backlog.md` and `decisions.md`. Then have it reviewed, as `AGENTS.md` asks.

**Leave out:** a wedge on Careful, Balanced or Aggressive; wedges for points, curves or several edges; one-sided wedges; solid infill or a brim of its own; a wedge while ranking rotations; choosing its height.

**Considered and not chosen: a support enforcer.** A `support_enforcer` volume around the edge would have Orca make its own support there, and nothing in sections 4 and 6 would be needed.
But Orca keeps 0.35 mm beside the part (`support_object_xy_distance`), so it may not steady the edge, and what tree supports make this close to the bed is unknown. If S1 fails, slicing one is worth trying.

**When the warning can go:** after a print with the wedge has gone to the end, with how the tip looked and how the wedge came off, added to `samples/`. One print takes away "untested". It doesn't make the option sturdy: that takes a hold score that has been set from several prints.
