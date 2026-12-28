//! Measures a sliced G-code file: time, material by purpose, and safety problems.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::air::{Air, Checker, MIN_AREA};
use crate::hold::{Hold, Meter, STURDY};
use crate::preview::{Builder, Layer, Preview};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Warning {
    /// Nozzle leaves for a tool change too close to, or below, the printed model.
    Collision,
    /// The prime tower and the model share space on the plate.
    TowerOverlap,
    /// Two parts occupy the same space (normal after rotating without re-arranging).
    PartsOverlap,
    OffBed,
}

impl Warning {
    pub fn text(self) -> &'static str {
        match self {
            Warning::Collision => "tool-change collision risk",
            Warning::TowerOverlap => "prime tower touches model",
            Warning::PartsOverlap => "parts need re-arranging",
            Warning::OffBed => "outside the bed",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Metrics {
    pub seconds: f64,
    pub total_g: f64,
    pub support_g: f64,
    pub tower_g: f64,
    /// Everything printed or purged with filament marked as support material.
    pub special_g: f64,
    /// Parts themselves (not supports) printed in support filament, usually by mistake.
    pub misused_g: f64,
    pub swaps: u32,
    pub warnings: Vec<Warning>,
    /// Missing in runs stored before this was checked.
    #[serde(default)]
    pub air: Option<Air>,
    /// How firmly each part is held, weakest first. Empty in older runs.
    #[serde(default)]
    pub hold: Vec<Hold>,
    /// Support ironing is on, but the slicer left it out. False in runs stored before this was checked.
    #[serde(default)]
    pub not_ironed: bool,
}

impl Metrics {
    /// Plastic printed over air, in mm2.
    pub fn over_air(&self) -> f64 {
        self.air.as_ref().map_or(0.0, |a| a.area)
    }

    /// The least firmly held part, if it may come loose.
    pub fn loose(&self) -> Option<&Hold> {
        self.hold.first().filter(|h| h.score < STURDY)
    }

    /// Parts that count as sturdy only because of their supports.
    pub fn on_supports(&self) -> impl Iterator<Item = &Hold> {
        self.hold.iter().filter(|h| h.score >= STURDY && h.on_supports())
    }

    pub fn droops(&self) -> bool {
        self.over_air() >= MIN_AREA
    }
}

const MIN_CLEARANCE: f64 = 0.5; // mm the nozzle must be above the model at a tool change
const TRAVEL_TOLERANCE: f64 = 0.3;
const TOWER_MARGIN: f64 = 3.0;
const GRID: usize = 500; // 1 mm cells, covering -20..480 mm
const GRID_OFFSET: f64 = 20.0;

fn cell(x: f64, y: f64) -> Option<usize> {
    let (cx, cy) = (x + GRID_OFFSET, y + GRID_OFFSET);
    (cx >= 0.0 && cy >= 0.0 && cx < GRID as f64 && cy < GRID as f64)
        .then(|| cy as usize * GRID + cx as usize)
}

fn numbers(text: &str) -> Vec<f64> {
    text.split([',', ';']).filter_map(|v| v.trim().parse().ok()).collect()
}

pub fn parse_duration(text: &str) -> f64 {
    text.split_whitespace()
        .filter_map(|part| {
            let unit = match part.chars().last()? {
                'd' => 86400.0,
                'h' => 3600.0,
                'm' => 60.0,
                's' => 1.0,
                _ => return None,
            };
            part[..part.len() - 1].parse::<f64>().ok().map(|n| n * unit)
        })
        .sum()
}

#[derive(Clone, Copy, PartialEq)]
enum Purpose {
    Ignore,
    Tower,
    Support,
    Edge, // brim and skirt
    Model,
}

/// Orca gives ironing of supports and of the part the same label. Supports are ironed right after
/// they are printed, so what came before tells them apart.
const SUPPORT_IRONING: &str = "Support ironing";

fn feature_after(before: Purpose, label: &str) -> &str {
    if label == "Ironing" && before == Purpose::Support { SUPPORT_IRONING } else { label }
}

fn purpose(kind: &str) -> Purpose {
    match kind {
        "" | "Custom" => Purpose::Ignore,
        "Prime tower" | "Wipe tower" => Purpose::Tower,
        "Support" | "Support interface" | "Support transition" | SUPPORT_IRONING => Purpose::Support,
        "Brim" | "Skirt" => Purpose::Edge,
        _ => Purpose::Model,
    }
}

/// What a feature contributes to the 3D preview; hidden features (infill) give nothing.
fn preview_layer(kind: &str) -> Option<Layer> {
    match kind {
        "Outer wall" | "Overhang wall" | "Top surface" | "Bottom surface" | "Bridge" | "Ironing"
        | "Gap infill" => Some(Layer::Model),
        "Support interface" | SUPPORT_IRONING => Some(Layer::Interface),
        "Support" | "Support transition" => Some(Layer::Support),
        "Prime tower" | "Wipe tower" => Some(Layer::Tower),
        _ => None,
    }
}

/// Whether support ironing was asked for and left out, although there is an interface to iron.
fn ironing_left_out(setting: Option<&str>, interface: bool, ironing: bool) -> bool {
    setting == Some("1") && interface && !ironing
}

#[derive(Default)]
struct Axes {
    x: Option<f64>,
    y: Option<f64>,
    z: Option<f64>,
    e: Option<f64>,
}

fn axes(code: &str) -> Axes {
    let mut a = Axes::default();
    for word in code.split_ascii_whitespace().skip(1) {
        let Some(value) = word.get(1..).and_then(|v| v.parse::<f64>().ok()) else { continue };
        match word.as_bytes()[0] {
            b'X' => a.x = Some(value),
            b'Y' => a.y = Some(value),
            b'Z' => a.z = Some(value),
            b'E' => a.e = Some(value),
            _ => {}
        }
    }
    a
}

pub fn analyse(text: &str) -> Result<(Metrics, Preview), String> {
    let (mut x, mut y, mut z) = (0.0f64, 0.0f64, None::<f64>);
    let (mut relative, mut e_relative, mut e_pos) = (false, false, 0.0);
    let mut kind = Purpose::Ignore;
    let mut shown: Option<Layer> = None;
    let mut preview = Builder::default();
    let mut air = Checker::default();
    let mut meter = Meter::default();
    let (mut feature, mut width) = ("", 0.42);
    let mut tool: Option<usize> = None;
    let (mut top, mut layer) = (0.0f64, 0u32);
    let mut tower_box: Option<[f64; 4]> = None;
    let (mut unsafe_changes, mut unsafe_travels) = (0u32, 0u32);
    let mut by_object = false;
    let mut used: HashMap<(usize, u8), f64> = HashMap::new();
    let mut settings: HashMap<&str, &str> = HashMap::new();
    let (mut seconds, mut total, mut swaps) = (None, None, None);
    let mut tool_changes = 0;
    let (mut interface, mut ironing) = (false, false);

    let mut objects: HashMap<&str, u16> = HashMap::new();
    let mut object = 0u16;
    let mut footprint = vec![0u8; GRID * GRID]; // 1 = tower, 2 = model/support
    let mut occupied = vec![(0u32, 0u16); GRID * GRID];
    let mut part_hits = 0u32;
    let mut extent = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];

    let near_tower = |b: &Option<[f64; 4]>, px: f64, py: f64| {
        b.is_some_and(|b| {
            px >= b[0] - TOWER_MARGIN && px <= b[2] + TOWER_MARGIN
                && py >= b[1] - TOWER_MARGIN && py <= b[3] + TOWER_MARGIN
        })
    };

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(comment) = line.strip_prefix(';') {
            if let Some(k) = comment.strip_prefix("TYPE:") {
                feature = feature_after(kind, k.trim());
                kind = purpose(feature);
                shown = preview_layer(feature);
            } else if comment.starts_with("LAYER_CHANGE") {
                layer += 1;
                air.end_layer(&mut preview);
            } else if let Some(v) = comment.strip_prefix("WIDTH:").and_then(|v| v.trim().parse().ok()) {
                width = v;
            } else if let Some(v) = comment.strip_prefix("HEIGHT:").and_then(|v| v.trim().parse().ok()) {
                air.height(v);
            } else if let Some(name) = comment.strip_prefix(" printing object ") {
                let next = objects.len() as u16 + 1;
                object = *objects.entry(name).or_insert(next);
            } else if comment.starts_with(" stop printing object") {
                object = 0;
            } else if comment.starts_with(" print_sequence") && comment.contains("by object") {
                by_object = true;
            } else if let Some((key, value)) = comment.split_once('=') {
                let (key, value) = (key.trim(), value.trim());
                match key {
                    "estimated printing time (normal mode)" => seconds = Some(parse_duration(value)),
                    "total filament used [g]" => total = value.parse::<f64>().ok(),
                    "total filament change" => swaps = value.parse::<u32>().ok(),
                    "filament_density" | "filament_diameter" | "filament_is_support" | "printable_area" | "support_ironing" => {
                        settings.insert(key, value);
                    }
                    _ => {}
                }
            }
            continue;
        }

        let code = line.split(';').next().unwrap_or("").trim();
        let command = code.split_ascii_whitespace().next().unwrap_or("");
        match command {
            "G90" => relative = false,
            "G91" => relative = true,
            "M82" => e_relative = false,
            "M83" => e_relative = true,
            "G92" => {
                if let Some(e) = axes(code).e {
                    e_pos = e;
                }
            }
            "G0" | "G1" | "G2" | "G3" => {
                let a = axes(code);
                let (old_x, old_y) = (x, y);
                if relative {
                    x += a.x.unwrap_or(0.0);
                    y += a.y.unwrap_or(0.0);
                    if let Some(dz) = a.z {
                        z = Some(z.unwrap_or(0.0) + dz);
                    }
                } else {
                    x = a.x.unwrap_or(x);
                    y = a.y.unwrap_or(y);
                    z = a.z.or(z);
                }
                let extruded = match a.e {
                    None => 0.0,
                    Some(e) if e_relative => e,
                    Some(e) => {
                        let d = e - e_pos;
                        e_pos = e;
                        d
                    }
                };
                if a.x.is_none() && a.y.is_none() {
                    continue;
                }
                let Some(height) = z else { continue };
                if extruded <= 0.0 {
                    air.travel();
                }
                if extruded > 0.0 {
                    if kind == Purpose::Ignore {
                        continue;
                    }
                    *used.entry((tool.unwrap_or(0), kind as u8)).or_default() += extruded;
                    interface |= feature == "Support interface";
                    ironing |= feature == SUPPORT_IRONING;
                    if kind == Purpose::Tower {
                        let b = tower_box.get_or_insert([x, y, x, y]);
                        *b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
                    } else {
                        top = top.max(height);
                        extent = [
                            extent[0].min(x), extent[1].min(y), extent[2].max(x), extent[3].max(y),
                        ];
                    }
                    if matches!(kind, Purpose::Model | Purpose::Support) {
                        air.line(feature, [old_x, old_y], [x, y], width, height);
                        meter.line(kind == Purpose::Support, object, layer, [old_x, old_y], [x, y], width, height);
                    }
                    if let Some(shown) = shown {
                        preview.line(shown, [old_x, old_y], [x, y], height);
                    }
                    let steps = (((x - old_x).hypot(y - old_y)) / 0.5).ceil().max(1.0) as u32;
                    for i in 0..=steps {
                        let t = i as f64 / steps as f64;
                        let Some(c) = cell(old_x + (x - old_x) * t, old_y + (y - old_y) * t) else {
                            continue;
                        };
                        footprint[c] |= if kind == Purpose::Tower { 1 } else { 2 };
                        if kind == Purpose::Model && object != 0 {
                            let (l, o) = occupied[c];
                            if l == layer && o != object && o != 0 {
                                part_hits += 1;
                            }
                            occupied[c] = (layer, object);
                        }
                    }
                } else if extruded == 0.0 && top > 0.0 && height < top - TRAVEL_TOLERANCE
                    && near_tower(&tower_box, old_x, old_y) && !near_tower(&tower_box, x, y)
                {
                    unsafe_travels += 1;
                }
            }
            _ => {
                if let Some(n) = command.strip_prefix('T').and_then(|n| n.parse::<usize>().ok()) {
                    if tool.is_some_and(|t| t != n) {
                        tool_changes += 1;
                        if top > 0.0 && z.is_some_and(|z| z - top < MIN_CLEARANCE) {
                            unsafe_changes += 1;
                        }
                    }
                    tool = Some(n);
                }
            }
        }
    }

