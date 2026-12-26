//! Slices variations of a project, measures them and builds recommendations.

use std::collections::{BTreeMap, VecDeque};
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
use crate::orient::{self, Rotation};
use crate::project::{Changes, PlateChanges, Project};
use crate::store::{self, Info, Run};

/// Tree supports come out a little different every time, so the current settings are sliced
/// this many times and improvements no larger than the spread are ignored.
const REPEATS: usize = 3;
const MIN_GAIN: f64 = 0.01;
const MIN_ORIENT_GAIN: f64 = 0.03;
/// How many ways up to slice for each plate, besides the one Orca suggests.
const STANCES: usize = 8;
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

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Report {
    /// The first choice is always the project as it is.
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
}

impl Report {
    pub fn base(&self) -> Option<&Choice> {
        self.choices.first()
    }

    pub fn choice(&self, id: &str) -> Option<&Choice> {
        self.choices.iter().find(|c| c.id == id)
    }

    /// Part placements for the plates this choice turns.
    pub fn placements(&self, choice: &Choice) -> Vec<Rotation> {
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
        if n("support_interface_bottom_layers").is_some_and(|v| v != 0.0) {
            add(Risk::Medium, "bottom", "No bottom interface".into(), "marks where supports stand on the model", &[("support_interface_bottom_layers", "0")]);
        }
        if project.setting("support_on_build_plate_only") == Some("0") {
            add(Risk::High, "plate", "Supports from bed only".into(), "areas above the model get no support", &[("support_on_build_plate_only", "1")]);
        }
        // 0 means "whatever filament is already printing", so supports cause no swaps.
        if base.special_g > 0.0 && n("support_interface_filament").is_some_and(|v| v != 0.0) {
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
        if v >= height + 0.035 && v <= nozzle * 0.7 + 1e-9 {
            add(Risk::High, "layer", format!("Layer height {value}"), "more visible layer lines", &[("layer_height", value)]);
            break;
        }
    }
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

    /// Take the turned version of the given plates.
    fn with(&self, other: &Measured, plates: &[u32]) -> Measured {
        let mut out = self.clone();
        for plate in plates {
            if let (Some(r), Some(p)) = (other.results.get(plate), other.previews.get(plate)) {
                out.insert(*plate, r.clone(), p.clone());
            }
        }
        out
    }

    fn choice(self, id: &str, name: &str) -> Choice {
        Choice {
            id: id.into(), name: name.into(), suggested: false, tweaks: vec![], changes: vec![],
            rotate: vec![], support: PlateChanges::new(), own_filament: vec![], sturdy: false, results: self.results, previews: self.previews,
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

/// A suggestion whose rotation and extra support still have to be decided for each plate.
struct Draft {
    id: String,
    name: String,
    tweaks: Vec<Tweak>,
    changes: Changes,
    /// Nothing may print over air, not even where the current settings already do.
    strict: bool,
    /// Every part must stand sturdily, if there is a way.
    sturdy: bool,
    /// Whether plates may do without support filament to save swaps.
    own_filament: bool,
    plain: Measured,
    turned: Measured,
}

/// One way to print one plate.
#[derive(Clone)]
struct Way {
    turned: bool,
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

    /// The best way among those that neither droop nor stand shakily. Without one, the least bad.
    fn best<'w>(&self, ways: &'w [Way], spread: f64) -> Option<&'w Way> {
        let pick = |keep: &dyn Fn(&Way) -> bool| {
            let best = |turned: bool| {
                ways.iter()
                    .filter(|w| w.turned == turned && keep(w))
                    .min_by(|a, b| self.cost(a).total_cmp(&self.cost(b)))
            };
            match (best(false), best(true)) {
                // Turning has to be clearly worth it.
                (Some(p), Some(t)) if self.cost(t) < self.cost(p) * (1.0 - MIN_ORIENT_GAIN - spread) => Some(t),
                (Some(p), _) => Some(p),
                (None, turned) => turned,
            }
        };
        pick(&|w| self.good(w))
            .or_else(|| pick(&|w| self.supported(w) && firm_enough(&w.metrics.hold, false)))
            .or_else(|| pick(&|w| self.supported(w) && as_firm_as(&w.metrics.hold, &self.base.hold)))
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
    [
        ("support_filament", "0"),
        ("support_interface_filament", "0"),
        ("support_top_z_distance", "0.2"),
        ("support_bottom_z_distance", "0.2"),
        ("support_interface_spacing", "0.5"),
        ("support_bottom_interface_spacing", "0.5"),
    ]
    .map(|(k, v)| (k.into(), v.into()))
    .into()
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
    done: usize,
    total: usize,
}

impl Runner<'_> {
    fn progress(&mut self, name: &str, plate: u32) {
        self.done += 1;
        let text = format!("{name} - plate {plate}");
        let _ = self.events.send(Event::Progress { done: self.done, total: self.total, text });
    }

    /// Slice and measure every variant. `update` runs after each result.
    fn measure(&mut self, variants: &[Variant], mut update: impl FnMut(&[Measured])) -> Result<Vec<Measured>, String> {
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
                update(&measured);
            },
        )?;
        Ok(measured)
    }

