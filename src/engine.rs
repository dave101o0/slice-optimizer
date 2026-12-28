//! Slices variations of a project, measures them and builds recommendations.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::air::{Air, MIN_AREA};
use crate::gcode::{self, Metrics, Warning};
use crate::hold::{as_firm_as, firm_enough, shakiness, Hold, SHAKY, STURDY};
use crate::orient::{self, Axes, Rotation, Source, Turning, AXIS_TURNS, PER_SOURCE, STEPS};
use crate::preset::{least_bottom_gap, thickest_layer, too_thick_for_a_gap, touches_below, Gap, Preset, BOTTOM_GAP, BOTTOM_LAYERS, LEAST_BOTTOM_GAP, THICKEST, TOP_GAP};
use crate::project::{Changes, Part, PlateChanges, Project};
use crate::store::{self, Info, Run};

/// Tree supports come out a little different every time, so the current settings are sliced
/// this many times and improvements no larger than the spread are ignored.
const REPEATS: usize = 3;
const MIN_GAIN: f64 = 0.01;
/// Extra turns around Z for the best ways up, in degrees. Half a turn gives the same layer lines.
const Z_TURNS: [f64; 5] = [30.0, 60.0, 90.0, 120.0, 150.0];
/// How many of the rotations around single axes are named as the best, all axes together.
pub const TOP: usize = 5;
/// How much a shaky plate counts against the Aggressive option: a plate which is not held at
/// all has to be 30% better than a sturdy one. This is the balance between swaps, time and
/// stability. The other options want every part sturdy, and only settle for less when no way
/// to print it is; then it counts in full.
const DARING: f64 = 0.3;
/// Slicing the same thing again can come out a little less firm.
const MARGIN: f64 = 1.15;
/// Printing without support filament gives rougher undersides, so it has to gain this much.
const ROUGHER: f64 = 0.1;
const SLICE_TIMEOUT: Duration = Duration::from_secs(900);

pub const BASE: &str = "base";

pub type Outcome = Result<Metrics, String>;
pub type PlateResults = BTreeMap<u32, Outcome>;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Debug, Serialize, Deserialize)]
pub enum Risk {
    Low,
    Medium,
    High,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Tweak {
    pub name: String,
    pub note: String,
    pub risk: Risk,
}

/// Something that was sliced and can be previewed, saved or sliced again.
#[derive(Clone, Serialize, Deserialize)]
pub struct Choice {
    pub id: String,
    pub name: String,
    /// Shown as a suggestion rather than only listed in the table.
    pub suggested: bool,
    pub tweaks: Vec<Tweak>,
    pub changes: Changes,
    /// Plates whose parts are turned.
    pub rotate: Vec<u32>,
    /// Plates that get fuller support than the rest, so nothing prints over air.
    #[serde(default)]
    pub support: PlateChanges,
    /// Plates whose supports use the part's own filament, to avoid swaps.
    #[serde(default)]
    pub own_filament: Vec<u32>,
    /// Whether `rotate` means the sturdiest way up rather than the quickest.
    #[serde(default)]
    pub sturdy: bool,
    /// The placements to use instead of the report's best ones, for a rotation from `Report::trials`.
    #[serde(default)]
    pub turns: Vec<Rotation>,
    pub results: PlateResults,
    /// Preview file for each plate.
    pub previews: BTreeMap<u32, String>,
}

impl Choice {
    /// Plates that get more support than the project asks for.
    pub fn fuller_support(&self) -> Vec<u32> {
        let more = |c: &Changes| c.iter().any(|(k, _)| SUPPORT_STEPS.contains(&k.as_str()));
        self.support.iter().filter(|(_, c)| more(c)).map(|(p, _)| *p).collect()
    }
}

/// Whether a part of this rotation stands on supports alone.
fn stilted(trial: &Trial) -> bool {
    trial.choice.results.values().flatten().any(|m| m.on_supports().next().is_some())
}

/// Whether any part has no foot that holds it, whatever its score.
fn footless(m: &Metrics) -> bool {
    m.hold.iter().any(Hold::on_supports)
}

/// One rotation of one plate that was sliced, whether or not it was any good.
#[derive(Clone, Serialize, Deserialize)]
pub struct Trial {
    pub plate: u32,
    pub source: Source,
    /// Can be looked at, saved and sliced like any other choice.
    pub choice: Choice,
}

/// The options made for one rotation of one plate, when the user asked for them.
#[derive(Clone, Serialize, Deserialize)]
pub struct Options {
    pub plate: u32,
    /// The trial they start from, or `BASE` for the plate as it stands in the project.
    pub rotation: String,
    /// Every setting tested on its own, then the suggestions.
    pub choices: Vec<Choice>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Report {
    /// The first choice is always the project as it is. Runs from before 0.6 also have their
    /// options here, made for all plates together.
    pub choices: Vec<Choice>,
    pub rotations: BTreeMap<u32, Vec<Rotation>>,
    /// The same for choices that put stability first, where that differs.
    #[serde(default)]
    pub sturdy_rotations: BTreeMap<u32, Vec<Rotation>>,
    /// Plates that could not be sliced as they are.
    pub skipped: Vec<(u32, String)>,
    /// Plates where the slicer did not report a usable rotation.
    pub no_rotation: Vec<u32>,
    pub tower_fix: bool,
    /// How much repeated slices of the same settings differed, as a fraction.
    #[serde(default)]
    pub noise: f64,
    /// Every rotation that was sliced. Empty in runs from before 0.5.
    #[serde(default)]
    pub trials: Vec<Trial>,
    /// The same as `noise`, for each plate. Empty in runs from before 0.6.
    #[serde(default)]
    pub spread: BTreeMap<u32, f64>,
    #[serde(default)]
    pub options: Vec<Options>,
    /// Which rotations were tried. None in runs from before 0.7, which all turned around X and Y.
    #[serde(default)]
    pub turning: Option<Turning>,
    /// The settings the user picked. Everything but the current settings was sliced with them.
    /// Empty in runs from before 0.8.
    #[serde(default)]
    pub preset: Preset,
    /// What to know about the preset in this project.
    #[serde(default)]
    pub preset_notes: Vec<String>,
}

impl Report {
    pub fn base(&self) -> Option<&Choice> {
        self.choices.first()
    }

    pub fn choice(&self, id: &str) -> Option<&Choice> {
        let made = self.options.iter().flat_map(|o| &o.choices);
        self.choices.iter().chain(self.trials.iter().map(|t| &t.choice)).chain(made).find(|c| c.id == id)
    }

    /// Whether this run is from before 0.6, when options were made for all plates together.
    pub fn made_together(&self) -> bool {
        self.choices.len() > 1
    }

    /// The options made for a rotation of a plate, if there are any yet.
    pub fn options(&self, plate: u32, rotation: &str) -> Option<&Options> {
        self.options.iter().find(|o| o.plate == plate && o.rotation == rotation)
    }

    /// The plate a choice was made for, if it was made for only one.
    pub fn plate_of(&self, id: &str) -> Option<u32> {
        let trial = self.trials.iter().find(|t| t.choice.id == id).map(|t| t.plate);
        trial.or_else(|| self.options.iter().find(|o| o.choices.iter().any(|c| c.id == id)).map(|o| o.plate))
    }

    /// The best sturdy rotation tried on a plate.
    pub fn best_trial(&self, plate: u32) -> Option<&Trial> {
        let best = self.sturdy_rotations.get(&plate)?;
        self.trials.iter().find(|t| t.plate == plate && t.choice.turns == *best)
    }

    /// The best rotations of a plate that was turned around single axes, best first, whichever axis
    /// they are around. There are fewer than `TOP` when the rest have a new problem or stand too loosely. Empty for other runs,
    /// which show their best for each step size instead.
    pub fn top(&self, plate: u32) -> Vec<&Trial> {
        let base = self.base().and_then(|b| b.results.get(&plate)?.as_ref().ok());
        let (Some(Turning::Around(_)), Some(base)) = (self.turning, base) else { return vec![] };
        let ranked = |t: &'_ Trial| rank(t.choice.results.get(&plate)?.as_ref().ok()?, base);
        let mut list: Vec<_> = self.trials.iter().filter(|t| t.plate == plate).filter_map(|t| Some((ranked(t)?, t))).collect();
        list.sort_by(|a, b| a.0.0.cmp(&b.0.0).then(a.0.1.total_cmp(&b.0.1)));
        list.into_iter().take(TOP).map(|(_, t)| t).collect()
    }

    /// What a rotation is used for: the sturdiest good one, the quickest, or neither.
    pub fn role(&self, trial: &Trial) -> Option<&'static str> {
        let is = |best: &BTreeMap<u32, Vec<Rotation>>| best.get(&trial.plate) == Some(&trial.choice.turns);
        match (is(&self.sturdy_rotations), is(&self.rotations)) {
            // Sturdy only by a guess, so do not call it that.
            (true, _) if stilted(trial) => Some("best of those tried"),
            (true, true) => Some("best rotation"),
            (true, false) => Some("best sturdy rotation"),
            (false, true) => Some("quickest rotation"),
            _ => None,
        }
    }

    /// Part placements for the plates this choice turns.
    pub fn placements(&self, choice: &Choice) -> Vec<Rotation> {
        if !choice.turns.is_empty() {
            return choice.turns.clone();
        }
        let sturdy = |p: &u32| self.sturdy_rotations.get(p).filter(|_| choice.sturdy);
        choice.rotate.iter().filter_map(|p| sturdy(p).or(self.rotations.get(p))).flatten().cloned().collect()
    }
}

pub enum Event {
    Progress { done: usize, total: usize, text: String },
    Update(Box<Run>),
    /// Ok carries a message to show, which may be empty.
    Finished(Result<String, String>),
}

pub fn totals(results: &PlateResults) -> Outcome {
    let mut sum = Metrics::default();
    for (plate, outcome) in results {
        let m = outcome.as_ref().map_err(|e| format!("plate {plate}: {e}"))?;
        sum.seconds += m.seconds;
        sum.total_g += m.total_g;
        sum.support_g += m.support_g;
        sum.tower_g += m.tower_g;
        sum.special_g += m.special_g;
        sum.misused_g += m.misused_g;
        sum.swaps += m.swaps;
        sum.hold.extend(m.hold.iter().cloned());
        if let Some(air) = &m.air {
            // Spots belong to a plate, so only the sums are kept.
            let all = sum.air.get_or_insert_with(Air::default);
            all.area += air.area;
            all.reach = all.reach.max(air.reach);
        }
        for w in &m.warnings {
            if !sum.warnings.contains(w) {
                sum.warnings.push(*w);
            }
        }
    }
    sum.hold.sort_by(|a, b| a.score.total_cmp(&b.score));
    Ok(sum)
}

/// Plates where a part itself is assigned to support filament.
pub fn misuse_notes(base: &PlateResults) -> Vec<String> {
    base.iter()
        .filter_map(|(plate, o)| Some((plate, o.as_ref().ok()?.misused_g)))
        .filter(|(_, g)| *g > 0.1)
        .map(|(plate, g)| {
            format!("Plate {plate}: {g:.1} g of the parts themselves print in support filament. \
                     If that is not intended, change the part's filament in Orca.")
        })
        .collect()
}

/// What prints over air on each plate of a choice. The flag tells whether it is worse than now.
pub fn air_notes(choice: &Choice, base: &Choice) -> Vec<(u32, bool, String)> {
    choice
        .results
        .iter()
        .filter_map(|(plate, o)| Some((*plate, o.as_ref().ok()?)))
        .filter(|(_, m)| m.droops())
        .filter_map(|(plate, m)| {
            let air = m.air.as_ref()?;
            let worst = air.spots.iter().max_by(|a, b| a.reach.total_cmp(&b.reach))?;
            let old = base.results.get(&plate).and_then(|o| o.as_ref().ok());
            let worse = old.is_some_and(|b| more_air(m, b));
            let same = if choice.id == BASE || worse { "" } else { " Your current settings do this too." };
            let text = format!(
                "Plate {plate}: about {:.0} mm\u{b2} prints over air and may droop, worst at {:.1} mm height.{same}",
                air.area, worst.z,
            );
            Some((plate, worse, text))
        })
        .collect()
}

/// Parts that may come loose on each plate of a choice. The flag tells whether it is worse than now.
pub fn hold_notes(choice: &Choice, base: &Choice) -> Vec<(bool, String)> {
    choice
        .results
        .iter()
        .filter_map(|(plate, o)| {
            let h = o.as_ref().ok()?.loose()?;
            let old = base.results.get(plate).and_then(|o| o.as_ref().ok());
            let before = old.and_then(|m| m.hold.iter().find(|b| b.part == h.part));
            let worse = before.is_some_and(|b| h.score < b.score * 0.9);
            let same = if choice.id == BASE || worse { "" } else { " Your current settings are no better." };
            let name = h.name();
            let text = format!(
                "Plate {plate}: {} is {:.0} mm tall with only {:.0} mm\u{b2} of its own on the bed, so it may come loose.{same}",
                if name.is_empty() { "a part" } else { name }, h.height, h.foot,
            );
            Some((worse, text))
        })
        .collect()
}

/// Parts of a choice that stand on supports alone. Their score can look good, but nothing has
/// shown yet how well supports hold. Left out where `hold_notes` already warns.
pub fn support_notes(choice: &Choice) -> Vec<String> {
    let measured = choice.results.iter().filter_map(|(plate, o)| Some((plate, o.as_ref().ok()?)));
    measured
        .flat_map(|(plate, m)| m.on_supports().map(move |h| (plate, h)))
        .map(|(plate, h)| {
            let name = if h.name().is_empty() { "a part" } else { h.name() };
            format!(
                "Plate {plate}: {name} is {:.0} mm tall and stands on its supports alone, with {:.0} mm\u{b2} of its own on the bed. \
                 Its first layers can come out messy, and its hold of {:.1} is a guess, because no print has shown how well supports hold.",
                h.height, h.foot, h.score,
            )
        })
        .collect()
}

/// Plates where support ironing is on but was not done, which nothing in Orca points out.
pub fn ironing_notes(choice: &Choice) -> Vec<String> {
    let measured = choice.results.iter().filter_map(|(plate, o)| Some((plate, o.as_ref().ok()?)));
    measured
        .filter(|(_, m)| m.not_ironed)
        .map(|(plate, _)| {
            format!(
                "Plate {plate}: support ironing is on, but Orca left it out, so it does not make undersides smoother. \
                 Snapmaker Orca 2.4.3 does not iron tree supports in the Slim, Strong or Hybrid style.",
            )
        })
        .collect()
}

/// Parts that supports may fuse to where they stand on them, when `project` is sliced with these
/// changes, some of them only for the parts on one plate.
pub fn bottom_notes(changes: &Changes, by_plate: &PlateChanges, project: &Project, plates: &[u32]) -> Vec<String> {
    project
        .plates
        .iter()
        .filter(|p| plates.contains(&p.number))
        .filter_map(|p| {
            let touched: BTreeSet<&str> = p
                .parts()
                .filter(|(object, _)| touches_below(|key| sliced_with(changes, by_plate.get(&p.number), project, object, key)))
                .map(|(_, name)| if name.is_empty() { "a part" } else { name })
                .collect();
            (!touched.is_empty()).then(|| {
                let names = touched.into_iter().collect::<Vec<_>>().join(", ");
                format!(
                    "Plate {}: supports that stand on {names} have no interface and too small a gap below them, so they may fuse. \
                     Pick another option, or set a bottom Z distance of {LEAST_BOTTOM_GAP} mm in Orca, or a full layer if that is more.",
                    p.number,
                )
            })
        })
        .collect()
}

/// The value a part is sliced with: what is written on the part comes before the whole project.
fn sliced_with<'a>(
    changes: &'a Changes, on_plate: Option<&'a Changes>, project: &'a Project, object: &str, key: &str,
) -> Option<&'a str> {
    let last = |changes: &'a Changes| changes.iter().rev().find(|c| c.0 == key).map(|c| c.1.as_str());
    let on_part = on_plate.and_then(last).or_else(|| project.own_setting(object, key));
    on_part.or_else(|| last(changes)).or_else(|| project.setting(key))
}