    let seconds = seconds.ok_or("no time estimate in the G-code")?;
    if top == 0.0 {
        return Err("no printing moves recognised in the G-code".into());
    }
    let list = |key: &str| settings.get(key).map(|v| numbers(v)).unwrap_or_default();
    let (density, diameter, is_support) =
        (list("filament_density"), list("filament_diameter"), list("filament_is_support"));
    let grams = |t: usize, mm: f64| {
        let r = diameter.get(t).copied().unwrap_or(1.75) / 2.0;
        mm * std::f64::consts::PI * r * r / 1000.0 * density.get(t).copied().unwrap_or(1.24)
    };
    let sum = |keep: &dyn Fn(usize, u8) -> bool| {
        used.iter().filter(|((t, k), _)| keep(*t, *k)).map(|((t, _), mm)| grams(*t, *mm)).fold(0.0, |a, b| a + b)
    };

    let mut warnings = Vec::new();
    if unsafe_changes > 0 || (unsafe_travels > 0 && !by_object) {
        warnings.push(Warning::Collision);
    }
    if footprint.iter().filter(|c| **c == 3).count() > 3 {
        warnings.push(Warning::TowerOverlap);
    }
    if part_hits > 20 {
        warnings.push(Warning::PartsOverlap);
    }
    if let Some(area) = settings.get("printable_area") {
        let points: Vec<(f64, f64)> = area
            .split(',')
            .filter_map(|p| p.split_once('x'))
            .filter_map(|(a, b)| Some((a.trim().parse().ok()?, b.trim().parse().ok()?)))
            .collect();
        if points.len() > 2 {
            let min = points.iter().fold((f64::MAX, f64::MAX), |m, p| (m.0.min(p.0), m.1.min(p.1)));
            let max = points.iter().fold((f64::MIN, f64::MIN), |m, p| (m.0.max(p.0), m.1.max(p.1)));
            if extent[0] < min.0 - 0.5 || extent[1] < min.1 - 0.5
                || extent[2] > max.0 + 0.5 || extent[3] > max.1 + 0.5
            {
                warnings.push(Warning::OffBed);
            }
        }
    }
    let metrics = Metrics {
        seconds,
        total_g: total.unwrap_or_else(|| sum(&|_, _| true)),
        support_g: sum(&|_, k| k == Purpose::Support as u8),
        tower_g: sum(&|_, k| k == Purpose::Tower as u8),
        special_g: sum(&|t, _| is_support.get(t).is_some_and(|v| *v != 0.0)),
        misused_g: sum(&|t, k| k == Purpose::Model as u8 && is_support.get(t).is_some_and(|v| *v != 0.0)),
        swaps: swaps.unwrap_or(tool_changes),
        warnings,
        air: Some(air.finish(&mut preview)),
        hold: meter.finish(&objects),
        not_ironed: ironing_left_out(settings.get("support_ironing").copied(), interface, ironing),
    };
    Ok((metrics, preview.finish()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(lift: &str, tower_z: &str) -> String {
        format!(
            "M83\nT3\n;LAYER_CHANGE\n;TYPE:Prime tower\nG1 Z{tower_z}\nG1 X10 Y10 E1\nG1 X20 Y20 E1\n\
             ;TYPE:Outer wall\nG1 Z5\nG1 X100 Y100\nG1 X110 Y100 E1\n\
             ;TYPE:Prime tower\nG1 X15 Y15\nG1 Z{tower_z}\nG91\nG1 Z{lift}\nG90\nT1\n\
             ; estimated printing time (normal mode) = 1h 2m 3s\n"
        )
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("1d 4h 29m 49s"), 86400.0 + 16189.0);
    }

    #[test]
    fn low_tower_is_a_collision() {
        let (m, _) = analyse(&sample("1.5", "2")).unwrap();
        assert_eq!(m.warnings, vec![Warning::Collision]);
        assert_eq!((m.seconds, m.swaps), (3723.0, 1));
    }

    #[test]
    fn level_tower_is_safe() {
        assert!(analyse(&sample("1.5", "5")).unwrap().0.warnings.is_empty());
    }

    #[test]
    fn part_in_support_filament_is_reported() {
        // sample() prints the wall with T3, the fourth filament.
        let marked = |list: &str| format!("{}; filament_is_support = {list}\n", sample("1.5", "5"));
        assert!(analyse(&marked("0,0,0,1")).unwrap().0.misused_g > 0.0);
        assert_eq!(analyse(&marked("0,1,0,0")).unwrap().0.misused_g, 0.0);
    }

    #[test]
    fn ironed_supports_are_not_part_of_the_model() {
        // Both are printed with the fourth filament, which is marked as support material.
        let file = |before: &str| {
            format!(
                "M83\nT3\n;LAYER_CHANGE\n;TYPE:{before}\nG1 Z5\nG1 X100 Y100\nG1 X110 Y100 E1\n;TYPE:Ironing\nG1 X100 Y100 E1\n\
                 ; filament_is_support = 0,0,0,1\n; estimated printing time (normal mode) = 1m\n"
            )
        };
        let m = analyse(&file("Support interface")).unwrap().0;
        assert!(m.misused_g == 0.0 && m.support_g > 0.0 && m.hold.is_empty(), "{m:?}");
        let m = analyse(&file("Top surface")).unwrap().0;
        assert!(m.misused_g > 0.0 && m.support_g == 0.0 && m.hold.len() == 1, "{m:?}");
    }

    #[test]
    fn tower_through_model_is_flagged() {
        let text = sample("1.5", "5").replace("X110 Y100 E1", "X10 Y10 E1");
        assert!(analyse(&text).unwrap().0.warnings.contains(&Warning::TowerOverlap));
    }

    #[test]
    fn unsupported_ledge_is_measured() {
        let mut text = "M83\n;LAYER_CHANGE\n;HEIGHT:0.8\n;TYPE:Outer wall\n;WIDTH:0.4\nG1 Z0.8\nG1 X10 Y10\nG1 X20 Y10 E1\n\
             ;LAYER_CHANGE\n;HEIGHT:0.2\nG1 Z1\nG1 X10 Y10\nG1 X20 Y10 E1\n".to_string();
        let end = "; estimated printing time (normal mode) = 1m\n";
        assert!(!analyse(&format!("{text}{end}")).unwrap().0.droops());
        text += ";TYPE:Overhang wall\nG1 X20 Y20 E1\nG1 X30 Y20 E1\n";
        let (m, _) = analyse(&format!("{text}{end}")).unwrap();
        assert!(m.droops() && m.air.unwrap().spots.len() == 1);
    }

    #[test]
    fn support_ironing_that_was_left_out_is_reported() {
        let file = |features: &[&str], setting: &str| {
            let lines: String = features.iter().map(|f| format!(";TYPE:{f}\nG1 X50 Y50\nG1 X60 Y50 E1\n")).collect();
            format!("{}{lines}{setting}", sample("1.5", "5"))
        };
        let left_out = |features: &[&str], setting: &str| analyse(&file(features, setting)).unwrap().0.not_ironed;
        let on = "; support_ironing = 1\n";
        assert!(left_out(&["Support interface"], on));
        assert!(!left_out(&["Support interface", "Ironing"], on));
        assert!(!left_out(&["Support interface", "Ironing", "Ironing"], on));
        assert!(left_out(&["Support interface", "Top surface", "Ironing"], on), "only the part is ironed");
        assert!(!left_out(&["Support interface"], "; support_ironing = 0\n"));
        assert!(!left_out(&["Support interface"], ""), "a slicer without the setting");
        assert!(!left_out(&[], on) && !left_out(&["Support"], on), "nothing to iron");
        assert!(left_out(&["Support interface"], "; support_ironing = 1\n; support_ironing_flow = 10%\n"), "a setting with a longer name");
        let unprinted = file(&["Support interface"], on).replace("X60 Y50 E1", "X60 Y50");
        assert!(!analyse(&unprinted).unwrap().0.not_ironed, "a label without printing");
    }

    #[test]
    fn rejects_files_without_an_estimate() {
        assert!(analyse("G1 X1 Y1 E1\n").is_err());
    }
}

/// Not a check: `GCODE="a.gcode;b.gcode" cargo test measure_files -- --ignored --nocapture`
#[cfg(test)]
#[test]
#[ignore]
fn measure_files() {
    for file in std::env::var("GCODE").unwrap().split(';') {
        let text = std::fs::read(file).unwrap();
        let start = std::time::Instant::now();
        let (m, _) = analyse(&String::from_utf8_lossy(&text)).unwrap();
        println!("{file}: {:.1} mm2 over air, {:.3?}, {} swaps, {:?}, supports not ironed: {}, {:?}",
            m.over_air(), m.hold, m.swaps, m.warnings, m.not_ironed, start.elapsed());
        for s in m.air.unwrap().spots.iter().take(5) {
            println!("    {:.1} mm2 at x{} y{} z{}, up to {} mm out", s.area, s.x, s.y, s.z, s.reach);
        }
    }
}