    fn turns(&self, sturdy: bool) -> &BTreeMap<u32, Vec<Rotation>> {
        if sturdy { &self.sturdy } else { &self.rotations }
    }

    /// Slice more ways to print some plates and add those without new problems.
    /// Each entry is a draft, the kind of way to add, and the plates.
    fn add_ways(
        &mut self, drafts: &[Draft], ways: &mut [BTreeMap<u32, Vec<Way>>], bases: &BTreeMap<u32, &Metrics>,
        wanted: BTreeMap<(usize, bool, usize, bool), Vec<u32>>, levels: &[Changes],
    ) -> Result<(), String> {
        let mut variants = Vec::new();
        for ((i, turned, level, own), plates) in &wanted {
            let d = &drafts[*i];
            let turns = if *turned { self.turns(d.sturdy).clone() } else { BTreeMap::new() };
            let (turned, own_name) = (if *turned { "-turned" } else { "" }, if *own { "-own" } else { "" });
            variants.push(Variant {
                key: format!("{}-support{level}{own_name}{turned}", d.id),
                name: format!("{}, {}", d.name, if *own { "fewer swaps" } else { "more support" }),
                changes: d.changes.clone(), support: extras(levels, *level, !own_name.is_empty()), turns, plates: plates.clone(),
            });
        }
        self.total = self.done + variants.iter().map(|v| v.plates.len()).sum::<usize>();
        let measured = self.measure(&variants, |_| {})?;
        for ((i, turned, level, own), m) in wanted.into_keys().zip(measured) {
            for (plate, outcome) in m.results {
                let Ok(metrics) = outcome else { continue };
                if safe(&metrics, bases[&plate]) {
                    let preview = m.previews[&plate].clone();
                    ways[i].get_mut(&plate).unwrap().push(Way { turned, level, own, metrics, preview });
                }
            }
        }
        Ok(())
    }