/// Whether clearly more prints over air than before. Tree supports vary a little by themselves.
fn more_air(new: &Metrics, old: &Metrics) -> bool {
    new.over_air() >= most_air(old, false)
}

/// The area over air that is still acceptable: `strict` asks for none worth mentioning.
fn most_air(base: &Metrics, strict: bool) -> f64 {
    if strict { MIN_AREA } else { base.over_air() + (base.over_air() * 0.25).max(MIN_AREA) }
}

/// Lower is better; 1.0 equals the current settings.
fn score(new: &Metrics, base: &Metrics) -> f64 {
    let time = new.seconds / base.seconds.max(1.0);
    let old_material = base.support_g + base.tower_g;
    if old_material < 0.05 {
        return time;
    }
    let material = (new.support_g + new.tower_g) / old_material;
    if base.swaps == 0 {
        return 0.5 * time + 0.5 * material;
    }
    // Swaps take time and material, and every one is also a chance for something to go wrong.
    0.4 * time + 0.4 * material + 0.2 * new.swaps as f64 / base.swaps as f64
}

/// `score`, made worse by whatever may come loose.
fn risky_score(new: &Metrics, base: &Metrics, caution: f64) -> f64 {
    score(new, base) * (1.0 + caution * shakiness(&new.hold))
}

fn new_warnings(new: &Metrics, base: &Metrics) -> Vec<Warning> {
    new.warnings.iter().copied().filter(|w| !base.warnings.contains(w)).collect()
}

/// Whether a tool change could hit the print on any plate. Such a choice is never saved.
pub fn collides(results: &PlateResults) -> bool {
    results.values().flatten().any(|m| m.warnings.contains(&Warning::Collision))
}

/// Whether options can be made for a rotation of a plate. If not, why.
pub fn can_make(report: &Report, plate: u32, rotation: &str) -> Result<(), String> {
    starting_point(report, plate, rotation).map(|_| ())
}

/// The current settings of a plate, and the rotation its options start from.
fn starting_point<'a>(report: &'a Report, plate: u32, rotation: &str) -> Result<(&'a Metrics, &'a Choice, &'a Metrics), String> {
    let sliced = |c: &'a Choice| c.results.get(&plate).and_then(|o| o.as_ref().ok());
    let base = report.base().and_then(sliced).ok_or("This plate could not be sliced as it is.")?;
    let start = report.choice(rotation).ok_or("This rotation is no longer in the run.")?;
    let seen = sliced(start).ok_or("This rotation could not be sliced.")?;
    // What is wrong with the project already is not a reason to refuse it.
    if rotation != BASE && !safe(seen, base) {
        let list: Vec<_> = seen.warnings.iter().map(|w| w.text()).collect();
        return Err(format!("This rotation has a problem that no option can have: {}.", list.join(", ")));
    }
    Ok((base, start, seen))
}

/// Every plate sliced and none gained a problem it did not have before.
fn acceptable(results: &PlateResults, base: &PlateResults) -> bool {
    base.iter().all(|(plate, b)| match (results.get(plate), b) {
        (Some(Ok(new)), Ok(old)) => safe(new, old),
        _ => false,
    })
}

#[derive(Clone)]
struct Lever {
    group: &'static str,
    tweak: Tweak,
    changes: Changes,
}

fn levers(project: &Project, base: &Metrics) -> Vec<Lever> {
    let mut list = Vec::new();
    let mut add = |risk, group, name: String, note: &str, changes: &[(&str, &str)]| {
        let changes = changes.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        list.push(Lever { group, tweak: Tweak { name, note: note.into(), risk }, changes });
    };
    let n = |key: &str| project.number(key);

    if n("sparse_infill_density").is_some_and(|v| v > 10.0) {
        add(Risk::Low, "infill", "Infill 10%".into(), "slightly weaker inside", &[("sparse_infill_density", "10%")]);
    }
    if base.swaps > 0 {
        if n("prime_volume").is_some_and(|v| v > 40.0) {
            add(Risk::Low, "prime", "Prime volume 40".into(), "less nozzle priming", &[("prime_volume", "40")]);
        }
        if n("prime_volume").is_some_and(|v| v > 30.0) {
            add(Risk::Medium, "prime", "Prime volume 30".into(), "possible weak lines after swaps", &[("prime_volume", "30")]);
        }
    }
    if project.setting("enable_support") == Some("1") {
        let angle = n("support_threshold_angle").unwrap_or(0.0);
        for (value, risk, note) in [
            ("30", Risk::Low, "steeper overhangs left unsupported"),
            ("25", Risk::Medium, "some overhangs may droop"),
            ("20", Risk::High, "overhangs likely to droop"),
        ] {
            if angle > value.parse().unwrap() {
                add(risk, "angle", format!("Support angle {value}"), note, &[("support_threshold_angle", value)]);
            }
        }
        if n("support_interface_top_layers").is_some_and(|v| v > 2.0) {
            add(Risk::Medium, "top", "2 top interface layers".into(), "slightly rougher undersides", &[("support_interface_top_layers", "2")]);
        }
        // The gap for the whole project misses a part that has its own.
        if n(BOTTOM_LAYERS).is_some_and(|v| v != 0.0) && project.parts_with_own(BOTTOM_GAP).is_empty() {
            let gap = n(BOTTOM_GAP).unwrap_or(0.0).max(least_bottom_gap(thickest_layer(project))).to_string();
            add(
                Risk::Medium, "bottom", "No bottom interface".into(), "a gap instead; marks where supports stand on the model",
                &[(BOTTOM_LAYERS, "0"), (BOTTOM_GAP, &gap)],
            );
        }
        if project.setting("support_on_build_plate_only") == Some("0") {
            add(Risk::High, "plate", "Supports from bed only".into(), "areas above the model get no support", &[("support_on_build_plate_only", "1")]);
        }
        // 0 means "whatever filament is already printing", so supports cause no swaps.
        let no_gap = too_thick_for_a_gap(project) || [TOP_GAP, BOTTOM_GAP].iter().any(|k| !project.parts_with_own(k).is_empty());
        if base.special_g > 0.0 && n("support_interface_filament").is_some_and(|v| v != 0.0) && !no_gap {
            add(
                Risk::High, "interface", "No support filament (0.2 mm gap)".into(),
                "harder removal, rougher undersides",
                &[
                    ("support_interface_filament", "0"),
                    ("support_top_z_distance", "0.2"),
                    ("support_bottom_z_distance", "0.2"),
                    ("support_interface_spacing", "0.5"),
                    ("support_bottom_interface_spacing", "0.5"),
                ],
            );
        }
    }
    let (height, nozzle) = (n("layer_height").unwrap_or(9.0), n("nozzle_diameter").unwrap_or(0.4));
    for value in ["0.16", "0.20", "0.24", "0.28"] {
        let v: f64 = value.parse().unwrap();
        if v >= height + 0.035 && v <= nozzle * THICKEST + 1e-9 {
            add(Risk::High, "layer", format!("Layer height {value}"), "more visible layer lines", &[("layer_height", value)]);
            break;
        }
    }
    list
}

/// The settings to test one by one: not those the user already decided.
fn open_levers(project: &Project, preset: &Preset, base: &Metrics) -> Vec<Lever> {
    let mut list = levers(&project.with(&preset.pinned()), base);
    list.retain(|l| preset.allows(&l.changes));
    list
}

/// Combine the most useful lever of each group, up to the allowed risk.
fn choose(levers: &[(Lever, PlateResults)], base: &PlateResults, limit: Risk, noise: f64) -> Vec<Lever> {
    let Ok(base_total) = totals(base) else { return Vec::new() };
    let mut best: BTreeMap<&str, (f64, &Lever)> = BTreeMap::new();
    for (lever, results) in levers {
        let droops = base.iter().any(|(plate, b)| {
            matches!((results.get(plate), b), (Some(Ok(new)), Ok(old))
                if more_air(new, old) || !as_firm_as(&new.hold, &old.hold))
        });
        // Aggressive may use them: support is added back later, only on the plates that need it.
        let droops = droops && limit < Risk::High;
        if lever.tweak.risk > limit || droops || !acceptable(results, base) {
            continue;
        }
        let Ok(total) = totals(results) else { continue };
        let gain = 1.0 - score(&total, &base_total);
        if gain >= MIN_GAIN + noise && best.get(lever.group).is_none_or(|b| gain > b.0) {
            best.insert(lever.group, (gain, lever));
        }
    }
    // Priming no longer matters if dropping support filament removes every swap.
    if best.contains_key("interface") {
        let no_swaps = levers.iter().any(|(l, r)| l.group == "interface" && totals(r).is_ok_and(|t| t.swaps == 0));
        if no_swaps {
            best.remove("prime");
        }
    }
    best.into_values().map(|(_, l)| l.clone()).collect()
}

/// Results of one variant, and the preview belonging to each.
#[derive(Clone, Default)]
struct Measured {
    results: PlateResults,
    previews: BTreeMap<u32, String>,
}

impl Measured {
    fn insert(&mut self, plate: u32, outcome: Outcome, key: String) {
        self.results.insert(plate, outcome);
        self.previews.insert(plate, key);
    }

    fn choice(self, id: &str, name: &str) -> Choice {
        Choice {
            id: id.into(), name: name.into(), suggested: false, tweaks: vec![], changes: vec![],
            rotate: vec![], support: PlateChanges::new(), own_filament: vec![], sturdy: false,
            turns: vec![], results: self.results, previews: self.previews,
        }
    }
}

/// From repeated slices of the same settings: the middle result of each plate, how much each
/// plate varied, and how much the total varied.
fn typical(samples: &[Measured]) -> (Measured, BTreeMap<u32, f64>, f64) {
    let mut middle = Measured::default();
    let mut spread = BTreeMap::new();
    for plate in samples[0].results.keys() {
        let mut good: Vec<(&Metrics, &String)> = samples
            .iter()
            .filter_map(|s| Some((s.results.get(plate)?.as_ref().ok()?, s.previews.get(plate)?)))
            .collect();
        let Some(first) = good.first().map(|g| g.0) else {
            middle.insert(*plate, samples[0].results[plate].clone(), samples[0].previews[plate].clone());
            continue;
        };
        good.sort_by(|a, b| score(a.0, first).total_cmp(&score(b.0, first)));
        let (metrics, key) = good[good.len() / 2];
        spread.insert(*plate, good.iter().map(|g| (score(g.0, metrics) - 1.0).abs()).fold(0.0, f64::max));
        middle.insert(*plate, Ok(metrics.clone()), key.clone());
    }
    let total = match totals(&middle.results) {
        Ok(base) => samples
            .iter()
            .filter_map(|s| totals(&s.results).ok())
            .map(|t| (score(&t, &base) - 1.0).abs())
            .fold(0.0, f64::max),
        Err(_) => 0.0,
    };
    (middle, spread, total)
}

/// Where options are made: one plate, standing in the rotation the user picked.
struct Setup<'a> {
    plate: u32,
    base: &'a Metrics,
    /// Empty if the plate stays as it is.
    turns: BTreeMap<u32, Vec<Rotation>>,
    /// Starts the name of every option and preview made here.
    key: String,
}

impl Setup<'_> {
    fn variant(&self, id: &str, name: &str, changes: Changes, support: Changes) -> Variant {
        Variant {
            key: format!("{}-{id}", self.key), name: name.into(), changes, support, turns: self.turns.clone(),
            plates: vec![self.plate],
        }
    }

    fn choice(&self, measured: Measured, id: &str, name: &str, changes: Changes) -> Choice {
        let turns: Vec<Rotation> = self.turns.values().flatten().cloned().collect();
        Choice {
            changes, rotate: self.turns.keys().copied().collect(), turns, sturdy: true,
            ..measured.choice(&format!("{}-{id}", self.key), name)
        }
    }
}

/// Starts the names of everything made for a rotation. Trials already have the plate in theirs.
fn options_key(plate: u32, rotation: &str) -> String {
    if rotation == BASE { format!("now-{plate}") } else { rotation.into() }
}

/// A suggestion whose support still has to be decided.
struct Draft {
    id: String,
    name: String,
    tweaks: Vec<Tweak>,
    changes: Changes,
    /// Nothing may print over air, not even where the current settings already do.
    strict: bool,
    /// Every part must stand sturdily, if there is a way.
    sturdy: bool,
    /// Whether it may do without support filament to save swaps.
    own_filament: bool,
    measured: Measured,
}

/// One way to print one plate.
#[derive(Clone)]
struct Way {
    /// How much fuller than usual its support is; 0 is as set in the project.
    level: usize,
    /// Supports use the part's own filament.
    own: bool,
    metrics: Metrics,
    preview: String,
}

/// What counts when choosing between ways to print a plate.
#[derive(Clone, Copy)]
struct Rules<'a> {
    base: &'a Metrics,
    strict: bool,
    sturdy: bool,
}

impl Rules<'_> {
    fn cost(&self, w: &Way) -> f64 {
        risky_score(&w.metrics, self.base, if self.sturdy { 1.0 } else { DARING }) * if w.own { 1.0 + ROUGHER } else { 1.0 }
    }

    fn supported(&self, w: &Way) -> bool {
        w.metrics.over_air() < most_air(self.base, self.strict)
    }

    fn good(&self, w: &Way) -> bool {
        self.supported(w) && firm_enough(&w.metrics.hold, self.sturdy)
    }

    /// The best way among those that neither droop nor stand shakily. Without one, the least bad:
    /// the user picked the rotation, so it is not turned down here, and its warning is shown.
    fn best<'w>(&self, ways: &'w [Way]) -> Option<&'w Way> {
        let cheapest = |keep: &dyn Fn(&Way) -> bool| {
            ways.iter().filter(|w| keep(w)).min_by(|a, b| self.cost(a).total_cmp(&self.cost(b)))
        };
        cheapest(&|w| self.good(w))
            .or_else(|| cheapest(&|w| self.supported(w) && firm_enough(&w.metrics.hold, false)))
            .or_else(|| cheapest(&|w| self.supported(w) && as_firm_as(&w.metrics.hold, &self.base.hold)))
            .or_else(|| cheapest(&|w| self.supported(w)))
            .or_else(|| ways.iter().min_by(|a, b| a.metrics.over_air().total_cmp(&b.metrics.over_air())))
    }

    /// Whether `way` droops or is shaky, and could still win with more support. That never makes
    /// a plate faster, so there is no point in trying when something better is already good.
    fn worth_supporting(&self, way: &Way, ways: &[Way]) -> bool {
        !self.good(way) && !ways.iter().any(|w| self.good(w) && self.cost(w) <= score(&way.metrics, self.base))
    }
}

