//! What the user picks before a test: settings that everything is then sliced with, and that no
//! option changes again.

use serde::{Deserialize, Serialize};

use crate::project::{Changes, Project};

/// Layer heights to pick from, in mm. Snapmaker has a profile for each on the U1 with a 0.4 nozzle.
pub const LAYER_HEIGHTS: [f64; 6] = [0.08, 0.12, 0.16, 0.20, 0.24, 0.28];
/// The thickest layer, as a share of the nozzle's width. Thicker ones do not bond well.
pub const THICKEST: f64 = 0.7;
/// For comparing millimetres that were written as text.
const CLOSE: f64 = 1e-6;

const INTERFACE: &str = "support_interface_filament";
pub const TOP_GAP: &str = "support_top_z_distance";
const LAYER: &str = "layer_height";
pub const BOTTOM_GAP: &str = "support_bottom_z_distance";
pub const BOTTOM_LAYERS: &str = "support_interface_bottom_layers";
const TOP_LAYERS: &str = "support_interface_top_layers";
/// The least space, in mm, under a support that stands on the part without an interface. Next to no
/// support touched the part in the slices tried with it, which had layers up to `TESTED_LAYER`.
pub const LEAST_BOTTOM_GAP: f64 = 0.2;
/// In mm. The slicer makes gaps out of whole layers, so with thicker ones the gap has to be a full layer.
pub const TESTED_LAYER: f64 = 0.28;

/// The space between a support and the part.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Gap {
    /// Touching, for support filament that comes off by itself.
    Zero,
    /// Far enough to break off supports made of the part's own plastic.
    Break,
}

impl Gap {
    pub const ALL: [Gap; 2] = [Gap::Zero, Gap::Break];

    pub fn label(self) -> &'static str {
        match self {
            Gap::Zero => "Z=0",
            Gap::Break => "0.2 mm gap",
        }
    }

    /// The distance in mm, and the spacing of the interface lines that goes with it. Zero is what
    /// the user's own "z=0" profiles in Orca have.
    fn values(self) -> (&'static str, &'static str) {
        match self {
            Gap::Zero => ("0", "0"),
            Gap::Break => ("0.2", "0.5"),
        }
    }

    pub fn changes(self) -> Changes {
        let (distance, spacing) = self.values();
        [
            (TOP_GAP, distance),
            (BOTTOM_GAP, distance),
            ("support_interface_spacing", spacing),
            ("support_bottom_interface_spacing", spacing),
        ]
        .map(|(k, v)| (k.into(), v.into()))
        .into()
    }
}

/// None leaves a setting as it is in the project.
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Preset {
    /// The filament where supports touch the part, counted from 1.
    pub interface: Option<u32>,
    pub gap: Option<Gap>,
    /// In mm.
    pub layer: Option<f64>,
}

impl Preset {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// What was picked, in a few words.
    pub fn text(&self) -> String {
        let interface = self.interface.map(|n| format!("interface filament {n}"));
        let layer = self.layer.map(|h| format!("{h:.2} mm layers"));
        [interface, self.gap.map(|g| g.label().into()), layer].into_iter().flatten().collect::<Vec<_>>().join(", ")
    }

    /// Every setting that was picked, also where the project already has that value.
    pub fn pinned(&self) -> Changes {
        let mut list = Changes::new();
        list.extend(self.interface.map(|n| (INTERFACE.into(), n.to_string())));
        list.extend(self.gap.into_iter().flat_map(Gap::changes));
        list.extend(self.layer.map(|h| (LAYER.into(), format!("{h:.2}"))));
        list
    }

    /// What has to change in this project, or why it can't.
    pub fn changes(&self, project: &Project) -> Result<Changes, String> {
        if let Some(n) = self.interface {
            if !project.filaments().iter().any(|f| f.number == n) {
                return Err(format!("This project has no filament {n}. Pick another one under Options."));
            }
        }
        if let Some(h) = self.layer {
            if !layer_heights(project).contains(&h) {
                return Err(format!("Layers of {h:.2} mm do not suit this printer's nozzle. Pick another height under Options."));
            }
        }
        Ok(self.pinned().into_iter().filter(|(k, v)| !has(project, k, v)).collect())
    }

    /// Whether these changes leave what was picked alone.
    pub fn allows(&self, changes: &Changes) -> bool {
        let pinned = self.pinned();
        changes.iter().all(|(key, value)| pinned.iter().all(|(k, v)| k != key || same(v, value)))
    }