    /// Choose how to print every plate of each draft: which way up, with more support where it
    /// would droop or stand shakily, and without support filament where the swaps are not worth it.
    fn settle(
        &mut self, drafts: Vec<Draft>, base: &Measured, spread: &BTreeMap<u32, f64>,
    ) -> Result<Vec<Choice>, String> {
        let bases: BTreeMap<u32, &Metrics> =
            base.results.iter().filter_map(|(p, o)| Some((*p, o.as_ref().ok()?))).collect();
        let rules = |d: &Draft, plate: &u32| Rules { base: bases[plate], strict: d.strict, sturdy: d.sturdy };
        let mut ways: Vec<BTreeMap<u32, Vec<Way>>> = Vec::new();
        for d in &drafts {
            let mut plates = BTreeMap::new();
            for (plate, b) in &bases {
                let way = |m: &Measured, turned: bool| {
                    let metrics = m.results.get(plate)?.as_ref().ok()?.clone();
                    safe(&metrics, b)
                        .then(|| Way { turned, level: 0, own: false, metrics, preview: m.previews[plate].clone() })
                };
                plates.insert(*plate, way(&d.plain, false).into_iter().chain(way(&d.turned, true)).collect::<Vec<_>>());
            }
            ways.push(plates);
        }

        let levels = support_levels(self.project);
        for level in 0..levels.len() {
            let mut wanted: BTreeMap<_, Vec<u32>> = BTreeMap::new();
            for (i, d) in drafts.iter().enumerate() {
                for (plate, ways) in ways[i].iter().filter(|(p, _)| self.project.stands_alone(**p)) {
                    for w in ways.iter().filter(|w| w.level == level && rules(d, plate).worth_supporting(w, ways)) {
                        wanted.entry((i, w.turned, level + 1, false)).or_default().push(*plate);
                    }
                }
            }
            self.add_ways(&drafts, &mut ways, &bases, wanted, &levels)?;
        }

        // Without support filament, the best way up so far may no longer be the best.
        let mut wanted: BTreeMap<_, Vec<u32>> = BTreeMap::new();
        for (i, d) in drafts.iter().enumerate().filter(|(_, d)| d.own_filament) {
            for (plate, ways) in ways[i].iter().filter(|(p, _)| self.project.stands_alone(**p)) {
                for turned in [false, true] {
                    let same: Vec<Way> = ways.iter().filter(|w| w.turned == turned).cloned().collect();
                    let best = rules(d, plate).best(&same, 0.0);
                    if let Some(w) = best.filter(|w| w.metrics.swaps > 0 && w.metrics.special_g > w.metrics.misused_g + 0.01) {
                        wanted.entry((i, turned, w.level, true)).or_default().push(*plate);
                    }
                }
            }
        }
        self.add_ways(&drafts, &mut ways, &bases, wanted, &levels)?;

        let mut choices = Vec::new();
        for (d, ways) in drafts.into_iter().zip(ways) {
            let mut picked = Measured::default();
            let (mut rotate, mut support, mut own_filament) = (Vec::new(), PlateChanges::new(), Vec::new());
            for (plate, ways) in &ways {
                let noise = spread.get(plate).copied().unwrap_or(0.0);
                let Some(way) = rules(&d, plate).best(ways, noise) else { continue };
                picked.insert(*plate, Ok(way.metrics.clone()), way.preview.clone());
                if way.turned {
                    rotate.push(*plate);
                }
                if way.own {
                    own_filament.push(*plate);
                }
                if way.own || way.level > 0 {
                    support.insert(*plate, extras(&levels, way.level, way.own));
                }
            }
            if picked.results.len() == bases.len() {
                choices.push(Choice {
                    changes: d.changes, tweaks: d.tweaks, rotate, support, own_filament, sturdy: d.sturdy, suggested: true,
                    ..picked.choice(&d.id, &d.name)
                });
            }
        }
        Ok(choices)
    }