/// Makes supports use whatever filament the part is printed in, with a gap to break them off.
fn own_filament() -> Changes {
    let filament = ["support_filament", "support_interface_filament"].map(|k| (k.into(), "0".into()));
    filament.into_iter().chain(Gap::Break.changes()).collect()
}

/// Whether options may print supports in the part's own filament, which needs a gap all around.
fn may_drop_support_filament(project: &Project, preset: &Preset) -> bool {
    preset.allows(&own_filament()) && !too_thick_for_a_gap(&project.with(&preset.pinned()))
}

/// Turned off one after the other for more support.
const SUPPORT_STEPS: [&str; 2] = ["support_critical_regions_only", "support_remove_small_overhang"];

/// Settings that make automatic supports more thorough, one step at a time.
fn support_levels(project: &Project) -> Vec<Changes> {
    if project.setting("enable_support") != Some("1") {
        return vec![];
    }
    let mut changes = Changes::new();
    SUPPORT_STEPS
        .into_iter()
        .filter(|key| project.setting(key) == Some("1"))
        .map(|key| {
            changes.push((key.into(), "0".into()));
            changes.clone()
        })
        .collect()
}

struct Sliced {
    _folder: tempfile::TempDir,
    gcode: PathBuf,
    log: String,
}

fn slice(orca: &Path, file: &Path, plate: u32, orient: bool, cancel: &AtomicBool) -> Result<Sliced, String> {
    let folder = tempfile::Builder::new().prefix("orca_opt_").tempdir().map_err(|e| e.to_string())?;
    let log_path = folder.path().join("log.txt");
    let log = File::create(&log_path).map_err(|e| e.to_string())?;
    let mut command = Command::new(orca);
    // --no-check: the command line reports false prime tower conflicts; gcode.rs checks instead.
    command.args(["--debug", "1", "--no-check"]);
    if orient {
        command.args(["--orient", "1"]);
    }
    command
        .args(["--slice", &plate.to_string(), "--outputdir"])
        .arg(folder.path())
        .arg(file)
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window, and below-normal priority so the computer stays responsive.
        command.creation_flags(0x0800_0000 | 0x0000_4000);
    }
    let mut child = command.spawn().map_err(|e| format!("cannot start Orca: {e}"))?;
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        let stopped = cancel.load(Ordering::Relaxed);
        if stopped || start.elapsed() > SLICE_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(if stopped { "stopped" } else { "slicing took over 15 minutes" }.into());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let gcode = folder.path().join(format!("plate_{plate}.gcode"));
    let log = String::from_utf8_lossy(&std::fs::read(&log_path).unwrap_or_default()).into_owned();
    if !status.success() || !gcode.exists() {
        let reason = log.lines().rev().find(|l| l.contains("[error]")).or(log.lines().last());
        let reason = reason.map(|l| l.rsplit("]").next().unwrap_or(l).trim()).unwrap_or("");
        return Err(format!("Orca could not slice it ({status}) {reason}"));
    }
    Ok(Sliced { _folder: folder, gcode, log })
}

fn read_gcode(sliced: &Sliced) -> Result<(Metrics, crate::preview::Preview), String> {
    let text = std::fs::read(&sliced.gcode).map_err(|e| e.to_string())?;
    gcode::analyse(&String::from_utf8_lossy(&text))
}