    /// What the user should know before printing this project with these settings.
    pub fn notes(&self, project: &Project) -> Vec<String> {
        let mut list: Vec<String> = self.fusing(project).into_iter().collect();
        for (picked, key, what) in [
            (self.interface.is_some(), INTERFACE, "support interface filament"),
            (self.gap.is_some(), TOP_GAP, "support gap"),
            (self.layer.is_some(), LAYER, "layer height"),
        ] {
            let parts = project.parts_with_own(key);
            if picked && !parts.is_empty() {
                list.push(format!("{}: this part has its own {what} in the project, which stays as it is.", parts.join(", ")));
            }
        }
        if self.layer.is_some() && project.layers_vary {
            list.push("Some layer heights in this project vary along a part. Those stay as they are.".into());
        }
        list
    }

    /// A warning when supports touch the part in a plastic that may not let go of it.
    fn fusing(&self, project: &Project) -> Option<String> {
        let used = project.with(&self.pinned());
        let supported = project.setting("enable_support") == Some("1") || !project.parts_with_own("enable_support").is_empty();
        if !supported || used.number(TOP_GAP)?.abs() > CLOSE {
            return None;
        }
        let interface = used.number(INTERFACE).unwrap_or(0.0) as u32;
        let what = match project.filaments().into_iter().find(|f| f.number == interface) {
            Some(f) if f.support => return None,
            Some(f) => format!("Filament {interface} ({}) is not marked as support material in Orca", f.kind),
            None => "Supports use the part's own filament".into(),
        };
        Some(format!("{what}, and with Z=0 there is no gap. Supports may fuse to the part and tear it when you \
            remove them. Pick a support filament or the {} instead.", Gap::Break.label()))
    }
}

/// The least space under a support without an interface, in mm, for this layer height.
pub fn least_bottom_gap(layer: f64) -> f64 {
    if layer <= TESTED_LAYER + CLOSE { LEAST_BOTTOM_GAP } else { layer }
}

/// The thickest layers in this project in mm, also of parts that have their own.
pub fn thickest_layer(project: &Project) -> f64 {
    project.setting(LAYER).into_iter().chain(project.own_values(LAYER)).filter_map(|v| v.parse().ok()).fold(0.0, f64::max)
}

/// Whether some layers are so thick that a gap of 0.2 mm may disappear.
pub fn too_thick_for_a_gap(project: &Project) -> bool {
    thickest_layer(project) > TESTED_LAYER + CLOSE
}

/// Whether supports that stand on a part touch it with neither an interface nor a gap in between,
/// given how to look up the settings that part is sliced with.
pub fn touches_below<'a>(setting: impl Fn(&str) -> Option<&'a str>) -> bool {
    let number = |key: &str| setting(key)?.parse::<f64>().ok();
    // Less than none means as many as on top.
    let layers = number(BOTTOM_LAYERS).and_then(|n| if n < 0.0 { number(TOP_LAYERS) } else { Some(n) });
    let least = least_bottom_gap(number(LAYER).unwrap_or(0.0));
    setting("enable_support") == Some("1")
        && setting("support_on_build_plate_only") != Some("1")
        && layers.is_some_and(|n| n < CLOSE)
        && number(BOTTOM_GAP).unwrap_or(0.0) < least - CLOSE
}

/// The layer heights that this project's printer can do with every nozzle it has.
pub fn layer_heights(project: &Project) -> Vec<f64> {
    // Orca writes 0 for a limit that is not set.
    let limits = |key: &str| project.list(key).into_iter().filter_map(|v| v.parse::<f64>().ok()).filter(|v| *v > 0.0);
    let nozzle = limits("nozzle_diameter").reduce(f64::min).unwrap_or(0.4);
    let most = limits("max_layer_height").fold(nozzle * THICKEST, f64::min);
    let least = limits("min_layer_height").fold(0.0, f64::max);
    LAYER_HEIGHTS.into_iter().filter(|h| *h >= least - CLOSE && *h <= most + CLOSE).collect()
}

fn has(project: &Project, key: &str, value: &str) -> bool {
    let now = project.list(key);
    !now.is_empty() && now.iter().all(|v| same(v, value))
}