    /// Try the slicer's own rotation and the most promising ones from the mesh, and keep the
    /// quickest and the sturdiest for each plate. Returns the plates that could not be tested.
    fn find_rotations(&mut self, base: &Measured, fix: &Changes) -> Result<Vec<u32>, String> {
        let (orca, cancel, project) = (self.orca, self.cancel, self.project);
        let bases: BTreeMap<u32, &Metrics> =
            base.results.iter().filter_map(|(p, o)| Some((*p, o.as_ref().ok()?))).collect();
        let work = tempfile::Builder::new().prefix("orca_opt_").tempdir().map_err(|e| e.to_string())?;
        let file = work.path().join("p.3mf");
        project.slicing_copy(&file, &vec![], &PlateChanges::new(), &[])?;
        let angle = project.number("support_threshold_angle").unwrap_or(0.0);
        let mut unknown = Vec::new();
        let mut sets: Vec<BTreeMap<u32, Vec<Rotation>>> = vec![BTreeMap::new(); STANCES + 1];
        let mut tries: BTreeMap<u32, Vec<Tries>> = BTreeMap::new();
        parallel(
            bases.keys().copied().collect(), self.threads, cancel,
            |plate| -> Result<Vec<Tries>, String> {
                let parts = project.parts(*plate)?;
                let sliced = slice(orca, &file, *plate, true, cancel)?;
                let directions = orient::read_directions(&sliced.log);
                let reported = directions.len() == parts.len();
                Ok(parts
                    .iter()
                    .enumerate()
                    .map(|(n, part)| {
                        let ups = orient::stances(part, angle, STANCES);
                        let mut turns: Vec<_> = ups.iter().map(|(up, cost)| (orient::rotate(part, *up), *cost)).collect();
                        // Without a mesh there is nothing to try, and the slots still have to line up.
                        turns.resize(STANCES, turns.last().cloned().unwrap_or((None, 1.0)));
                        let suggested = if reported { orient::rotate(part, directions[n]) } else { None };
                        turns.push((suggested, 1.0));
                        Tries { name: part.name.clone(), turns }
                    })
                    .collect())
            },
            |plate, result| {
                match result {
                    Ok(parts) => {
                        let mut seen: Vec<String> = Vec::new();
                        for (n, set) in sets.iter_mut().enumerate() {
                            // A plate with several parts turns each to its own nth best.
                            let turns: Vec<Rotation> = parts.iter().filter_map(|p| p.turns[n].0.clone()).collect();
                            let key = format!("{turns:?}");
                            if !turns.is_empty() && !seen.contains(&key) {
                                set.insert(plate, turns);
                            }
                            seen.push(key);
                        }
                        tries.insert(plate, parts);
                    }
                    Err(_) => unknown.push(plate),
                }
                self.progress("Looking for better rotations", plate);
            },
        )?;
        let mut tested = self.try_rotations(sets.into_iter().enumerate().collect(), fix)?;

        // Parts rarely all stand well in the same attempt, so combine the best way up of each.
        let mut mixed = vec![BTreeMap::new(); 2];
        for (plate, parts) in tries.iter().filter(|(_, parts)| parts.len() > 1) {
            let mut results: Vec<Vec<Hold>> = vec![vec![]; STANCES + 1];
            for (n, _, m) in tested.iter().filter(|t| t.1.contains_key(plate)) {
                if let Some(Ok(m)) = m.results.get(plate) {
                    results[*n] = m.hold.clone();
                }
            }
            for (set, sturdy) in mixed.iter_mut().zip([true, false]) {
                if let Some(turns) = mix(parts, &results, &bases[plate].hold, sturdy) {
                    if !tested.iter().any(|(_, t, _)| t.get(plate).is_some_and(|t| format!("{t:?}") == format!("{turns:?}"))) {
                        set.insert(*plate, turns);
                    }
                }
            }
        }
        tested.extend(self.try_rotations((STANCES + 1..).zip(mixed).collect(), fix)?);

        for (plate, b) in bases {
            let tried: Vec<(&Metrics, &Vec<Rotation>)> = tested
                .iter()
                .filter_map(|(_, turns, m)| Some((m.results.get(&plate)?.as_ref().ok()?, turns.get(&plate)?)))
                .filter(|(m, _)| safe(m, b) && !more_air(m, b))
                .collect();
            let best = |keep: &dyn Fn(&Metrics) -> bool, caution: f64| {
                tried
                    .iter()
                    .filter(|(m, _)| keep(m))
                    .min_by(|x, y| risky_score(x.0, b, caution).total_cmp(&risky_score(y.0, b, caution)))
                    .map(|t| t.1.clone())
            };
            let quick = best(&|m| firm_enough(&m.hold, false), DARING)
                .or_else(|| best(&|m| as_firm_as(&m.hold, &b.hold), DARING));
            let sturdy = best(&|m| m.hold.iter().all(|h| h.score >= STURDY * MARGIN), 1.0)
                .or_else(|| best(&|m| firm_enough(&m.hold, true), 1.0))
                .or_else(|| best(&|m| firm_enough(&m.hold, false), 1.0));
            // Both or neither, so that every option knows which plates can be turned.
            if let Some(quick) = quick {
                self.sturdy.insert(plate, sturdy.unwrap_or(quick.clone()));
                self.rotations.insert(plate, quick);
            }
        }
        Ok(unknown)
    }