/// Run jobs on a few threads, handing each result to `done` as it arrives.
fn parallel<J: Send, R: Send>(
    jobs: Vec<J>, threads: usize, cancel: &AtomicBool,
    work: impl Fn(&J) -> R + Sync, mut done: impl FnMut(J, R),
) -> Result<(), String> {
    let queue = Mutex::new(VecDeque::from(jobs));
    let (tx, rx) = channel();
    std::thread::scope(|scope| {
        for _ in 0..threads.max(1) {
            let (tx, queue, work) = (tx.clone(), &queue, &work);
            scope.spawn(move || {
                while !cancel.load(Ordering::Relaxed) {
                    let Some(job) = queue.lock().unwrap().pop_front() else { break };
                    let result = work(&job);
                    if tx.send((job, result)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        for (job, result) in rx {
            done(job, result);
        }
    });
    if cancel.load(Ordering::Relaxed) { Err("Stopped.".into()) } else { Ok(()) }
}

struct Variant {
    key: String,
    name: String,
    changes: Changes,
    /// Applied to `plates` only.
    support: Changes,
    turns: BTreeMap<u32, Vec<Rotation>>,
    plates: Vec<u32>,
}

struct Runner<'a> {
    project: &'a Project,
    orca: &'a Path,
    threads: usize,
    cancel: &'a AtomicBool,
    events: &'a Sender<Event>,
    folder: &'a Path,
    /// The quickest and the sturdiest way up for each plate.
    rotations: BTreeMap<u32, Vec<Rotation>>,
    sturdy: BTreeMap<u32, Vec<Rotation>>,
    /// Every rotation sliced so far.
    trials: Vec<Trial>,
    done: usize,
    total: usize,
}

impl<'a> Runner<'a> {
    fn new(
        project: &'a Project, orca: &'a Path, threads: usize, cancel: &'a AtomicBool, events: &'a Sender<Event>, folder: &'a Path,
    ) -> Self {
        Self {
            project, orca, threads, cancel, events, folder, rotations: BTreeMap::new(), sturdy: BTreeMap::new(),
            trials: Vec::new(), done: 0, total: 0,
        }
    }

    fn progress(&mut self, name: &str, plate: u32) {
        self.done += 1;
        let text = format!("{name} - plate {plate}");
        let _ = self.events.send(Event::Progress { done: self.done, total: self.total, text });
    }

    /// Slice and measure every variant.
    fn measure(&mut self, variants: &[Variant]) -> Result<Vec<Measured>, String> {
        let work = tempfile::Builder::new().prefix("orca_opt_").tempdir().map_err(|e| e.to_string())?;
        let mut jobs = Vec::new();
        for (slot, v) in variants.iter().enumerate() {
            let file = work.path().join(format!("v{slot}.3mf"));
            let turns: Vec<Rotation> = v.turns.values().flatten().cloned().collect();
            let support = if v.support.is_empty() { PlateChanges::new() } else {
                v.plates.iter().map(|p| (*p, v.support.clone())).collect()
            };
            self.project.slicing_copy(&file, &v.changes, &support, &turns)?;
            jobs.extend(v.plates.iter().map(|plate| (slot, *plate, file.clone(), format!("{}-{plate}", v.key))));
        }
        let mut measured = vec![Measured::default(); variants.len()];
        let (orca, cancel, folder) = (self.orca, self.cancel, self.folder);
        parallel(
            jobs, self.threads, cancel,
            |(_, plate, file, key)| {
                let (metrics, preview) = read_gcode(&slice(orca, file, *plate, false, cancel)?)?;
                // A missing preview is not worth failing the run for.
                let _ = preview.save(&store::preview_path(folder, key));
                Ok(metrics)
            },
            |(slot, plate, _, key), outcome: Outcome| {
                measured[slot].insert(plate, outcome, key);
                self.progress(&variants[slot].name, plate);
            },
        )?;
        Ok(measured)
    }

    /// Slice more ways to print each draft and add those without new problems.
    /// `wanted` has the number of a draft, how much fuller its support is, and whether it does
    /// without support filament.
    fn add_ways(
        &mut self, at: &Setup, drafts: &[Draft], ways: &mut [Vec<Way>], wanted: Vec<(usize, usize, bool)>, levels: &[Changes],
    ) -> Result<(), String> {
        let variants: Vec<Variant> = wanted
            .iter()
            .map(|(i, level, own)| {
                let d = &drafts[*i];
                let id = format!("{}-support{level}{}", d.id, if *own { "-own" } else { "" });
                let name = format!("{}, {}", d.name, if *own { "fewer swaps" } else { "more support" });
                at.variant(&id, &name, d.changes.clone(), extras(levels, *level, *own))
            })
            .collect();
        self.total = self.done + variants.len();
        let measured = self.measure(&variants)?;
        for ((i, level, own), m) in wanted.into_iter().zip(&measured) {
            ways[i].extend(way(at, m, level, own));
        }
        Ok(())
    }

    /// Choose how to print each draft: with more support where it would droop or stand shakily,
    /// and without support filament where the swaps are not worth it.
    fn settle(&mut self, at: &Setup, drafts: Vec<Draft>) -> Result<Vec<Choice>, String> {
        let rules = |d: &Draft| Rules { base: at.base, strict: d.strict, sturdy: d.sturdy };
        let mut ways: Vec<Vec<Way>> = drafts.iter().map(|d| way(at, &d.measured, 0, false).into_iter().collect()).collect();

        // Support is set on the parts, so a plate that shares them has to take it as it is.
        let alone = self.project.stands_alone(at.plate);
        let levels = if alone { support_levels(self.project) } else { vec![] };
        for level in 0..levels.len() {
            let lacking = |d: &Draft, ways: &[Way]| ways.iter().any(|w| w.level == level && rules(d).worth_supporting(w, ways));
            let wanted = drafts.iter().zip(&ways).enumerate().filter(|(_, (d, ways))| lacking(d, ways)).map(|(i, _)| (i, level + 1, false));
            let wanted = wanted.collect();
            self.add_ways(at, &drafts, &mut ways, wanted, &levels)?;
        }
        if alone {
            let swaps = |w: &&Way| w.metrics.swaps > 0 && w.metrics.special_g > w.metrics.misused_g + 0.01;
            let wanted = drafts.iter().zip(&ways).enumerate().filter(|(_, (d, _))| d.own_filament);
            let wanted = wanted.filter_map(|(i, (d, ways))| Some((i, rules(d).best(ways).filter(swaps)?.level, true))).collect();
            self.add_ways(at, &drafts, &mut ways, wanted, &levels)?;
        }

        let settled = drafts.into_iter().zip(&ways).filter_map(|(d, ways)| {
            let best = rules(&d).best(ways)?.clone();
            Some(suggestion(at, d, best, &levels))
        });
        Ok(settled.collect())
    }

    /// Slice many rotations of each plate, and keep the quickest and the sturdiest. `show` runs
    /// after each round. Returns the plates that could not be tested.
    fn find_rotations(
        &mut self, turning: Turning, base: &Measured, fix: &Changes, mut show: impl FnMut(&Self),
    ) -> Result<Vec<u32>, String> {
        let bases: BTreeMap<u32, &Metrics> =
            base.results.iter().filter_map(|(p, o)| Some((*p, o.as_ref().ok()?))).collect();
        let (tries, unknown) = self.candidates(turning, bases.keys().copied().collect())?;
        let slots = slots(turning);
        self.try_rotations(separate_sets(&tries, &slots), fix)?;
        self.keep_best(&bases);
        show(self);
        self.try_rotations(self.mixed_sets(&tries, &bases, slots.len()), fix)?;
        self.keep_best(&bases);
        show(self);
        // Someone who picked single axes does not want two at once.
        if turning == Turning::Both {
            self.try_rotations(self.spun_sets()?, fix)?;
            self.keep_best(&bases);
            show(self);
        }
        Ok(unknown)
    }

    /// The rotations worth slicing for every part of these plates, and the plates that failed.
    fn candidates(&mut self, turning: Turning, plates: Vec<u32>) -> Result<(BTreeMap<u32, Vec<Tries>>, Vec<u32>), String> {
        let (orca, cancel, project) = (self.orca, self.cancel, self.project);
        let work = tempfile::Builder::new().prefix("orca_opt_").tempdir().map_err(|e| e.to_string())?;
        let file = work.path().join("p.3mf");
        project.slicing_copy(&file, &vec![], &PlateChanges::new(), &[])?;
        let angle = project.number("support_threshold_angle").unwrap_or(0.0);
        let (mut tries, mut unknown) = (BTreeMap::new(), Vec::new());
        parallel(
            plates, self.threads, cancel,
            |plate| -> Result<Vec<Tries>, String> {
                let parts = project.parts(*plate)?;
                if let Turning::Around(axes) = turning {
                    return Ok(parts.iter().map(|part| one_at_a_time(part, axes, angle)).collect());
                }
                let sliced = slice(orca, &file, *plate, true, cancel)?;
                let directions = orient::read_directions(&sliced.log);
                let reported = directions.len() == parts.len();
                Ok(parts
                    .iter()
                    .enumerate()
                    .map(|(n, part)| {
                        let suggested = if reported { orient::rotate(part, directions[n]) } else { None };
                        Tries { name: part.name.clone(), turns: line_up(part, &orient::stances(part, angle), suggested) }
                    })
                    .collect())
            },
            |plate, result| {
                match result {
                    Ok(parts) => {
                        tries.insert(plate, parts);
                    }
                    Err(_) => unknown.push(plate),
                }
                self.progress("Looking for better rotations", plate);
            },
        )?;
        Ok((tries, unknown))
    }

    /// Parts rarely all stand well in the same attempt, so combine the best way up of each.
    fn mixed_sets(&self, tries: &BTreeMap<u32, Vec<Tries>>, bases: &BTreeMap<u32, &Metrics>, slots: usize) -> Vec<TurnSet> {
        let mut mixed: Vec<BTreeMap<u32, Vec<Rotation>>> = vec![BTreeMap::new(); 2];
        for (plate, parts) in tries.iter().filter(|(_, parts)| parts.len() > 1) {
            let done: Vec<&Trial> = self.trials.iter().filter(|t| t.plate == *plate).collect();
            let results: Vec<Vec<Hold>> = (0..slots)
                .map(|slot| {
                    let turns = plate_turns(parts, slot);
                    let same = done.iter().find(|t| t.choice.turns == turns);
                    same.and_then(|t| t.choice.results[plate].as_ref().ok()).map_or(vec![], |m| m.hold.clone())
                })
                .collect();
            for (i, sturdy) in [true, false].into_iter().enumerate() {
                let Some(turns) = mix(parts, &results, &bases[plate].hold, sturdy) else { continue };
                let planned = mixed.iter().any(|set| set.get(plate) == Some(&turns));
                if !planned && !done.iter().any(|t| t.choice.turns == turns) {
                    mixed[i].insert(*plate, turns);
                }
            }
        }
        mixed.into_iter().map(|turns| (Source::Mixed, turns)).collect()
    }

    /// The best rotations so far, turned further around Z.
    fn spun_sets(&self) -> Result<Vec<TurnSet>, String> {
        let mut sets = vec![(Source::AroundZ, BTreeMap::new()); Z_TURNS.len() * 2];
        for (plate, sturdy) in &self.sturdy {
            let parts = self.project.parts(*plate)?;
            let quick = Some(&self.rotations[plate]).filter(|quick| *quick != sturdy);
            for (i, best) in [Some(sturdy), quick].into_iter().enumerate() {
                let Some(best) = best else { continue };
                for (j, degrees) in Z_TURNS.into_iter().enumerate() {
                    let part = |item: usize| parts.iter().find(|p| p.item == item);
                    let turns = best.iter().filter_map(|r| Some(orient::spin(part(r.item)?, r, degrees))).collect();
                    sets[i * Z_TURNS.len() + j].1.insert(*plate, turns);
                }
            }
        }
        Ok(sets)
    }

    /// From everything tried so far, the quickest and the sturdiest rotation of each plate.
    fn keep_best(&mut self, bases: &BTreeMap<u32, &Metrics>) {
        for (plate, base) in bases {
            let tried: Vec<(&Metrics, &Vec<Rotation>)> = self
                .trials
                .iter()
                .filter(|t| t.plate == *plate)
                .filter_map(|t| Some((t.choice.results[plate].as_ref().ok()?, &t.choice.turns)))
                .collect();
            // Both or neither, so that every option knows which plates can be turned.
            if let Some((quick, sturdy)) = best_rotations(&tried, base) {
                self.rotations.insert(*plate, quick);
                self.sturdy.insert(*plate, sturdy);
            }
        }
    }

    /// Slice sets of rotations and add them to the trials, with their previews. Compared with
    /// full support, so that a rotation does not look good because it droops.
    fn try_rotations(&mut self, sets: Vec<TurnSet>, fix: &Changes) -> Result<(), String> {
        let levels = support_levels(self.project);
        let first = self.trials.len();
        let mut variants = Vec::new();
        let mut sources = Vec::new();
        // Every set left gives at least one trial, so the numbers never repeat.
        for (n, (source, turns)) in sets.into_iter().filter(|s| !s.1.is_empty()).enumerate() {
            let (alone, shared): (Vec<u32>, Vec<u32>) = turns.keys().partition(|p| self.project.stands_alone(**p));
            for (part, plates, level) in [("a", alone, levels.len()), ("b", shared, 0)] {
                if !plates.is_empty() {
                    sources.push(source);
                    variants.push(Variant {
                        key: format!("rotation{}{part}", first + n), name: source.label(), changes: fix.clone(),
                        support: extras(&levels, level, false), turns: turns.clone(), plates,
                    });
                }
            }
        }
        self.total = self.done + variants.iter().map(|v| v.plates.len()).sum::<usize>();
        let measured = self.measure(&variants)?;
        for ((source, variant), measured) in sources.into_iter().zip(&variants).zip(&measured) {
            self.trials.extend(trials(source, variant, measured));
        }
        Ok(())
    }
}

/// Rotations for some plates, sliced together.
type TurnSet = (Source, BTreeMap<u32, Vec<Rotation>>);

/// Where each way up in `Tries::turns` comes from, in that order.
fn slots(turning: Turning) -> Vec<Source> {
    if let Turning::Around(axes) = turning {
        return axes.list().into_iter().flat_map(|axis| [Source::Around(axis); AXIS_TURNS]).collect();
    }
    let found = [Source::Flat].into_iter().chain(STEPS.map(Source::Step));
    found.flat_map(|s| [s; PER_SOURCE]).chain([Source::Slicer]).collect()
}

/// Slices expected per plate, for the progress bar until the real number is known.
fn expected(turning: Turning) -> usize {
    let spun = if turning == Turning::Both { Z_TURNS.len() * 2 } else { 0 };
    REPEATS + 1 + slots(turning).len() + spun
}

/// A part turned all the way round each axis on its own, in the order of `slots`.
fn one_at_a_time(part: &Part, axes: Axes, overhang: f64) -> Tries {
    let turns = axes.list().into_iter().flat_map(|axis| orient::around(part, axis, overhang)).collect();
    Tries { name: part.name.clone(), turns }
}

/// A part's ways up in the order of `slots`, so those of several parts can be tried together.
/// A source with too few repeats its last one, or leaves the part as it is.
fn line_up(part: &Part, found: &[(Source, Vec<(orient::Vec3, f64)>)], suggested: Option<Rotation>) -> Vec<(Option<Rotation>, f64)> {
    let mut turns = Vec::new();
    for source in [Source::Flat].into_iter().chain(STEPS.map(Source::Step)) {
        let ups = found.iter().find(|f| f.0 == source).map_or(&[][..], |f| &f.1);
        let mut list: Vec<_> = ups.iter().map(|(up, cost)| (orient::rotate(part, *up), *cost)).collect();
        list.resize(PER_SOURCE, list.last().cloned().unwrap_or((None, 1.0)));
        turns.extend(list);
    }
    turns.push((suggested, 1.0));
    turns
}

/// What a plate looks like when each of its parts is turned to its own way up in this slot.
fn plate_turns(parts: &[Tries], slot: usize) -> Vec<Rotation> {
    parts.iter().filter_map(|p| p.turns[slot].0.clone()).collect()
}

/// One set for each slot, without plates that stay as they are or were in an earlier set.
fn separate_sets(tries: &BTreeMap<u32, Vec<Tries>>, slots: &[Source]) -> Vec<TurnSet> {
    let mut seen: Vec<(u32, Vec<Rotation>)> = Vec::new();
    let mut sets = Vec::new();
    for (slot, source) in slots.iter().copied().enumerate() {
        let mut set = BTreeMap::new();
        for (plate, parts) in tries {
            let entry = (*plate, plate_turns(parts, slot));
            if !entry.1.is_empty() && !seen.contains(&entry) {
                set.insert(*plate, entry.1.clone());
                seen.push(entry);
            }
        }
        sets.push((source, set));
    }
    sets
}

/// One trial for each plate of a variant.
fn trials(source: Source, variant: &Variant, measured: &Measured) -> Vec<Trial> {
    measured
        .results
        .iter()
        .map(|(plate, outcome)| {
            let mut own = Measured::default();
            own.insert(*plate, outcome.clone(), measured.previews[plate].clone());
            let turns = variant.turns[plate].clone();
            let support = if variant.support.is_empty() { PlateChanges::new() } else { [(*plate, variant.support.clone())].into() };
            let choice = Choice {
                changes: variant.changes.clone(), rotate: vec![*plate], support, sturdy: true, turns: turns.clone(),
                ..own.choice(&measured.previews[plate], &describe(&turns))
            };
            Trial { plate: *plate, source, choice }
        })
        .collect()
}

/// A short name for how a plate is turned. Several parts each have their own angles.
fn describe(turns: &[Rotation]) -> String {
    match turns {
        [one] => angles(one),
        many => format!("{} parts turned", many.len()),
    }
}

/// How far to turn a part in Orca to get this rotation: first around X, then Y, then Z.
pub fn angles(rotation: &Rotation) -> String {
    let [x, y, z] = rotation.angles.map(|a| a.round().rem_euclid(360.0));
    format!("X {x}\u{b0} Y {y}\u{b0} Z {z}\u{b0}")
}

/// Where a rotation comes among those tried: how well it stands, then what it costs. Lower is
/// better. None if it has a problem the plate does not have now, or stands too loosely to suggest.
fn rank(m: &Metrics, base: &Metrics) -> Option<(usize, f64)> {
    if !safe(m, base) || more_air(m, base) {
        return None;
    }
    let least = [STURDY * MARGIN, STURDY, SHAKY];
    let level = least.iter().position(|least| m.hold.iter().all(|h| h.score >= *least))?;
    // After everything with a foot of its own: how well supports hold is a guess.
    let level = if footless(m) { least.len() } else { level };
    Some((level, risky_score(m, base, 1.0)))
}

/// The quickest rotation that is not too shaky, and the best sturdy one. None if nothing tried is
/// at least as good as the plate is now.
fn best_rotations(tried: &[(&Metrics, &Vec<Rotation>)], base: &Metrics) -> Option<(Vec<Rotation>, Vec<Rotation>)> {
    let best = |keep: &dyn Fn(&Metrics) -> bool, caution: f64| {
        tried
            .iter()
            .filter(|(m, _)| safe(m, base) && !more_air(m, base) && keep(m))
            .min_by(|x, y| {
                let cost = |m| risky_score(m, base, caution);
                footless(x.0).cmp(&footless(y.0)).then(cost(x.0).total_cmp(&cost(y.0)))
            })
            .map(|t| t.1.clone())
    };
    let quick = best(&|m| firm_enough(&m.hold, false), DARING)
        .or_else(|| best(&|m| as_firm_as(&m.hold, &base.hold), DARING))?;
    let ranked = tried.iter().filter_map(|(m, turns)| Some((rank(m, base)?, *turns)));
    let sturdy = ranked.min_by(|a, b| a.0.0.cmp(&b.0.0).then(a.0.1.total_cmp(&b.0.1)));
    let sturdy = sturdy.map_or(quick.clone(), |s| s.1.clone());
    Some((quick, sturdy))
}

/// The ways up tried for one part, each with its estimated cost.
struct Tries {
    name: String,
    turns: Vec<(Option<Rotation>, f64)>,
}

/// For each part the best way up seen so far, given how firmly it stood in every attempt.
fn mix(parts: &[Tries], results: &[Vec<Hold>], now: &[Hold], sturdy: bool) -> Option<Vec<Rotation>> {
    // The slicer reports parts by name, so two of the same name cannot be told apart.
    let unique = |name: &str| parts.iter().filter(|p| p.name == name).count() == 1;
    let least = if sturdy { STURDY * MARGIN } else { SHAKY * MARGIN };
    let mut picked = Vec::new();
    for part in parts {
        if !unique(&part.name) {
            return None;
        }
        // Its score, how much its cost counts because of how it stands, and whether it has no foot.
        let score = |list: &[Hold]| {
            let h = list.iter().find(|h| h.name() == part.name)?;
            Some((h.score, 1.0 + shakiness(std::slice::from_ref(h)) * if sturdy { 1.0 } else { DARING }, h.on_supports()))
        };
        let stay = score(now).map(|(s, more, footless)| (&None, more, s, footless));
        let turned = part.turns.iter().zip(results).filter_map(|((turn, cost), r)| {
            let (s, more, footless) = score(r)?;
            Some((turn, *cost * more, s, footless))
        });
        let all: Vec<(&Option<Rotation>, f64, f64, bool)> = stay.into_iter().chain(turned).collect();
        let cheapest = all.iter().filter(|t| t.2 >= least).min_by(|a, b| a.3.cmp(&b.3).then(a.1.total_cmp(&b.1)));
        let (turn, ..) = cheapest.or_else(|| all.iter().max_by(|a, b| a.2.total_cmp(&b.2)))?;
        picked.extend((*turn).clone());
    }
    (!picked.is_empty()).then_some(picked)
}

/// The settings for one plate's supports.
fn extras(levels: &[Changes], level: usize, own: bool) -> Changes {
    let mut changes = if level > 0 { levels[level - 1].clone() } else { vec![] };
    if own {
        changes.extend(own_filament());
    }
    changes
}

/// Nothing wrong that is not wrong already, and never a collision.
fn safe(new: &Metrics, base: &Metrics) -> bool {
    !new.warnings.contains(&Warning::Collision) && new_warnings(new, base).is_empty()
}

/// How a measured variant prints a plate, unless it failed or has a new problem.
fn way(at: &Setup, measured: &Measured, level: usize, own: bool) -> Option<Way> {
    let metrics = measured.results.get(&at.plate)?.as_ref().ok()?.clone();
    safe(&metrics, at.base).then(|| Way { level, own, metrics, preview: measured.previews[&at.plate].clone() })
}

/// The option that prints a draft in the way that was picked for it.
fn suggestion(at: &Setup, draft: Draft, way: Way, levels: &[Changes]) -> Choice {
    let mut measured = Measured::default();
    measured.insert(at.plate, Ok(way.metrics), way.preview);
    let mut support = PlateChanges::new();
    if way.own || way.level > 0 {
        support.insert(at.plate, extras(levels, way.level, way.own));
    }
    Choice {
        tweaks: draft.tweaks, support, own_filament: if way.own { vec![at.plate] } else { vec![] }, suggested: true,
        ..at.choice(measured, &draft.id, &draft.name, draft.changes)
    }
}

/// Without options that change nothing, or do the same as the one before.
fn distinct(suggestions: Vec<Choice>) -> Vec<Choice> {
    let mut kept: Vec<Choice> = Vec::new();
    for c in suggestions {
        let nothing = c.changes.is_empty() && c.support.is_empty() && c.turns.is_empty();
        if !nothing && !kept.last().is_some_and(|k| k.changes == c.changes && k.support == c.support) {
            kept.push(c);
        }
    }
    kept
}

/// A lagging prime tower can crash the print, so everything the app makes turns that option off.
fn tower_fix(project: &Project) -> Changes {
    match project.setting("wipe_tower_no_sparse_layers") {
        Some("1") => vec![("wipe_tower_no_sparse_layers".into(), "0".into())],
        _ => vec![],
    }
}

/// What every slice but those of the current settings has: a safe tower, and what the user picked.
fn always(project: &Project, preset: &Preset) -> Result<Changes, String> {
    let mut changes = tower_fix(project);
    changes.extend(preset.changes(project)?);
    Ok(changes)
}

/// Slice the project in `run` as it is, then in many rotations, and keep its report up to date.
/// The options come later, from `make_options`, for the rotations the user picks.
fn try_plates(
    run: &mut Run, turning: Turning, project: &Project, orca: &Path, threads: usize, cancel: &AtomicBool, events: &Sender<Event>,
) -> Result<(), String> {
    let plates = run.info.plates.clone();
    let folder = run.folder.clone();
    let preset = run.info.report.preset;
    let fix = always(project, &preset)?;
    let mut runner = Runner::new(project, orca, threads, cancel, events, &folder);
    runner.total = plates.len() * expected(turning);
    let _ = events.send(Event::Progress { done: 0, total: runner.total, text: "Current settings".into() });

    let repeats: Vec<Variant> = (0..REPEATS)
        .map(|i| Variant {
            key: format!("{BASE}{i}"), name: "Current settings".into(), changes: vec![], support: vec![],
            turns: BTreeMap::new(), plates: plates.clone(),
        })
        .collect();
    let (first, spread, noise) = typical(&runner.measure(&repeats)?);
    let report = &mut run.info.report;
    (report.spread, report.noise) = (spread, noise);
    let mut base = Measured::default();
    for (plate, outcome) in first.results {
        match outcome {
            Ok(m) => base.insert(plate, Ok(m), first.previews[&plate].clone()),
            Err(e) => report.skipped.push((plate, e)),
        }
    }
    if base.results.is_empty() {
        let reason = report.skipped.first().map(|s| s.1.clone()).unwrap_or_default();
        return Err(format!("None of the plates could be sliced: {reason}"));
    }
    report.choices = vec![base.clone().choice(BASE, "Current settings")];
    report.tower_fix = !tower_fix(project).is_empty();
    report.preset_notes = preset.notes(project);
    let _ = events.send(Event::Update(Box::new(run.clone())));

    let unknown = runner.find_rotations(turning, &base, &fix, |r| {
        let report = &mut run.info.report;
        (report.rotations, report.sturdy_rotations) = (r.rotations.clone(), r.sturdy.clone());
        report.trials = r.trials.clone();
        let _ = events.send(Event::Update(Box::new(run.clone())));
    })?;
    run.info.report.no_rotation = unknown;
    Ok(())
}

/// Careful, Balanced and Aggressive for one plate in one rotation. Every setting is tested in
/// that rotation, because what helps in one can be useless in another.
fn make_options(runner: &mut Runner, report: &Report, plate: u32, rotation: &str) -> Result<Options, String> {
    let (base, start, seen) = starting_point(report, plate, rotation)?;
    let (project, preset) = (runner.project, report.preset);
    let fix = always(project, &preset)?;
    let with_fix = |changes: &Changes| fix.iter().chain(changes).cloned().collect::<Changes>();
    let turns = if start.turns.is_empty() { BTreeMap::new() } else { [(plate, start.turns.clone())].into() };
    let at = Setup { plate, base, turns, key: options_key(plate, rotation) };
    let noise = report.spread.get(&plate).copied().unwrap_or(report.noise);

    // 1. The rotation with the project's own settings, and each setting on its own.
    let levers = open_levers(project, &preset, seen);
    let mut variants = vec![at.variant("start", "Your own settings", fix.clone(), vec![])];
    for (i, l) in levers.iter().enumerate() {
        variants.push(at.variant(&format!("lever{i}"), &l.tweak.name, with_fix(&l.changes), vec![]));
    }
    // The combinations come after, and a few more for support.
    runner.total = runner.done + variants.len() + 6;
    let mut measured = runner.measure(&variants)?;
    let singles = measured.split_off(1);
    let own = measured.remove(0);
    let total = totals(&own.results).map_err(|e| format!("This rotation could not be sliced with your own settings, {e}"))?;
    let mut choices = Vec::new();
    for (i, (l, m)) in levers.iter().zip(&singles).enumerate() {
        choices.push(Choice {
            tweaks: vec![l.tweak.clone()],
            ..at.choice(m.clone(), &format!("lever{i}"), &l.tweak.name, with_fix(&l.changes))
        });
    }

    // 2. Combinations of the settings that helped.
    let tested: Vec<(Lever, PlateResults)> = levers.into_iter().zip(singles.into_iter().map(|m| m.results)).collect();
    let plans = plans(&tested, &own.results, &total, noise);
    let variants: Vec<Variant> = plans
        .iter()
        .map(|(title, l)| at.variant(&title.to_lowercase(), title, with_fix(&l.iter().flat_map(|l| l.changes.clone()).collect()), vec![]))
        .collect();
    runner.total = runner.done + variants.len();
    let combined = runner.measure(&variants)?;

    // 3. More support or no support filament, where that is better.
    let mut drafts = vec![Draft {
        id: "plain".into(), name: plain_name(&at.turns, &fix, &preset).into(), tweaks: vec![],
        changes: fix.clone(), strict: false, sturdy: true, own_filament: false, measured: own,
    }];
    for (((title, levers), variant), measured) in plans.into_iter().zip(variants).zip(combined) {
        drafts.push(Draft {
            id: title.to_lowercase(), name: title.into(), tweaks: levers.into_iter().map(|l| l.tweak).collect(),
            changes: variant.changes, strict: title == "Careful", own_filament: title != "Careful" && may_drop_support_filament(project, &preset),
            sturdy: title != "Aggressive", measured,
        });
    }
    choices.extend(distinct(runner.settle(&at, drafts)?));
    Ok(Options { plate, rotation: rotation.into(), choices })
}

/// What the option without any setting changed is called.
fn plain_name(turns: &BTreeMap<u32, Vec<Rotation>>, fix: &Changes, preset: &Preset) -> &'static str {
    match (turns.is_empty(), preset.is_empty(), fix.is_empty()) {
        (false, _, _) => "Rotate only",
        (true, false, _) => "Presets only",
        (true, true, false) => "Safe tower only",
        (true, true, true) => "More support",
    }
}

/// Which settings each option combines. `own` is the rotation with the project's own settings.
fn plans(tested: &[(Lever, PlateResults)], own: &PlateResults, total: &Metrics, noise: f64) -> Vec<(&'static str, Vec<Lever>)> {
    let names = |list: &[Lever]| list.iter().map(|l| l.tweak.name.clone()).collect::<Vec<_>>();
    let mut plans: Vec<(&str, Vec<Lever>)> = Vec::new();
    for (title, limit) in [("Careful", Risk::Low), ("Balanced", Risk::Medium), ("Aggressive", Risk::High)] {
        let chosen = choose(tested, own, limit, noise);
        // Even without a setting worth changing, Careful can fix what droops, and Balanced can
        // drop the support filament.
        let useful = match limit {
            Risk::Low => !chosen.is_empty() || total.droops() || total.loose().is_some(),
            Risk::Medium => !chosen.is_empty() || total.swaps > 0,
            Risk::High => !chosen.is_empty(),
        };
        let repeated = plans.iter().any(|p| p.0 != "Careful" && names(&p.1) == names(&chosen));
        if useful && !repeated {
            plans.push((title, chosen));
        }
    }
    plans
}

/// A small picture for the list of runs.
fn save_thumbnail(run: &Run) {
    let report = &run.info.report;
    let best = report.choices.iter().rev().find(|c| c.suggested).or(report.base());
    let Some(key) = best.and_then(|c| c.previews.values().next()) else { return };
    let Some(preview) = store::load_preview(&run.folder, key) else { return };
    let pixels = crate::preview::render(&preview, Default::default(), Default::default(), 160, 120);
    if let Some(image) = image::RgbaImage::from_raw(160, 120, pixels) {
        let _ = image.save(run.thumbnail());
    }
}

#[allow(clippy::too_many_arguments)]
fn run_trials(
    file: &Path, plates: Vec<u32>, turning: Turning, preset: Preset, orca: &Path, threads: usize, cancel: &AtomicBool, events: &Sender<Event>,
) -> Result<String, String> {
    let folder = store::new_folder()?;
    let mut run = Run {
        folder: folder.clone(),
        info: Info {
            project: file.to_path_buf(),
            created: chrono::Local::now().format("%b %-d, %Y  %H:%M").to_string(),
            plates,
            report: Report { turning: Some(turning), preset, ..Report::default() },
        },
    };
    let mut attempt = || {
        // Work on a copy, so the run can be repeated even if the original changes later.
        std::fs::copy(file, run.project_copy()).map_err(|e| format!("Cannot copy the project: {e}"))?;
        let project = Project::load(&run.project_copy())?;
        try_plates(&mut run, turning, &project, orca, threads, cancel, events)?;
        save_thumbnail(&run);
        run.save().map_err(|e| format!("Cannot store this run: {e}"))?;
        let _ = events.send(Event::Update(Box::new(run.clone())));
        Ok(match run.info.report.rotations.is_empty() {
            false => String::new(),
            true => "Finished. No rotation tried is as safe as how the parts stand now. You can still make options without turning them.".into(),
        })
    };
    let result = attempt();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&folder);
    }
    result
}

/// Make the options for one rotation and add them to the stored run. If that fails, the run stays
/// as it was.
fn run_options(
    mut run: Run, plate: u32, rotation: &str, orca: &Path, threads: usize, cancel: &AtomicBool, events: &Sender<Event>,
) -> Result<String, String> {
    if run.info.report.options(plate, rotation).is_some() {
        return Ok(String::new());
    }
    let folder = run.folder.clone();
    let mut attempt = || {
        let project = Project::load(&run.project_copy())?;
        let mut runner = Runner::new(&project, orca, threads, cancel, events, &folder);
        let options = make_options(&mut runner, &run.info.report, plate, rotation)?;
        run.info.report.options.push(options);
        run.save().map_err(|e| format!("Cannot store these options: {e}"))?;
        let _ = events.send(Event::Update(Box::new(run.clone())));
        Ok(String::new())
    };
    let result = attempt();
    if result.is_err() {
        store::remove_previews(&folder, &format!("{}-", options_key(plate, rotation)));
    }
    result
}

/// Slice a stored choice again and save the G-code. Unsafe results are not saved.
fn run_export(
    run: &Run, choice: &Choice, plates: &[u32], target: &Path, orca: &Path, threads: usize,
    cancel: &AtomicBool, events: &Sender<Event>,
) -> Result<String, String> {
    let project = Project::load(&run.project_copy())?;
    let work = tempfile::Builder::new().prefix("orca_opt_").tempdir().map_err(|e| e.to_string())?;
    let file = work.path().join("p.3mf");
    project.slicing_copy(&file, &choice.changes, &choice.support, &run.info.report.placements(choice))?;
    let total = plates.len();
    let _ = events.send(Event::Progress { done: 0, total, text: format!("Slicing {}", choice.name) });
    let (mut saved, mut saved_plates, mut problems, mut over_air, mut loose, mut done) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), 0);
    let label = choice.name.to_lowercase().replace(|c: char| !c.is_alphanumeric(), "-");
    parallel(
        plates.to_vec(), threads, cancel,
        |plate| -> Result<(String, Option<String>, Option<String>), String> {
            let sliced = slice(orca, &file, *plate, false, cancel)?;
            let (metrics, _) = read_gcode(&sliced)?;
            if !metrics.warnings.is_empty() {
                let list: Vec<_> = metrics.warnings.iter().map(|w| w.text()).collect();
                return Err(format!("not saved because of: {}", list.join(", ")));
            }
            let stem = format!("{}-plate{plate}-{}", run.name(), label.trim_matches('-'));
            let path = (1..)
                .map(|n| target.join(if n == 1 { format!("{stem}.gcode") } else { format!("{stem}-{n}.gcode") }))
                .find(|p| !p.exists())
                .unwrap();
            std::fs::copy(&sliced.gcode, &path).map_err(|e| format!("cannot save the G-code: {e}"))?;
            let droops = metrics.droops().then(|| format!("plate {plate} ({:.0} mm\u{b2})", metrics.over_air()));
            let shaky = metrics.loose().or(metrics.on_supports().next());
            let loose = shaky.map(|_| format!("plate {plate}"));
            Ok((path.file_name().unwrap_or_default().to_string_lossy().into_owned(), droops, loose))
        },
        |plate, result| {
            done += 1;
            let _ = events.send(Event::Progress { done, total, text: format!("{} - plate {plate}", choice.name) });
            match result {
                Ok((name, droops, l)) => {
                    saved.push(name);
                    saved_plates.push(plate);
                    loose.extend(l);
                    over_air.extend(droops);
                }
                Err(e) => problems.push(format!("Plate {plate}: {e}")),
            }
        },
    )?;
    let mut note = if over_air.is_empty() { String::new() } else {
        format!(" Some of it prints over air and may droop: {}.", over_air.join(", "))
    };
    if !loose.is_empty() {
        note += &format!(" Parts may come loose on {}.", loose.join(", "));
    }
    if project.has_scripts() {
        note += " The project's post-processing scripts were not run.";
    }
    for text in run.info.report.preset_notes.iter().filter(|_| choice.id != BASE).cloned().chain(bottom_notes(&choice.changes, &choice.support, &project, &saved_plates)) {
        note += &format!(" {text}");
    }
    export_message(&saved, problems, &note, target)
}