/// Whether two values are the same, however the number is written.
fn same(a: &str, b: &str) -> bool {
    match (a.parse::<f64>(), b.parse::<f64>()) {
        (Ok(a), Ok(b)) => (a - b).abs() < CLOSE,
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::sample::{project, project_with};

    /// Four filaments, of which the second is for supports, and supports that touch the part.
    const FOUR: &str = r##"{"enable_support": "1", "support_interface_filament": "2", "support_top_z_distance": "0",
        "support_bottom_z_distance": "0", "support_interface_spacing": "0", "support_bottom_interface_spacing": "0",
        "layer_height": "0.2", "nozzle_diameter": ["0.4", "0.4", "0.4", "0.4"], "filament_type": ["PLA", "PLA", "PETG", "PLA"],
        "filament_is_support": ["0", "1", "0", "0"]}"##;

    fn interface(n: u32) -> Preset {
        Preset { interface: Some(n), ..Default::default() }
    }

    fn gap(gap: Gap) -> Preset {
        Preset { gap: Some(gap), ..Default::default() }
    }

    fn layer(h: f64) -> Preset {
        Preset { layer: Some(h), ..Default::default() }
    }

    #[test]
    fn nothing_picked_changes_nothing() {
        let preset = Preset::default();
        assert!(preset.is_empty() && preset.text().is_empty());
        assert!(preset.changes(&project("{}")).unwrap().is_empty() && preset.notes(&project("{}")).is_empty());
        assert!(preset.allows(&vec![(LAYER.into(), "0.28".into())]));
    }

    #[test]
    fn only_filaments_of_the_project_can_be_picked() {
        let p = project(FOUR);
        let last = p.filaments().len() as u32;
        assert_eq!(interface(last).changes(&p).unwrap(), [(INTERFACE.to_string(), last.to_string())]);
        assert!(interface(1).changes(&p).is_ok());
        for n in [0, last + 1] {
            assert!(interface(n).changes(&p).unwrap_err().contains(&format!("no filament {n}")));
        }
        assert!(interface(1).changes(&project("{}")).is_err(), "a project that does not list its filaments");
        assert!(interface(1).changes(&project(r#"{"filament_type": ["PLA"]}"#)).is_ok(), "one filament");
    }

    #[test]
    fn values_the_project_already_has_are_pinned_but_not_changed() {
        let p = project(FOUR);
        let picked = Preset { interface: Some(2), gap: Some(Gap::Zero), layer: Some(0.20) };
        assert!(picked.changes(&p).unwrap().is_empty());
        assert_eq!(picked.pinned().len(), 6);
        assert_eq!(gap(Gap::Break).changes(&p).unwrap(), Gap::Break.changes());
        // Also when it is written as a list. Every entry has to be the same.
        let listed = |v: &str| project(&format!(r#"{{"layer_height": {v}}}"#));
        assert!(layer(0.20).changes(&listed(r#"["0.2", "0.20"]"#)).unwrap().is_empty());
        assert_eq!(layer(0.20).changes(&listed(r#"["0.2", "0.16"]"#)).unwrap().len(), 1);
    }

    #[test]
    fn layer_heights_stay_within_the_printers_limits() {
        let heights = |settings: &str| layer_heights(&project(settings));
        assert_eq!(heights("{}"), LAYER_HEIGHTS, "a 0.4 nozzle if the project does not say");
        let limits = |low: &str, high: &str| heights(&format!(r#"{{"min_layer_height": ["{low}"], "max_layer_height": ["{high}"]}}"#));
        assert_eq!(limits("0.08", "0.28"), LAYER_HEIGHTS);
        assert_eq!(limits("0.081", "0.279"), LAYER_HEIGHTS[1..5]);
        assert_eq!(limits("0", "0"), LAYER_HEIGHTS, "0 is not a limit");
        assert_eq!(heights(r#"{"nozzle_diameter": ["0.2"]}"#), [0.08, 0.12]);
        assert_eq!(heights(r#"{"nozzle_diameter": ["0.6", "0.2"]}"#), [0.08, 0.12], "the smallest nozzle decides");
        let p = project(r#"{"nozzle_diameter": ["0.2"]}"#);
        assert!(layer(0.12).changes(&p).is_ok() && layer(0.16).changes(&p).is_err());
    }

    #[test]
    fn what_was_picked_is_not_changed_again() {
        let change = |k: &str, v: &str| vec![(k.to_string(), v.to_string())];
        assert!(!layer(0.16).allows(&change(LAYER, "0.20")));
        assert!(layer(0.20).allows(&change(LAYER, "0.2")), "the same value");
        assert!(layer(0.16).allows(&change("prime_volume", "30")));
        assert!(!interface(2).allows(&change(INTERFACE, "0")));
        assert!(!gap(Gap::Zero).allows(&Gap::Break.changes()) && gap(Gap::Break).allows(&Gap::Break.changes()));
    }

    #[test]
    fn supports_that_may_fuse_are_pointed_out() {
        let p = project(FOUR);
        let warns = |preset: Preset, p: &Project| preset.notes(p).iter().any(|n| n.contains("may fuse"));
        assert!(!warns(Preset::default(), &p) && !warns(interface(2), &p), "filament 2 is for supports");
        assert!(warns(interface(1), &p));
        assert!(!warns(Preset { gap: Some(Gap::Break), ..interface(1) }, &p));
        let set = |from: &str, to: &str| project(&FOUR.replace(from, to));
        assert!(warns(Preset::default(), &set(r#"interface_filament": "2""#, r#"interface_filament": "0""#)), "already so in the project");
        assert!(!warns(interface(1), &set(r#"enable_support": "1""#, r#"enable_support": "0""#)), "no supports");
        // Just over nothing is a gap that somebody chose.
        let small = set(r#"top_z_distance": "0""#, r#"top_z_distance": "0.05""#);
        assert!(!warns(interface(1), &small) && warns(Preset { gap: Some(Gap::Zero), ..interface(1) }, &small));
        assert!(!warns(interface(1), &project("{}")), "nothing is known");
    }

    #[test]
    fn supports_touch_below_without_an_interface_and_a_gap() {
        let touches = |settings: &[(&str, &str)]| {
            touches_below(|key| settings.iter().find(|s| s.0 == key).map(|s| s.1).or((key == "enable_support").then_some("1")))
        };
        let text = |mm: f64| mm.to_string();
        let with = |layer: f64, gap: f64| touches(&[(BOTTOM_LAYERS, "0"), (LAYER, &text(layer)), (BOTTOM_GAP, &text(gap))]);
        for layer in [0.08, TESTED_LAYER - 0.01, TESTED_LAYER] {
            assert!(with(layer, 0.0) && with(layer, LEAST_BOTTOM_GAP - 0.01), "{layer}");
            assert!(!with(layer, LEAST_BOTTOM_GAP) && !with(layer, LEAST_BOTTOM_GAP + 0.01), "{layer}");
        }
        let thick = TESTED_LAYER + 0.01;
        assert!(with(thick, LEAST_BOTTOM_GAP) && with(thick, thick - 0.01) && !with(thick, thick), "a full layer");
        assert!(touches(&[(BOTTOM_LAYERS, "0")]), "a gap that is missing is no gap");
        assert!(!touches(&[(BOTTOM_LAYERS, "1")]), "an interface lies in between");
        assert!(touches(&[(BOTTOM_LAYERS, "-1"), (TOP_LAYERS, "0")]) && !touches(&[(BOTTOM_LAYERS, "-1"), (TOP_LAYERS, "3")]), "as on top");
        assert!(!touches(&[]) && !touches(&[(BOTTOM_LAYERS, "-1")]), "nothing is known");
        assert!(!touches(&[(BOTTOM_LAYERS, "0"), ("enable_support", "0")]), "no supports");
        assert!(!touches(&[(BOTTOM_LAYERS, "0"), ("support_on_build_plate_only", "1")]), "they never stand on a part");
    }

    #[test]
    fn parts_with_their_own_values_are_named() {
        let own = |key: &str| project_with(FOUR, &format!(r#"<metadata key="name" value="fin"/><metadata key="{key}" value="1"/>"#), &[]);
        assert!(layer(0.16).notes(&own(LAYER))[0].starts_with("fin: this part has its own layer height"));
        assert!(layer(0.16).notes(&own(INTERFACE)).is_empty(), "only what was picked");
        assert_eq!(interface(2).notes(&own(INTERFACE)).len(), 1);
        assert_eq!(gap(Gap::Zero).notes(&own(TOP_GAP)).len(), 1);
        let varying = project_with(FOUR, "", &[("Metadata/layer_heights_profile.txt", "object_id=1|0;0.2")]);
        assert_eq!((layer(0.16).notes(&varying).len(), interface(2).notes(&varying).len()), (1, 0));
    }

    #[test]
    fn a_saved_copy_has_the_preset_and_the_original_does_not() {
        let folder = tempfile::tempdir().unwrap();
        let file = crate::project::sample::write(folder.path(), FOUR, "", &[]);
        let before = std::fs::read(&file).unwrap();
        let picked = Preset { interface: Some(4), gap: Some(Gap::Break), layer: Some(0.16) };
        let (original, target) = (Project::load(&file).unwrap(), folder.path().join("copy.3mf"));
        original.save_copy(&target, &picked.changes(&original).unwrap(), &Default::default(), &[]).unwrap();
        let copy = Project::load(&target).unwrap();
        for (key, value) in picked.pinned() {
            assert_eq!(copy.setting(&key), Some(value.as_str()), "{key}");
        }
        assert!(picked.changes(&copy).unwrap().is_empty());
        assert_eq!(std::fs::read(&file).unwrap(), before);
    }

    #[test]
    fn the_text_names_what_was_picked() {
        let all = Preset { interface: Some(4), gap: Some(Gap::Zero), layer: Some(0.2) };
        assert_eq!(all.text(), "interface filament 4, Z=0, 0.20 mm layers");
        assert_eq!(gap(Gap::Break).text(), "0.2 mm gap");
    }
}