    /// Slice sets of rotations, each with its number. Compared with full support, so that
    /// a rotation does not look good because it droops.
    #[allow(clippy::type_complexity)]
    fn try_rotations(
        &mut self, sets: Vec<(usize, BTreeMap<u32, Vec<Rotation>>)>, fix: &Changes,
    ) -> Result<Vec<(usize, BTreeMap<u32, Vec<Rotation>>, Measured)>, String> {
        let levels = support_levels(self.project);
        let mut variants = Vec::new();
        let mut numbers = Vec::new();
        for (n, turns) in sets {
            let (alone, shared): (Vec<u32>, Vec<u32>) = turns.keys().partition(|p| self.project.stands_alone(**p));
            for (part, plates, level) in [("a", alone, levels.len()), ("b", shared, 0)] {
                if !plates.is_empty() {
                    numbers.push(n);
                    variants.push(Variant {
                        key: format!("stance{n}{part}"), name: format!("Rotation {}", n + 1), changes: fix.clone(),
                        support: extras(&levels, level, false), turns: turns.clone(), plates,
                    });
                }
            }
        }
        self.total = self.done + variants.iter().map(|v| v.plates.len()).sum::<usize>();
        let measured = self.measure(&variants, |_| {})?;
        for v in &variants {
            for plate in &v.plates {
                let _ = std::fs::remove_file(store::preview_path(self.folder, &format!("{}-{plate}", v.key)));
            }
        }
        Ok(numbers.into_iter().zip(variants).zip(measured).map(|((n, v), m)| (n, v.turns, m)).collect())
    }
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
        // Its score, and how much its cost counts because of how it stands.
        let score = |list: &[Hold]| {
            let h = list.iter().find(|h| h.name() == part.name)?;
            Some((h.score, 1.0 + shakiness(std::slice::from_ref(h)) * if sturdy { 1.0 } else { DARING }))
        };
        let stay = score(now).map(|(s, more)| (&None, more, s));
        let turned = part.turns.iter().zip(results).filter_map(|((turn, cost), r)| {
            let (s, more) = score(r)?;
            Some((turn, *cost * more, s))
        });
        let all: Vec<(&Option<Rotation>, f64, f64)> = stay.into_iter().chain(turned).collect();
        let cheapest = all.iter().filter(|t| t.2 >= least).min_by(|a, b| a.1.total_cmp(&b.1));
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

/// Test the project in `run` and keep its report up to date.
fn optimise(
    run: &mut Run, project: &Project, orca: &Path, threads: usize, cancel: &AtomicBool, events: &Sender<Event>,
) -> Result<(), String> {
    let plates = run.info.plates.clone();
    let folder = run.folder.clone();
    let mut runner = Runner {
        project, orca, threads, cancel, events, folder: &folder,
        rotations: BTreeMap::new(), sturdy: BTreeMap::new(), done: 0, total: plates.len() * 32,
    };
    let _ = events.send(Event::Progress { done: 0, total: runner.total, text: "Current settings".into() });

    // 1. The project as it is.
    let none = BTreeMap::new();
    let variant = |key: &str, name: &str, changes: Changes, turns: &BTreeMap<u32, Vec<Rotation>>, plates: &[u32]| Variant {
        key: key.into(), name: name.into(), changes, support: vec![], turns: turns.clone(), plates: plates.to_vec(),
    };
    let repeats: Vec<Variant> = (0..REPEATS)
        .map(|i| variant(&format!("{BASE}{i}"), "Current settings", vec![], &none, &plates))
        .collect();
    let (first, spread, noise) = typical(&runner.measure(&repeats, |_| {})?);
    run.info.report.noise = noise;
    let mut base = Measured::default();
    for (plate, outcome) in first.results {
        match outcome {
            Ok(m) => base.insert(plate, Ok(m), first.previews[&plate].clone()),
            Err(e) => run.info.report.skipped.push((plate, e)),
        }
    }
    if base.results.is_empty() {
        let reason = run.info.report.skipped.first().map(|s| s.1.clone()).unwrap_or_default();
        return Err(format!("None of the plates could be sliced: {reason}"));
    }
    let plates: Vec<u32> = base.results.keys().copied().collect();
    let base_total = totals(&base.results)?;
    let base_choice = base.clone().choice(BASE, "Current settings");
    run.info.report.choices = vec![base_choice.clone()];
    let _ = events.send(Event::Update(Box::new(run.clone())));

    // A lagging prime tower can crash the print, so every suggestion turns that option off.
    let tower_fix = project.setting("wipe_tower_no_sparse_layers") == Some("1");
    run.info.report.tower_fix = tower_fix;
    let fix: Changes =
        if tower_fix { vec![("wipe_tower_no_sparse_layers".into(), "0".into())] } else { vec![] };
    let with_fix = |changes: &Changes| fix.iter().chain(changes).cloned().collect::<Changes>();

    // 2. The best ways up for each plate.
    run.info.report.no_rotation = runner.find_rotations(&base, &fix)?;
    run.info.report.rotations = runner.rotations.clone();
    run.info.report.sturdy_rotations = runner.sturdy.clone();
    let turnable: Vec<u32> = runner.rotations.keys().copied().collect();

    // 3. The tower fix, rotation, and each setting on its own.
    let candidates = levers(project, &base_total);
    let mut variants = Vec::new();
    if tower_fix {
        variants.push(variant("safe", "Safe prime tower", fix.clone(), &none, &plates));
    }
    let turned_slot = variants.len();
    variants.push(variant("turned", "Rotated", fix.clone(), &runner.sturdy, &turnable));
    for (i, l) in candidates.iter().enumerate() {
        variants.push(variant(&format!("lever{i}"), &l.tweak.name, with_fix(&l.changes), &none, &plates));
    }
    let count = |v: &[Variant]| v.iter().map(|v| v.plates.len()).sum::<usize>();
    runner.total = runner.done + count(&variants) + 3 * (plates.len() + turnable.len());

    let single_choices = |measured: &[Measured]| {
        let mut list = vec![base_choice.clone()];
        let plain = if tower_fix {
            list.push(Choice { changes: fix.clone(), ..measured[0].clone().choice("safe", "Safe prime tower") });
            &measured[0]
        } else {
            &base
        };
        if !turnable.is_empty() && measured[turned_slot].results.len() == turnable.len() {
            let all = plain.with(&measured[turned_slot], &turnable);
            list.push(Choice {
                changes: fix.clone(), rotate: turnable.clone(), sturdy: true, ..all.choice("turned", "Rotate every plate")
            });
        }
        for (i, l) in candidates.iter().enumerate() {
            list.push(Choice {
                changes: with_fix(&l.changes),
                tweaks: vec![l.tweak.clone()],
                ..measured[turned_slot + 1 + i].clone().choice(&format!("lever{i}"), &l.tweak.name)
            });
        }
        list
    };
    let measured = runner.measure(&variants, |partial| {
        run.info.report.choices = single_choices(partial);
        let _ = events.send(Event::Update(Box::new(run.clone())));
    })?;
    run.info.report.choices = single_choices(&measured);
    let plain = if tower_fix { &measured[0] } else { &base };
    let turned = &measured[turned_slot];
    let tested: Vec<(Lever, PlateResults)> = candidates
        .iter()
        .cloned()
        .zip(measured[turned_slot + 1..].iter().map(|m| m.results.clone()))
        .collect();

    // 4. Combinations, as placed and turned.
    let mut plans: Vec<(&str, Vec<Lever>)> = Vec::new();
    for (title, limit) in [("Careful", Risk::Low), ("Balanced", Risk::Medium), ("Aggressive", Risk::High)] {
        let chosen = choose(&tested, &base.results, limit, noise);
        let names = |list: &[Lever]| list.iter().map(|l| l.tweak.name.clone()).collect::<Vec<_>>();
        // Even without a setting worth changing, a careful option can fix what droops now.
        let useful = !chosen.is_empty() || (limit == Risk::Low && (base_total.droops() || base_total.loose().is_some()));
        if useful && !plans.iter().any(|p| names(&p.1) == names(&chosen)) {
            plans.push((title, chosen));
        }
    }
    let changes: Vec<Changes> =
        plans.iter().map(|(_, l)| with_fix(&l.iter().flat_map(|l| l.changes.clone()).collect())).collect();
    let mut variants = Vec::new();
    for (i, (title, _)) in plans.iter().enumerate() {
        variants.push(variant(&format!("plan{i}"), title, changes[i].clone(), &none, &plates));
        variants.push(variant(&format!("plan{i}-turned"), &format!("{title}, rotated"), changes[i].clone(), runner.turns(*title != "Aggressive"), &turnable));
    }
    runner.total = runner.done + count(&variants);
    let combined = runner.measure(&variants, |_| {})?;

    // 5. For each plate the best way up, with more support where something would droop.
    let mut drafts = vec![Draft {
        id: "rotate".into(), name: "Rotate only".into(), tweaks: vec![], changes: fix.clone(), strict: false,
        sturdy: true, own_filament: false,
        plain: plain.clone(), turned: turned.clone(),
    }];
    for (i, ((title, levers), changes)) in plans.into_iter().zip(changes).enumerate() {
        let (plain, turned) = (&combined[i * 2], &combined[i * 2 + 1]);
        if !acceptable(&plain.results, &base.results) {
            continue; // the combination introduced a failure or safety problem
        }
        drafts.push(Draft {
            id: title.to_lowercase(), name: title.into(), tweaks: levers.into_iter().map(|l| l.tweak).collect(),
            changes, strict: title == "Careful", own_filament: title != "Careful",
            sturdy: title != "Aggressive", plain: plain.clone(), turned: turned.clone(),
        });
    }
    let mut suggestions = runner.settle(drafts, &base, &spread)?;
    suggestions.retain_mut(|c| {
        if c.id == "rotate" && c.rotate.is_empty() {
            (c.id, c.name) = ("tower".into(), "Safe tower only".into());
            return tower_fix;
        }
        true
    });
    // A careful option without settings of its own may turn out the same as only rotating.
    if let [first, second, ..] = &suggestions[..] {
        if second.tweaks.is_empty() && (&first.rotate, &first.support) == (&second.rotate, &second.support) {
            suggestions.remove(1);
        }
    }
    run.info.report.choices.extend(suggestions);
    Ok(())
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

fn run_optimise(
    file: &Path, plates: Vec<u32>, orca: &Path, threads: usize, cancel: &AtomicBool, events: &Sender<Event>,
) -> Result<String, String> {
    let folder = store::new_folder()?;
    let mut run = Run {
        folder: folder.clone(),
        info: Info {
            project: file.to_path_buf(),
            created: chrono::Local::now().format("%b %-d, %Y  %H:%M").to_string(),
            plates,
            report: Report::default(),
        },
    };
    let mut attempt = || {
        // Work on a copy, so the run can be repeated even if the original changes later.
        std::fs::copy(file, run.project_copy()).map_err(|e| format!("Cannot copy the project: {e}"))?;
        let project = Project::load(&run.project_copy())?;
        optimise(&mut run, &project, orca, threads, cancel, events)?;
        save_thumbnail(&run);
        run.save().map_err(|e| format!("Cannot store this run: {e}"))?;
        let _ = events.send(Event::Update(Box::new(run.clone())));
        Ok(match run.info.report.choices.iter().any(|c| c.suggested) {
            true => String::new(),
            false => "Finished. Nothing tested was a worthwhile improvement on your current settings.".into(),
        })
    };
    let result = attempt();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&folder);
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
    let (mut saved, mut problems, mut over_air, mut loose, mut done) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), 0);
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
            let loose = metrics.loose().map(|_| format!("plate {plate}"));
            Ok((path.file_name().unwrap_or_default().to_string_lossy().into_owned(), droops, loose))
        },
        |plate, result| {
            done += 1;
            let _ = events.send(Event::Progress { done, total, text: format!("{} - plate {plate}", choice.name) });
            match result {
                Ok((name, droops, l)) => {
                    saved.push(name);
                    loose.extend(l);
                    over_air.extend(droops);
                }
                Err(e) => problems.push(format!("Plate {plate}: {e}")),
            }
        },
    )?;
    if !problems.is_empty() {
        if !saved.is_empty() {
            problems.push(format!("Saved: {}", saved.join(", ")));
        }
        return Err(problems.join("\n"));
    }
    let mut note = if over_air.is_empty() { String::new() } else {
        format!(" Some of it prints over air and may droop: {}.", over_air.join(", "))
    };
    if !loose.is_empty() {
        note += &format!(" Parts may come loose on {}.", loose.join(", "));
    }
    if project.has_scripts() {
        note += " The project's post-processing scripts were not run.";
    }
    Ok(format!("Saved {} in {}.{note} Check it in Orca's preview before printing.", saved.join(", "), target.display()))
}