/// What to say after an export. The files that were saved keep their warnings if another plate failed.
fn export_message(saved: &[String], mut problems: Vec<String>, note: &str, target: &Path) -> Result<String, String> {
    let done = format!("Saved {} in {}.{note} Check it in Orca's preview before printing.", saved.join(", "), target.display());
    if problems.is_empty() {
        return Ok(done);
    }
    if !saved.is_empty() {
        problems.push(done);
    }
    Err(problems.join("\n"))
}

fn in_background(events: Sender<Event>, work: impl FnOnce(&Sender<Event>) -> Result<String, String> + Send + 'static) {
    std::thread::spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&events)))
            .unwrap_or_else(|_| Err("Stopped because of an internal error.".into()));
        let _ = events.send(Event::Finished(result));
    });
}

/// Slice the plates as they are, then turned and with the preset.
#[allow(clippy::too_many_arguments)]
pub fn start(
    file: PathBuf, plates: Vec<u32>, turning: Turning, preset: Preset, orca: PathBuf, threads: usize, cancel: Arc<AtomicBool>,
    events: Sender<Event>,
) {
    in_background(events, move |e| run_trials(&file, plates, turning, preset, &orca, threads, &cancel, e));
}

/// Make Careful, Balanced and Aggressive for one rotation of a plate in a stored run.
#[allow(clippy::too_many_arguments)]
pub fn options(
    run: Run, plate: u32, rotation: String, orca: PathBuf, threads: usize, cancel: Arc<AtomicBool>, events: Sender<Event>,
) {
    in_background(events, move |e| run_options(run, plate, &rotation, &orca, threads, &cancel, e));
}

#[allow(clippy::too_many_arguments)]
pub fn export(
    run: Run, choice: Choice, plates: Vec<u32>, target: PathBuf, orca: PathBuf, threads: usize,
    cancel: Arc<AtomicBool>, events: Sender<Event>,
) {
    in_background(events, move |e| run_export(&run, &choice, &plates, &target, &orca, threads, &cancel, e));
}

pub fn default_threads() -> usize {
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    // Each slice is itself multi-threaded, so a few at once already keep the processor busy.
    (cores / 5).clamp(1, 3)
}

/// Look for an installed slicer in the usual places.
pub fn find_orca() -> Option<PathBuf> {
    let mut places: Vec<PathBuf> = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(root) = std::env::var_os(var).map(PathBuf::from) {
            for root in [root.clone(), root.join("Programs")] {
                places.push(root.join("Snapmaker_Orca/snapmaker-orca.exe"));
                places.push(root.join("OrcaSlicer/orca-slicer.exe"));
            }
        }
    }
    places.extend(
        [
            "/Applications/Snapmaker_Orca.app/Contents/MacOS/Snapmaker_Orca",
            "/Applications/Snapmaker Orca.app/Contents/MacOS/Snapmaker_Orca",
            "/Applications/OrcaSlicer.app/Contents/MacOS/OrcaSlicer",
            "/usr/bin/snapmaker-orca",
            "/usr/bin/orca-slicer",
            "/usr/local/bin/orca-slicer",
        ]
        .map(PathBuf::from),
    );
    places.into_iter().find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orient::Axis;

    fn rotation(transform: &str) -> Rotation {
        Rotation { item: 0, transform: transform.into(), angles: [0.0; 3] }
    }

    fn measured(name: &str, seconds: f64) -> Measured {
        let mut m = Measured::default();
        m.insert(1, Ok(Metrics { seconds, ..Default::default() }), name.into());
        m
    }

    #[test]
    fn typical_result_is_the_middle_one() {
        let (m, spread, noise) = typical(&[measured("a", 110.0), measured("b", 100.0), measured("c", 101.0)]);
        assert_eq!(m.previews[&1], "c");
        assert!((noise - 9.0 / 101.0).abs() < 1e-9 && spread[&1] == noise);
    }

    #[test]
    fn gains_within_the_noise_are_ignored() {
        let base = measured("base", 100.0).results;
        let tweak = Tweak { name: "x".into(), note: String::new(), risk: Risk::Low };
        let tested = [(Lever { group: "x", tweak, changes: vec![] }, measured("x", 96.0).results)];
        assert_eq!(choose(&tested, &base, Risk::Low, 0.0).len(), 1);
        assert_eq!(choose(&tested, &base, Risk::Low, 0.05).len(), 0);
    }

    fn way(level: usize, seconds: f64, area: f64) -> Way {
        let air = Some(Air { area, ..Default::default() });
        Way { level, own: false, metrics: Metrics { seconds, air, ..Default::default() }, preview: String::new() }
    }

    fn picked(ways: &[Way], base_air: f64, strict: bool) -> f64 {
        let base = way(0, 100.0, base_air).metrics;
        Rules { base: &base, strict, sturdy: false }.best(ways).unwrap().metrics.seconds
    }

    #[test]
    fn a_way_that_droops_loses_to_one_with_support() {
        let ways = [way(0, 40.0, 50.0), way(1, 60.0, 0.0), way(2, 70.0, 0.0)];
        assert_eq!(picked(&ways, 0.0, false), 60.0);
        // Just under and at the smallest area that counts.
        assert_eq!(picked(&[way(0, 40.0, MIN_AREA - 0.01), way(1, 60.0, 0.0)], 0.0, false), 40.0);
        assert_eq!(picked(&[way(0, 40.0, MIN_AREA), way(1, 60.0, 0.0)], 0.0, false), 60.0);
    }

    #[test]
    fn only_strict_options_fix_what_already_droops() {
        let ways = [way(0, 90.0, 50.0), way(1, 150.0, 0.0)];
        assert_eq!(picked(&ways, 50.0, false), 90.0);
        assert_eq!(picked(&ways, 50.0, true), 150.0);
        // When nothing helps, the least drooping way is kept.
        assert_eq!(picked(&[way(0, 90.0, 50.0), way(1, 95.0, 20.0)], 50.0, true), 95.0);
    }

    #[test]
    fn support_is_only_tried_where_it_can_help() {
        let base = way(0, 100.0, 0.0).metrics;
        let (fine, fast, slow) = (way(0, 100.0, 0.0), way(0, 40.0, 50.0), way(0, 120.0, 50.0));
        let rules = Rules { base: &base, strict: false, sturdy: false };
        assert!(rules.worth_supporting(&fast, &[fine.clone(), fast.clone()]));
        assert!(!rules.worth_supporting(&slow, &[fine.clone(), slow.clone()]));
        assert!(!rules.worth_supporting(&fine, &[fine.clone()]));
    }

    fn held(way: Way, score: f64) -> Way {
        let hold = vec![Hold { part: "helmet".into(), score, foot: 50.0, ..Default::default() }];
        Way { metrics: Metrics { hold, ..way.metrics }, ..way }
    }

    #[test]
    fn speed_is_weighed_against_stability() {
        let base = held(way(0, 100.0, 0.0), 1.4).metrics;
        let sturdy = held(way(0, 80.0, 0.0), 1.2);
        let middling = held(way(0, 65.0, 0.0), 0.6);
        let loose = held(way(0, 30.0, 0.0), 0.25); // like the print that failed
        let ways = [sturdy.clone(), middling, loose.clone()];
        let pick = |sturdy| Rules { base: &base, strict: false, sturdy }.best(&ways).unwrap().metrics.seconds;
        assert_eq!((pick(true), pick(false)), (80.0, 65.0));
        // Current settings that are as bad are no excuse.
        let failed = loose.metrics.clone();
        let rules = Rules { base: &failed, strict: false, sturdy: false };
        assert_eq!(rules.best(&ways).unwrap().metrics.seconds, 65.0);
        // The user may pick a rotation that is shaky whatever is done. Then the cheapest way that is
        // held up is used, not one that droops.
        let slower = held(way(0, 50.0, 0.0), 0.25);
        let droops = held(way(0, 10.0, MIN_AREA), 0.25);
        let rules = Rules { base: &base, strict: false, sturdy: true };
        assert_eq!(rules.best(&[droops, slower, loose]).unwrap().metrics.seconds, 30.0);
        assert!(rules.best(&[]).is_none());
    }

    #[test]
    fn the_best_way_up_of_each_part_is_combined() {
        let turn = |t: &str| Some(rotation(t));
        let part = |name: &str, costs: [f64; 2]| Tries {
            name: name.into(), turns: vec![(turn(&format!("{name}0")), costs[0]), (turn(&format!("{name}1")), costs[1])],
        };
        let hold = |a, b| [("a", a), ("b", b)].map(|(n, score)| Hold { part: format!("{n} id:1 copy 0"), score, ..Default::default() }).to_vec();
        let parts = [part("a", [0.5, 0.8]), part("b", [0.6, 0.7])];
        let results = [hold(0.6, 3.0), hold(2.0, 0.2)]; // one loose part in either attempt
        let names = |sturdy, now: &[Hold]| {
            mix(&parts, &results, now, sturdy).map(|l| l.into_iter().map(|r| r.transform).collect::<Vec<_>>())
        };
        assert_eq!(names(true, &hold(0.1, 0.1)).unwrap(), ["a1", "b0"]);
        assert_eq!(names(false, &hold(0.1, 0.1)).unwrap(), ["a0", "b0"]);
        let twins = [part("a", [0.5, 0.8]), part("a", [0.5, 0.8])];
        assert!(mix(&twins, &results, &[], true).is_none());
    }

    #[test]
    fn support_filament_is_dropped_only_for_a_real_gain() {
        let base = way(0, 100.0, 0.0).metrics;
        let rules = Rules { base: &base, strict: false, sturdy: false };
        let own = |seconds| Way { own: true, ..way(0, seconds, 0.0) };
        assert!(!rules.best(&[way(0, 100.0, 0.0), own(95.0)]).unwrap().own);
        assert!(rules.best(&[way(0, 100.0, 0.0), own(80.0)]).unwrap().own);
    }

    #[test]
    fn swaps_count_even_at_the_same_time_and_material() {
        let m = |swaps| Metrics { seconds: 100.0, support_g: 1.0, swaps, ..Default::default() };
        assert!(score(&m(10), &m(100)) < score(&m(100), &m(100)));
        assert!((score(&m(100), &m(100)) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn careful_uses_the_sturdy_rotation() {
        let turn = |t: &str| vec![rotation(t)];
        let report = Report {
            rotations: [(1, turn("quick")), (2, turn("both"))].into(), sturdy_rotations: [(1, turn("sturdy"))].into(),
            ..Default::default()
        };
        let mut c = Choice { rotate: vec![1, 2], ..measured("x", 1.0).choice("x", "x") };
        let names = |c: &Choice| report.placements(c).into_iter().map(|r| r.transform).collect::<Vec<_>>();
        assert_eq!(names(&c), ["quick", "both"]);
        c.sturdy = true;
        assert_eq!(names(&c), ["sturdy", "both"]);
    }

    fn tries(name: &str, turns: &[Option<&str>]) -> Tries {
        Tries { name: name.into(), turns: turns.iter().map(|t| (t.map(rotation), 1.0)).collect() }
    }

    #[test]
    fn each_rotation_of_a_plate_is_sliced_once() {
        let slots = slots(Turning::Both);
        let count = slots.len();
        assert_eq!(count, (STEPS.len() + 1) * PER_SOURCE + 1);
        // One part: slot 0 stays as it is, 1 and 2 are the same, and the rest repeat the last.
        let mut one: Vec<Option<&str>> = vec![Some("b"); count];
        one[..3].copy_from_slice(&[None, Some("a"), Some("a")]);
        // Two parts, of which only one can be turned.
        let both = vec![tries("x", &one), tries("y", &vec![None; count])];
        let sets = separate_sets(&[(1, vec![tries("x", &one)]), (2, both), (3, vec![])].into(), &slots);
        assert_eq!(sets.len(), count);
        for plate in [1, 2] {
            let used: Vec<usize> = (0..count).filter(|i| sets[*i].1.contains_key(&plate)).collect();
            assert_eq!(used, [1, 3], "plate {plate}");
        }
        assert!(sets.iter().all(|s| !s.1.contains_key(&3)));
    }

    #[test]
    fn every_axis_gives_one_slot_for_each_turn() {
        for list in [&[Axis::X][..], &[Axis::Z], &[Axis::X, Axis::Z], &Axis::ALL] {
            let turning = Turning::Around(Axes::of(list));
            let slots = slots(turning);
            let sources: Vec<Source> = slots.chunks(AXIS_TURNS).map(|c| c[0]).collect();
            assert_eq!(sources, list.iter().map(|a| Source::Around(*a)).collect::<Vec<_>>());
            assert!(slots.chunks(AXIS_TURNS).all(|c| c == [c[0]; AXIS_TURNS]));
            assert_eq!(expected(turning), REPEATS + 1 + AXIS_TURNS * list.len());
        }
        assert_eq!(expected(Turning::Both), REPEATS + 1 + (STEPS.len() + 1) * PER_SOURCE + 1 + Z_TURNS.len() * 2);
    }

    /// A box that looks different from every side, or a part without a mesh.
    fn wedge(item: usize, name: &str, mesh: bool) -> Part {
        let vertices = vec![[0.0, 0.0, 0.0], [40.0, 0.0, 0.0], [0.0, 30.0, 0.0], [0.0, 0.0, 10.0]];
        let triangles = vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];
        let transform = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]];
        let (vertices, triangles) = if mesh { (vertices, triangles) } else { (vec![], vec![]) };
        Part { item, name: name.into(), transform, vertices, triangles }
    }

    #[test]
    fn several_axes_are_tried_one_at_a_time() {
        for list in [&[Axis::Y][..], &[Axis::X, Axis::Z], &Axis::ALL] {
            let axes = Axes::of(list);
            let slots = slots(Turning::Around(axes));
            let two = vec![one_at_a_time(&wedge(0, "a", true), axes, 35.0), one_at_a_time(&wedge(1, "b", true), axes, 35.0)];
            let odd = vec![one_at_a_time(&wedge(0, "a", true), axes, 35.0), one_at_a_time(&wedge(1, "empty", false), axes, 35.0)];
            let none = vec![one_at_a_time(&wedge(0, "empty", false), axes, 35.0)];
            let sets = separate_sets(&[(1, two), (2, odd), (3, none)].into(), &slots);
            assert_eq!(sets.len(), AXIS_TURNS * list.len());
            for (source, plates) in &sets {
                let Source::Around(axis) = source else { panic!("{source:?}") };
                assert_eq!((plates[&1].len(), plates[&2].len()), (2, 1), "nothing is dropped as a repeat");
                assert!(!plates.contains_key(&3), "without a mesh there is nothing to turn");
                for turn in plates.values().flatten() {
                    assert!((0..3).all(|i| (turn.angles[i] != 0.0) == (i == *axis as usize)), "{axis:?}: {:?}", turn.angles);
                }
            }
        }
    }

    #[test]
    fn parts_can_each_have_their_best_axis() {
        let axes = Axes::of(&Axis::ALL);
        let parts = ["a", "b"].iter().enumerate().map(|(n, name)| one_at_a_time(&wedge(n, name, true), axes, 35.0)).collect::<Vec<_>>();
        let hold = |a: f64, b: f64| {
            [("a", a), ("b", b)].map(|(name, score)| Hold { part: name.into(), score, foot: 50.0, ..Default::default() }).to_vec()
        };
        // Part a only stands well in the first turn around X, and b in the last one around Z.
        let mut results = vec![hold(0.1, 0.1); slots(Turning::Around(axes)).len()];
        results[0] = hold(2.0, 0.1);
        *results.last_mut().unwrap() = hold(0.1, 2.0);
        let picked = mix(&parts, &results, &hold(0.1, 0.1), true).unwrap();
        let step = crate::orient::AXIS_STEP as f64;
        assert_eq!([picked[0].angles, picked[1].angles], [[step, 0.0, 0.0], [0.0, 0.0, 360.0 - step]]);
    }

    #[test]
    fn the_top_ranks_all_axes_together() {
        let m = |seconds| Ok(held(way(0, seconds, 0.0), 2.0).metrics);
        let mut report = around_x((0..TOP + 1).map(|n| m(90.0 - n as f64)).collect());
        report.turning = Some(Turning::Around(Axes::of(&Axis::ALL)));
        for (n, trial) in report.trials.iter_mut().enumerate() {
            trial.source = Source::Around(Axis::ALL[n % 3]);
        }
        assert_eq!(top(&report), ["5", "4", "3", "2", "1"], "the quickest, whatever the axis");
    }

    /// A run around X with these results for plate 1, which now takes 100 seconds.
    fn around_x(tried: Vec<Outcome>) -> Report {
        let trial = |(n, outcome): (usize, Outcome)| {
            let mut own = Measured::default();
            own.insert(1, outcome, String::new());
            Trial { plate: 1, source: Source::Around(Axis::X), choice: own.choice(&n.to_string(), "") }
        };
        let base = Measured { results: [(1, Ok(held(way(0, 100.0, 0.0), 1.4).metrics))].into(), ..Default::default() };
        Report {
            choices: vec![base.choice(BASE, "")], trials: tried.into_iter().enumerate().map(trial).collect(),
            turning: Some(Turning::default()), ..Default::default()
        }
    }

    fn top(report: &Report) -> Vec<&str> {
        report.top(1).iter().map(|t| t.choice.id.as_str()).collect()
    }

    #[test]
    fn the_top_puts_standing_firmly_before_speed() {
        let m = |seconds, score| Ok(held(way(0, seconds, 0.0), score).metrics);
        let sturdy = STURDY * MARGIN;
        // From the limit up, and just under each limit.
        let tried = vec![m(10.0, SHAKY), m(5.0, SHAKY - 0.001), m(90.0, sturdy), m(50.0, sturdy - 0.001), m(80.0, sturdy), m(20.0, STURDY - 0.001)];
        assert_eq!(top(&around_x(tried)), ["4", "2", "3", "0", "5"], "the one below the least offered is left out");
    }

    /// Sturdy by its supports, on a foot that holds this much.
    fn on_foot(seconds: f64, own: f64) -> Metrics {
        let hold = vec![Hold { score: 9.8, foot: 14.1, height: 116.0, own: Some(own), ..Default::default() }];
        Metrics { hold, ..way(0, seconds, 0.0).metrics }
    }

    #[test]
    fn a_part_without_a_foot_comes_after_every_part_with_one() {
        let shaky = held(way(0, 95.0, 0.0), SHAKY).metrics;
        let list = [on_foot(10.0, 0.012), on_foot(90.0, SHAKY), on_foot(20.0, SHAKY - 0.01), shaky];
        let report = around_x(list.iter().cloned().map(Ok).collect());
        assert_eq!(top(&report), ["1", "3", "0", "2"]);
        let base = held(way(0, 100.0, 0.0), 1.4).metrics;
        let turns: Vec<Vec<Rotation>> = (0..list.len()).map(|n| vec![rotation(&n.to_string())]).collect();
        let best = |keep: &[usize]| {
            let tried: Vec<_> = keep.iter().map(|n| (&list[*n], &turns[*n])).collect();
            best_rotations(&tried, &base).map(|(quick, sturdy)| (quick[0].transform.clone(), sturdy[0].transform.clone())).unwrap()
        };
        assert_eq!(best(&[0, 1, 2]), ("1".into(), "1".into()));
        assert_eq!(best(&[0, 2]), ("0".into(), "0".into()), "still offered when nothing has a foot");
    }

    #[test]
    fn parts_are_combined_from_rotations_with_a_foot() {
        let parts = [tries("fin", &[Some("edge"), Some("flat")])];
        let hold = |own| vec![Hold { part: "fin id:1 copy 0".into(), score: 9.0, foot: 14.1, height: 116.0, own: Some(own) }];
        let now = [Hold { part: "fin id:1 copy 0".into(), score: 0.1, foot: 14.1, height: 116.0, own: Some(0.1) }];
        let picked = |results: &[Vec<Hold>]| mix(&parts, results, &now, true).unwrap()[0].transform.clone();
        assert_eq!(picked(&[hold(0.012), hold(20.0)]), "flat");
        assert_eq!(picked(&[hold(20.0), hold(0.012)]), "edge");
    }

    #[test]
    fn the_top_never_has_a_new_problem() {
        let good = held(way(0, 90.0, 0.0), 2.0).metrics;
        let with = |w| Metrics { warnings: vec![w], ..good.clone() };
        let droops = held(way(0, 10.0, MIN_AREA), 2.0).metrics;
        let tried = vec![Ok(with(Warning::Collision)), Ok(with(Warning::OffBed)), Ok(droops), Err("failed".into()), Ok(good.clone())];
        assert_eq!(top(&around_x(tried)), ["4"]);
        assert!(top(&around_x(vec![])).is_empty());
        let mut report = around_x(vec![Ok(good)]);
        assert!(report.top(2).is_empty(), "another plate");
        for older in [None, Some(Turning::Both)] {
            report.turning = older;
            assert!(report.top(1).is_empty());
        }
    }

    #[test]
    fn the_top_has_no_more_than_its_size_and_starts_with_the_best_sturdy_one() {
        let base = held(way(0, 100.0, 0.0), 1.4).metrics;
        for count in [1, TOP - 1, TOP, TOP + 1] {
            let list: Vec<Metrics> = (0..count).map(|n| held(way(0, 90.0 - n as f64, 0.0), 2.0).metrics).collect();
            let report = around_x(list.iter().cloned().map(Ok).collect());
            assert_eq!(top(&report).len(), count.min(TOP));
            let turns: Vec<Vec<Rotation>> = (0..count).map(|n| vec![rotation(&n.to_string())]).collect();
            let tried: Vec<_> = list.iter().zip(&turns).collect();
            assert_eq!(best_rotations(&tried, &base).unwrap().1[0].transform, top(&report)[0]);
        }
    }

    #[test]
    fn standing_on_supports_alone_is_pointed_out() {
        let on = |foot: f64, score| {
            let hold = vec![Hold { part: "fin id:3 copy 0".into(), score, foot, height: 55.0, own: Some(foot / 50.0) }];
            Metrics { hold, ..way(0, 90.0, 0.0).metrics }
        };
        let mut report = around_x(vec![Ok(on(3.0, 1.2)), Ok(on(50.0, 1.2)), Ok(on(3.0, 0.8)), Err("failed".into())]);
        let notes = |r: &Report, n: usize| support_notes(&r.trials[n].choice);
        assert!(notes(&report, 0)[0].starts_with("Plate 1: fin is 55 mm tall and stands on its supports alone, with 3 mm\u{b2}"));
        assert!((1..4).all(|n| notes(&report, n).is_empty()), "its own foot, a loose part that has its own warning, a failed slice");
        for (n, name) in [(0, "best of those tried"), (1, "best rotation")] {
            let turns = vec![rotation("best")];
            report.trials[n].choice.turns = turns.clone();
            (report.rotations, report.sturdy_rotations) = ([(1, turns.clone())].into(), [(1, turns)].into());
            assert_eq!(report.role(&report.trials[n]), Some(name));
        }
    }

    #[test]
    fn each_plate_without_the_ironing_it_asked_for_is_named() {
        let plate = |not_ironed| Ok(Metrics { not_ironed, ..Default::default() });
        let mut choice = measured("base", 100.0).choice(BASE, "");
        let mut notes = |results: Vec<Outcome>| {
            choice.results = (1..).zip(results).collect();
            ironing_notes(&choice)
        };
        assert!(notes(vec![]).is_empty() && notes(vec![plate(false), Err("failed".into())]).is_empty());
        let found = notes(vec![plate(true), plate(false), plate(true)]);
        assert_eq!(found.len(), 2);
        assert!(found[0].starts_with("Plate 1: support ironing is on, but") && found[1].starts_with("Plate 3:"));
    }

    #[test]
    fn missing_ways_up_leave_the_slots_in_line() {
        let part = Part { item: 0, name: String::new(), transform: [[0.0; 3]; 4], vertices: vec![], triangles: vec![] };
        let turns = line_up(&part, &[], Some(rotation("orca")));
        assert_eq!(turns.len(), slots(Turning::Both).len());
        assert!(turns[..turns.len() - 1].iter().all(|t| t.0.is_none()));
        assert_eq!(turns.last().unwrap().0, Some(rotation("orca")));
    }

    #[test]
    fn the_best_rotations_are_quick_or_sturdy() {
        let base = held(way(0, 100.0, 0.0), 1.4).metrics;
        let m = |seconds, area, score| held(way(0, seconds, area), score).metrics;
        let pick = |list: &[Metrics]| {
            let turns: Vec<Vec<Rotation>> = (0..list.len()).map(|i| vec![rotation(&i.to_string())]).collect();
            let name = |t: Vec<Rotation>| t[0].transform.parse::<usize>().unwrap();
            best_rotations(&list.iter().zip(&turns).collect::<Vec<_>>(), &base).map(|(q, s)| (name(q), name(s)))
        };
        // Loose, just not too shaky, just too shaky, and sturdy with room to spare.
        let list = [m(20.0, 0.0, 0.1), m(60.0, 0.0, SHAKY), m(50.0, 0.0, SHAKY - 0.01), m(90.0, 0.0, STURDY * MARGIN)];
        assert_eq!(pick(&list), Some((1, 3)));
        // Barely sturdy only counts when nothing has room to spare.
        assert_eq!(pick(&[m(90.0, 0.0, 2.0), m(80.0, 0.0, STURDY)]), Some((1, 0)));
        assert_eq!(pick(&[m(80.0, 0.0, STURDY), m(75.0, 0.0, STURDY - 0.01)]).unwrap().1, 0);
        // Nothing usable: none at all, only loose ones, or one that prints over air.
        assert_eq!(pick(&[]), None);
        assert_eq!(pick(&[m(20.0, 0.0, 0.1)]), None);
        assert_eq!(pick(&[m(20.0, 50.0, 2.0)]), None);
        // Never one with a collision, even when the project has it already.
        let hit = Metrics { warnings: vec![Warning::Collision], ..m(20.0, 0.0, 2.0) };
        assert!(best_rotations(&[(&hit, &vec![rotation("0")])], &hit).is_none());
    }

    #[test]
    fn every_trial_can_be_looked_up_and_placed() {
        let mut results = measured("rotation0a-1", 50.0);
        results.insert(2, Err("failed".into()), "rotation0a-2".into());
        let variant = Variant {
            key: "rotation0a".into(), name: String::new(), changes: vec![], support: own_filament(),
            turns: [(1, vec![rotation("one")]), (2, vec![rotation("two"), rotation("three")])].into(), plates: vec![1, 2],
        };
        let trials = trials(Source::Step(90), &variant, &results);
        let mut report = Report { choices: vec![measured("base", 100.0).choice(BASE, "")], trials, ..Default::default() };
        let first = report.choice("rotation0a-1").unwrap();
        assert_eq!((first.rotate.clone(), report.placements(first)), (vec![1], vec![rotation("one")]));
        assert_eq!(first.support.keys().collect::<Vec<_>>(), [&1]);
        let second = report.choice("rotation0a-2").unwrap();
        assert_eq!((second.name.as_str(), report.placements(second).len()), ("2 parts turned", 2));

        assert_eq!(report.role(&report.trials[0]), None);
        report.sturdy_rotations.insert(1, vec![rotation("one")]);
        assert_eq!(report.role(&report.trials[0]), Some("best sturdy rotation"));
        report.rotations.insert(1, vec![rotation("one")]);
        assert_eq!(report.role(&report.trials[0]), Some("best rotation"));
    }

    /// Plate 1 as it is, and one trial of it.
    fn report_with_trial(outcome: Outcome) -> Report {
        let mut tried = Measured::default();
        tried.insert(1, outcome, "rotation0a-1".into());
        let choice = Choice { turns: vec![rotation("one")], ..tried.choice("rotation0a-1", "") };
        Report {
            choices: vec![measured("base", 100.0).choice(BASE, "")], trials: vec![Trial { plate: 1, source: Source::Flat, choice }],
            ..Default::default()
        }
    }

    #[test]
    fn options_are_refused_for_a_rotation_with_a_new_problem() {
        let with = |warnings| report_with_trial(Ok(Metrics { warnings, ..Default::default() }));
        let trial = "rotation0a-1";
        assert!(can_make(&with(vec![]), 1, trial).is_ok());
        for warning in [Warning::Collision, Warning::PartsOverlap, Warning::OffBed] {
            assert!(can_make(&with(vec![warning]), 1, trial).unwrap_err().contains(warning.text()));
        }
        let mut same = with(vec![Warning::PartsOverlap]);
        let now = |report: &mut Report, warning| report.choices[0].results.get_mut(&1).unwrap().as_mut().unwrap().warnings = vec![warning];
        now(&mut same, Warning::PartsOverlap);
        assert!(can_make(&same, 1, trial).is_ok(), "the project has it already");
        let mut both = with(vec![Warning::Collision]);
        now(&mut both, Warning::Collision);
        assert!(can_make(&both, 1, trial).is_err(), "never with a collision");
        assert!(can_make(&both, 1, BASE).is_ok(), "the options may solve it");
        assert!(can_make(&report_with_trial(Err("failed".into())), 1, trial).is_err());
        assert!(can_make(&with(vec![]), 2, BASE).is_err() && can_make(&with(vec![]), 1, "gone").is_err());
    }

    #[test]
    fn options_belong_to_one_rotation_of_one_plate() {
        let mut report = report_with_trial(Ok(Metrics::default()));
        assert!(!report.made_together());
        assert_eq!((report.plate_of(BASE), report.plate_of("rotation0a-1")), (None, Some(1)));
        let made = |plate, rotation: &str| {
            let at = Setup { plate, base: &Metrics::default(), turns: BTreeMap::new(), key: options_key(plate, rotation) };
            Options { plate, rotation: rotation.into(), choices: vec![at.choice(Measured::default(), "balanced", "Balanced", vec![])] }
        };
        report.options = vec![made(1, "rotation0a-1"), made(1, BASE), made(2, BASE)];
        assert!(report.options(1, BASE).is_some() && report.options(2, "rotation0a-1").is_none());
        for (id, plate) in [("rotation0a-1-balanced", 1), ("now-1-balanced", 1), ("now-2-balanced", 2)] {
            assert_eq!((report.choice(id).is_some(), report.plate_of(id)), (true, Some(plate)), "{id}");
        }
        assert!(report.best_trial(1).is_none());
        report.sturdy_rotations.insert(1, vec![rotation("one")]);
        assert_eq!(report.best_trial(1).unwrap().choice.id, "rotation0a-1");
    }

    #[test]
    fn an_option_keeps_the_rotation_and_the_support_it_was_measured_with() {
        let base = Metrics::default();
        let at = Setup { plate: 2, base: &base, turns: [(2, vec![rotation("one")])].into(), key: "rotation0a-2".into() };
        let draft = || Draft {
            id: "balanced".into(), name: "Balanced".into(), tweaks: vec![], changes: vec![], strict: false, sturdy: true,
            own_filament: true, measured: Measured::default(),
        };
        let levels = [vec![(SUPPORT_STEPS[0].to_string(), "0".to_string())]];
        let c = suggestion(&at, draft(), Way { own: true, ..way(1, 50.0, 0.0) }, &levels);
        assert_eq!((c.id.as_str(), c.rotate, c.turns, c.own_filament), ("rotation0a-2-balanced", vec![2], vec![rotation("one")], vec![2]));
        assert_eq!(c.support[&2], extras(&levels, 1, true));
        let plain = suggestion(&at, draft(), way(0, 50.0, 0.0), &levels);
        assert!(plain.support.is_empty() && plain.own_filament.is_empty() && plain.suggested);
    }

    #[test]
    fn a_way_with_a_new_problem_is_left_out() {
        let base = Metrics::default();
        let at = Setup { plate: 1, base: &base, turns: BTreeMap::new(), key: String::new() };
        let hit = Metrics { warnings: vec![Warning::Collision], ..Default::default() };
        let with = |outcome| { let mut m = Measured::default(); m.insert(1, outcome, "x".into()); m };
        assert!(super::way(&at, &with(Ok(Metrics::default())), 0, false).is_some());
        assert!(super::way(&at, &with(Ok(hit)), 0, false).is_none());
        assert!(super::way(&at, &with(Err("failed".into())), 0, false).is_none());
        assert!(super::way(&at, &Measured::default(), 0, false).is_none());
    }

    #[test]
    fn the_same_option_is_not_offered_twice() {
        let set = |key: &str| vec![(key.to_string(), "0".to_string())];
        let option = |changes, support: PlateChanges, turns| Choice { changes, support, turns, ..Measured::default().choice("", "") };
        let count = |list: Vec<Choice>| distinct(list).len();
        let none = PlateChanges::new;
        assert_eq!(count(vec![]), 0);
        assert_eq!(count(vec![option(vec![], none(), vec![])]), 0, "changes nothing");
        assert_eq!(count(vec![option(vec![], none(), vec![rotation("one")])]), 1);
        assert_eq!(count(vec![option(set("a"), none(), vec![]), option(set("a"), none(), vec![])]), 1);
        assert_eq!(count(vec![option(set("a"), none(), vec![]), option(set("a"), [(1, set("b"))].into(), vec![])]), 2);
    }

    #[test]
    fn options_are_planned_only_when_they_can_differ() {
        let own = measured("own", 100.0).results;
        let lever = |name: &str, risk, seconds| {
            let tweak = Tweak { name: name.into(), note: String::new(), risk };
            (Lever { group: "x", tweak, changes: vec![] }, measured("x", seconds).results)
        };
        let titles = |tested: &[(Lever, PlateResults)], total: &Metrics| plans(tested, &own, total, 0.0).iter().map(|p| p.0).collect::<Vec<_>>();
        let quiet = Metrics::default();
        assert!(titles(&[], &quiet).is_empty());
        assert_eq!(titles(&[], &Metrics { swaps: 1, ..Default::default() }), ["Balanced"], "it can drop the support filament");
        assert_eq!(titles(&[], &way(0, 100.0, MIN_AREA).metrics), ["Careful"], "it fixes what droops");
        assert_eq!(titles(&[lever("a", Risk::High, 50.0)], &quiet), ["Aggressive"]);
        let all = [lever("a", Risk::Low, 90.0), lever("b", Risk::Medium, 80.0), lever("c", Risk::High, 70.0)];
        assert_eq!(titles(&all, &quiet), ["Careful", "Balanced", "Aggressive"]);
        assert_eq!(titles(&all[..2], &quiet), ["Careful", "Balanced"], "Aggressive would be the same");
    }

    #[test]
    fn a_failed_request_leaves_the_run_as_it_was() {
        let store = tempfile::tempdir().unwrap();
        let folder = store.path().to_path_buf();
        let mut report = report_with_trial(Ok(Metrics::default()));
        report.options = vec![Options { plate: 1, rotation: BASE.into(), choices: vec![] }];
        let run = Run { folder: folder.clone(), info: Info { project: "gone.3mf".into(), created: String::new(), plates: vec![1], report } };
        run.save().unwrap();
        let before = std::fs::read(folder.join("run.json")).unwrap();
        std::fs::write(folder.join("rotation0a-1-start-1.preview"), b"").unwrap();
        let ask = |rotation| {
            let (tx, rx) = channel();
            let result = run_options(run.clone(), 1, rotation, Path::new("no-slicer"), 1, &AtomicBool::new(false), &tx);
            assert!(rx.try_recv().is_err(), "nothing to show");
            result
        };
        assert!(ask("rotation0a-1").is_err(), "its project copy is missing");
        assert!(!folder.join("rotation0a-1-start-1.preview").exists());
        assert!(ask(BASE).is_ok(), "already made, so nothing is sliced");
        assert_eq!(std::fs::read(folder.join("run.json")).unwrap(), before);
    }

    #[test]
    fn stopped_work_leaves_no_previews_behind() {
        let folder = tempfile::tempdir().unwrap();
        let names = ["rotation1a-1.preview", "rotation1a-1-lever0-1.preview", "rotation1a-10.preview", "rotation1a-1-x.png"];
        for name in names {
            std::fs::write(folder.path().join(name), b"").unwrap();
        }
        store::remove_previews(folder.path(), &format!("{}-", options_key(1, "rotation1a-1")));
        let left: Vec<bool> = names.iter().map(|n| folder.path().join(n).exists()).collect();
        assert_eq!(left, [true, false, true, true]);
        store::remove_previews(&folder.path().join("missing"), "x");
    }

    #[test]
    fn a_collision_on_any_plate_counts() {
        let with = |warnings| -> PlateResults { [(1, Ok(Metrics { warnings, ..Default::default() }))].into() };
        assert!(!collides(&with(vec![])) && !collides(&with(vec![Warning::PartsOverlap])));
        let mut both = with(vec![]);
        both.insert(2, with(vec![Warning::OffBed, Warning::Collision]).remove(&1).unwrap());
        assert!(collides(&both));
    }

    #[test]
    fn angles_are_shown_as_whole_turns() {
        let name = |angles: Vec<f64>| super::angles(&Rotation { angles: angles.try_into().unwrap(), ..rotation("") });
        assert_eq!(name(vec![270.0, 0.4, 359.6]), "X 270\u{b0} Y 0\u{b0} Z 0\u{b0}");
    }

    #[test]
    fn runs_from_before_the_trials_still_open() {
        let report = Report { choices: vec![measured("base", 100.0).choice(BASE, "")], ..Default::default() };
        let mut old = serde_json::to_value(&report).unwrap();
        for field in ["trials", "options", "spread", "turning", "preset", "preset_notes"] {
            old.as_object_mut().unwrap().remove(field);
        }
        old["choices"][0].as_object_mut().unwrap().remove("turns");
        let result = &mut old["choices"][0]["results"]["1"]["Ok"];
        assert!(result.as_object_mut().unwrap().remove("not_ironed").is_some());
        let new: Report = serde_json::from_value(old).unwrap();
        assert!(new.trials.is_empty() && new.choices[0].turns.is_empty() && new.options.is_empty() && new.spread.is_empty());
        assert!(new.turning.is_none() && new.preset.is_empty() && new.preset_notes.is_empty());
        assert!(ironing_notes(&new.choices[0]).is_empty());
    }

    /// Uses support filament, touching the part, in thin layers.
    const SUPPORTED: &str = r#"{"enable_support": "1", "support_interface_filament": "2", "support_top_z_distance": "0",
        "layer_height": "0.12", "nozzle_diameter": ["0.4"], "filament_type": ["PLA", "PLA"], "wipe_tower_no_sparse_layers": "1"}"#;

    #[test]
    fn settings_the_user_picked_are_not_tested_again() {
        let project = crate::project::sample::project(SUPPORTED);
        let seen = Metrics { special_g: 1.0, ..Default::default() };
        let names = |preset: Preset| {
            let list = open_levers(&project, &preset, &seen);
            (list.iter().any(|l| l.group == "layer"), list.iter().any(|l| l.group == "interface"))
        };
        let none = Preset::default();
        assert_eq!(names(none), (true, true));
        for layer in [0.08, 0.12, 0.28] {
            assert_eq!(names(Preset { layer: Some(layer), ..none }), (false, true), "{layer}");
        }
        for preset in [Preset { interface: Some(2), ..none }, Preset { gap: Some(Gap::Zero), ..none }] {
            assert_eq!(names(preset), (true, false), "{preset:?}");
            assert!(!preset.allows(&own_filament()));
        }
        let gap = Preset { gap: Some(Gap::Break), ..none };
        assert!(names(gap) == (true, true) && gap.allows(&own_filament()), "the same gap as without support filament");
    }

    /// The changes that take the bottom interface away, if that is offered for this project.
    fn no_bottom(project: &Project, preset: Preset) -> Option<Changes> {
        let list = open_levers(project, &preset, &Metrics::default());
        list.into_iter().find(|l| l.group == "bottom").map(|l| l.changes)
    }

    fn below(layers: &str, gap: &str) -> String {
        format!(r#"{{"enable_support": "1", "{BOTTOM_LAYERS}": {layers}, "{BOTTOM_GAP}": {gap}}}"#)
    }

    #[test]
    fn the_bottom_interface_only_goes_if_a_gap_takes_its_place() {
        let gap = |settings: &str, preset: Preset| {
            let changes = no_bottom(&crate::project::sample::project(settings), preset)?;
            assert!(changes.contains(&(BOTTOM_LAYERS.into(), "0".into())));
            changes.iter().find(|c| c.0 == BOTTOM_GAP).map(|c| c.1.parse::<f64>().unwrap())
        };
        let (none, least) = (Preset::default(), LEAST_BOTTOM_GAP);
        for (now, after) in [(0.0, least), (least - 0.01, least), (least, least), (least + 0.01, least + 0.01)] {
            assert_eq!(gap(&below(r#""2""#, &format!(r#""{now}""#)), none), Some(after), "{now}");
        }
        assert_eq!(gap(&below(r#"["2"]"#, r#"["0", "0"]"#), none), Some(least), "written as a list");
        assert_eq!(gap(&format!(r#"{{"enable_support": "1", "{BOTTOM_LAYERS}": "2"}}"#), none), Some(least), "the gap is missing");
        assert_eq!(gap(&below(r#""0""#, r#""0""#), none), None, "there is no interface to take away");
        assert_eq!(gap(&below(r#""2""#, r#""0""#).replace(r#"support": "1""#, r#"support": "0""#), none), None, "no supports");
        // Someone who picked Z=0 wants no gap, so the interface has to stay.
        assert_eq!(gap(&below(r#""2""#, r#""0""#), Preset { gap: Some(Gap::Zero), ..none }), None);
        assert_eq!(gap(&below(r#""2""#, r#""0""#), Preset { gap: Some(Gap::Break), ..none }), Some(least));
    }

    /// A project with these support settings, whose part `fin` has values of its own.
    fn with_fin(settings: &str, own: &[(&str, &str)]) -> Project {
        let own: String = own.iter().map(|(k, v)| format!(r#"<metadata key="{k}" value="{v}"/>"#)).collect();
        crate::project::sample::project_with(settings, &format!(r#"<metadata key="name" value="fin"/>{own}"#), &[])
    }

    #[test]
    fn supports_keep_what_a_gap_would_miss() {
        let settings = below(r#""2""#, r#""0""#);
        for key in [BOTTOM_GAP, "layer_height"] {
            let offered = no_bottom(&with_fin(&settings, &[(key, "0")]), Preset::default()).is_some();
            assert_eq!(offered, key != BOTTOM_GAP, "{key}");
        }
        let seen = Metrics { special_g: 1.0, ..Default::default() };
        for (key, offered) in [(TOP_GAP, false), (BOTTOM_GAP, false), ("wall_loops", true)] {
            let list = levers(&with_fin(SUPPORTED, &[(key, "0")]), &seen);
            assert_eq!(list.iter().any(|l| l.group == "interface"), offered, "{key}");
        }
    }

    #[test]
    fn the_gap_is_a_full_layer_when_layers_are_thicker_than_tested() {
        use crate::preset::TESTED_LAYER;
        for (layer, gap) in [(TESTED_LAYER, LEAST_BOTTOM_GAP), (0.42, 0.42)] {
            let settings = below(r#""2""#, r#""0""#).replace('{', &format!(r#"{{"layer_height": "{layer}", "#));
            let changes = no_bottom(&crate::project::sample::project(&settings), Preset::default()).unwrap();
            assert!(changes.contains(&(BOTTOM_GAP.into(), gap.to_string())), "{layer}: {changes:?}");
        }
        let changes = no_bottom(&with_fin(&below(r#""2""#, r#""0""#), &[("layer_height", "0.42")]), Preset::default()).unwrap();
        assert!(changes.contains(&(BOTTOM_GAP.into(), "0.42".into())), "only one part has thick layers");
        // Without support filament the gap is always 0.2 mm, so that isn't offered there.
        let seen = Metrics { special_g: 1.0, ..Default::default() };
        for (layer, offered) in [(TESTED_LAYER, true), (TESTED_LAYER + 0.01, false)] {
            let project = with_fin(SUPPORTED, &[("layer_height", &layer.to_string())]);
            assert_eq!(levers(&project, &seen).iter().any(|l| l.group == "interface"), offered, "{layer}");
            assert_eq!(may_drop_support_filament(&project, &Preset::default()), offered, "{layer}");
        }
    }

    #[test]
    fn supports_that_may_fuse_below_are_pointed_out_for_what_is_sliced() {
        let notes = |project: &Project, changes: &[(&str, &str)], support: Option<Changes>| {
            let changes = changes.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            let support = support.map(|c| (1, c)).into_iter().collect();
            bottom_notes(&changes, &support, project, &[1])
        };
        let warns = |project: &Project, changes: &[(&str, &str)]| !notes(project, changes, None).is_empty();
        let (safe, touching) = (below(r#""2""#, r#""0""#), below(r#""0""#, r#"["0", "0"]"#));
        let plain = with_fin(&safe, &[]);
        assert!(!warns(&plain, &[]) && warns(&with_fin(&touching, &[]), &[]), "already so in the project");
        assert!(notes(&plain, &[(BOTTOM_LAYERS, "0")], None)[0].contains("stand on fin have"), "as older versions offered");
        assert!(!warns(&plain, &[(BOTTOM_LAYERS, "0"), (BOTTOM_GAP, "0.2")]));
        assert!(!warns(&with_fin(&below(r#""2""#, r#""0.2""#), &[]), &[(BOTTOM_LAYERS, "0")]), "the project has the gap");
        assert!(notes(&plain, &[(BOTTOM_LAYERS, "0")], Some(own_filament())).is_empty(), "the gap is on the parts of this plate");
        // What a part has of its own comes before the project and the option.
        assert!(warns(&with_fin(&safe, &[(BOTTOM_LAYERS, "0")]), &[]));
        assert!(warns(&with_fin(&touching, &[(BOTTOM_GAP, "0")]), &[(BOTTOM_GAP, "0.2")]));
        assert!(!warns(&with_fin(&touching, &[(BOTTOM_GAP, "0.2")]), &[]));
        assert!(!warns(&with_fin(&touching, &[("enable_support", "0")]), &[]));
        assert!(notes(&crate::project::sample::project(&touching), &[], None)[0].contains("stand on a part have"), "no name");
        assert!(bottom_notes(&vec![], &PlateChanges::new(), &with_fin(&touching, &[]), &[2]).is_empty(), "another plate");
    }

    #[test]
    fn each_part_on_a_plate_is_looked_at_for_itself() {
        let folder = tempfile::tempdir().unwrap();
        let notes = |settings: &str, first: &str, second: &str| {
            let file = crate::project::sample::write_parts(folder.path(), settings, &[first, second], &[]);
            bottom_notes(&vec![], &PlateChanges::new(), &Project::load(&file).unwrap(), &[1]).join(" ")
        };
        let part = |name: &str, own: &str| format!(r#"<metadata key="name" value="{name}"/>{own}"#);
        let bare = format!(r#"<metadata key="{BOTTOM_LAYERS}" value="0"/>"#);
        let (safe, touching) = (below(r#""2""#, r#""0""#), below(r#""0""#, r#""0""#));
        assert!(notes(&safe, &part("fin", ""), &part("wing", &bare)).contains("stand on wing have"));
        assert!(notes(&touching, &part("fin", ""), &part("wing", "")).contains("stand on fin, wing have"));
        // The first one's own setting must not hide the second.
        assert!(notes(&safe, &part("fin", ""), &part("fin", &bare)).contains("stand on fin have"), "the same name");
        assert!(notes(&safe, &part("fin", ""), &part("wing", "")).is_empty());
    }

    #[test]
    fn saved_files_keep_their_warnings_when_another_plate_fails() {
        let say = |saved: &[&str], problems: &[&str]| {
            let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            export_message(&list(saved), list(problems), " It may fuse.", Path::new("out"))
        };
        assert!(say(&["a.gcode"], &[]).unwrap().contains("a.gcode in out. It may fuse."));
        let mixed = say(&["a.gcode"], &["Plate 2: failed"]).unwrap_err();
        assert!(mixed.contains("Plate 2: failed") && mixed.contains("It may fuse."));
        assert_eq!(say(&[], &["Plate 2: failed"]).unwrap_err(), "Plate 2: failed", "nothing was saved");
    }

    #[test]
    fn a_preset_is_part_of_everything_but_the_current_settings() {
        let project = crate::project::sample::project(SUPPORTED);
        let keys = |preset: Preset| always(&project, &preset).map(|c| c.into_iter().map(|c| c.0).collect::<Vec<_>>());
        let layer = |h| Preset { layer: Some(h), ..Default::default() };
        assert_eq!(keys(Preset::default()).unwrap(), ["wipe_tower_no_sparse_layers"]);
        assert_eq!(keys(layer(0.16)).unwrap(), ["wipe_tower_no_sparse_layers", "layer_height"]);
        assert_eq!(keys(layer(0.12)).unwrap(), ["wipe_tower_no_sparse_layers"], "the project has it already");
        assert!(keys(Preset { interface: Some(3), ..Default::default() }).is_err());
        let turned = [(1, vec![])].into();
        let name = |turns, fix: &[(&str, &str)], preset| {
            plain_name(turns, &fix.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), &preset)
        };
        let still = BTreeMap::new();
        assert_eq!(name(&turned, &[("a", "1")], layer(0.16)), "Rotate only");
        assert_eq!(name(&still, &[("a", "1")], layer(0.16)), "Presets only");
        assert_eq!(name(&still, &[("a", "1")], Preset::default()), "Safe tower only");
        assert_eq!(name(&still, &[], Preset::default()), "More support");
    }

    #[test]
    fn a_preset_that_does_not_fit_stops_before_slicing() {
        let folder = tempfile::tempdir().unwrap();
        crate::project::sample::write(folder.path(), SUPPORTED, "", &[]);
        let project = Project::load(&folder.path().join("small.3mf")).unwrap();
        let report = Report { preset: Preset { interface: Some(3), ..Default::default() }, ..Default::default() };
        let info = Info { project: project.path.clone(), created: String::new(), plates: vec![1], report };
        let mut run = Run { folder: folder.path().to_path_buf(), info };
        let (tx, rx) = channel();
        let result = try_plates(&mut run, Turning::default(), &project, Path::new("no-slicer"), 1, &AtomicBool::new(false), &tx);
        assert!(result.unwrap_err().contains("no filament 3") && rx.try_recv().is_err());
    }

    #[test]
    fn settings_that_cause_drooping_are_only_for_aggressive() {
        let base = measured("base", 100.0).results;
        let mut faster = measured("x", 50.0);
        faster.results.insert(1, Ok(way(0, 50.0, 40.0).metrics));
        let tweak = Tweak { name: "x".into(), note: String::new(), risk: Risk::Low };
        let tested = [(Lever { group: "x", tweak, changes: vec![] }, faster.results)];
        assert!(choose(&tested, &base, Risk::Medium, 0.0).is_empty());
        assert_eq!(choose(&tested, &base, Risk::High, 0.0).len(), 1);
    }
}