fn in_background(events: Sender<Event>, work: impl FnOnce(&Sender<Event>) -> Result<String, String> + Send + 'static) {
    std::thread::spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&events)))
            .unwrap_or_else(|_| Err("Stopped because of an internal error.".into()));
        let _ = events.send(Event::Finished(result));
    });
}

pub fn start(
    file: PathBuf, plates: Vec<u32>, orca: PathBuf, threads: usize, cancel: Arc<AtomicBool>, events: Sender<Event>,
) {
    in_background(events, move |e| run_optimise(&file, plates, &orca, threads, &cancel, e));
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

    fn way(turned: bool, level: usize, seconds: f64, area: f64) -> Way {
        let air = Some(Air { area, ..Default::default() });
        Way { turned, level, own: false, metrics: Metrics { seconds, air, ..Default::default() }, preview: String::new() }
    }

    fn picked(ways: &[Way], base_air: f64, strict: bool, spread: f64) -> (bool, usize) {
        let base = way(false, 0, 100.0, base_air).metrics;
        let w = Rules { base: &base, strict, sturdy: false }.best(ways, spread).unwrap();
        (w.turned, w.level)
    }

    #[test]
    fn only_clearly_better_plates_are_turned() {
        let ways = [way(false, 0, 100.0, 0.0), way(true, 0, 90.0, 0.0)];
        assert_eq!(picked(&ways, 0.0, false, 0.0), (true, 0));
        assert_eq!(picked(&ways, 0.0, false, 0.08), (false, 0));
        assert_eq!(picked(&[way(false, 0, 90.0, 0.0), way(true, 0, 100.0, 0.0)], 0.0, false, 0.0), (false, 0));
    }

    #[test]
    fn a_way_that_droops_loses_to_one_with_support() {
        let ways = [way(false, 0, 100.0, 0.0), way(true, 0, 40.0, 50.0), way(true, 1, 60.0, 0.0)];
        assert_eq!(picked(&ways, 0.0, false, 0.0), (true, 1));
        assert_eq!(picked(&ways[..2], 0.0, false, 0.0), (false, 0));
    }

    #[test]
    fn only_strict_options_fix_what_already_droops() {
        let ways = [way(false, 0, 90.0, 50.0), way(false, 1, 150.0, 0.0)];
        assert_eq!(picked(&ways, 50.0, false, 0.0), (false, 0));
        assert_eq!(picked(&ways, 50.0, true, 0.0), (false, 1));
        // When nothing helps, the least drooping way is kept.
        assert_eq!(picked(&[way(false, 0, 90.0, 50.0), way(false, 1, 95.0, 20.0)], 50.0, true, 0.0), (false, 1));
    }

    #[test]
    fn support_is_only_tried_where_it_can_help() {
        let base = way(false, 0, 100.0, 0.0).metrics;
        let (fine, fast, slow) = (way(false, 0, 100.0, 0.0), way(true, 0, 40.0, 50.0), way(true, 0, 120.0, 50.0));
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
        let base = held(way(false, 0, 100.0, 0.0), 1.4).metrics;
        let sturdy = held(way(false, 0, 80.0, 0.0), 1.2);
        let middling = held(way(true, 0, 65.0, 0.0), 0.6);
        let loose = held(way(true, 0, 30.0, 0.0), 0.25); // like the print that failed
        let ways = [sturdy.clone(), middling, loose.clone()];
        let pick = |sturdy| Rules { base: &base, strict: false, sturdy }.best(&ways, 0.0).unwrap().metrics.seconds;
        assert_eq!((pick(true), pick(false)), (80.0, 65.0));
        // Current settings that are as bad are no excuse.
        let failed = loose.metrics.clone();
        let rules = Rules { base: &failed, strict: false, sturdy: false };
        assert_eq!(rules.best(&ways, 0.0).unwrap().metrics.seconds, 65.0);
        // Rather shaky than nothing, if there is no other way.
        assert!(Rules { base: &base, strict: false, sturdy: true }.best(&[loose], 0.0).is_some());
    }

    #[test]
    fn the_best_way_up_of_each_part_is_combined() {
        let turn = |t: &str| Some(Rotation { item: 0, transform: t.into() });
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
        let base = way(false, 0, 100.0, 0.0).metrics;
        let rules = Rules { base: &base, strict: false, sturdy: false };
        let own = |seconds| Way { own: true, ..way(false, 0, seconds, 0.0) };
        assert!(!rules.best(&[way(false, 0, 100.0, 0.0), own(95.0)], 0.0).unwrap().own);
        assert!(rules.best(&[way(false, 0, 100.0, 0.0), own(80.0)], 0.0).unwrap().own);
    }

    #[test]
    fn swaps_count_even_at_the_same_time_and_material() {
        let m = |swaps| Metrics { seconds: 100.0, support_g: 1.0, swaps, ..Default::default() };
        assert!(score(&m(10), &m(100)) < score(&m(100), &m(100)));
        assert!((score(&m(100), &m(100)) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn careful_uses_the_sturdy_rotation() {
        let turn = |t: &str| vec![Rotation { item: 0, transform: t.into() }];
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

    #[test]
    fn settings_that_cause_drooping_are_only_for_aggressive() {
        let base = measured("base", 100.0).results;
        let mut faster = measured("x", 50.0);
        faster.results.insert(1, Ok(way(false, 0, 50.0, 40.0).metrics));
        let tweak = Tweak { name: "x".into(), note: String::new(), risk: Risk::Low };
        let tested = [(Lever { group: "x", tweak, changes: vec![] }, faster.results)];
        assert!(choose(&tested, &base, Risk::Medium, 0.0).is_empty());
        assert_eq!(choose(&tested, &base, Risk::High, 0.0).len(), 1);
    }
}
