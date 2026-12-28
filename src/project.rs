//! Reads Orca .3mf projects and writes modified copies.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use crate::orient::Rotation;

const SETTINGS: &str = "Metadata/project_settings.config";
const MODEL: &str = "Metadata/model_settings.config";
const SCENE: &str = "3D/3dmodel.model";
/// Where Orca keeps layer heights that differ along a part.
const LAYER_FILES: [&str; 2] = ["Metadata/layer_heights_profile.txt", "Metadata/layer_config_ranges.xml"];

pub type Changes = Vec<(String, String)>;
/// Settings for the parts on some plates only.
pub type PlateChanges = BTreeMap<u32, Changes>;

#[derive(Clone)]
pub struct Plate {
    pub number: u32,
    pub name: String,
    pub objects: Vec<String>,
    pub thumbnail: Option<Vec<u8>>,
    /// (object id, which copy of that object)
    instances: Vec<(String, usize)>,
}

/// A part as placed on its plate. Points are rows: `p * transform`.
pub struct Part {
    pub item: usize,
    pub name: String,
    pub transform: [[f64; 3]; 4],
    pub vertices: Vec<[f64; 3]>,
    /// Three vertices each.
    pub triangles: Vec<[u32; 3]>,
}

/// A filament as set up in the project.
pub struct Filament {
    /// Counted from 1, as in Orca.
    pub number: u32,
    /// Such as PLA.
    pub kind: String,
    pub name: String,
    /// Such as `#F0BE02`. Empty if the project does not say.
    pub color: String,
    /// Marked as support material.
    pub support: bool,
}

impl Plate {
    /// The id and name of each part on this plate.
    pub fn parts(&self) -> impl Iterator<Item = (&str, &str)> {
        self.instances.iter().zip(&self.objects).map(|((id, _), name)| (id.as_str(), name.as_str()))
    }
}

#[derive(Clone)]
struct OwnSetting {
    /// The part's id, because names can repeat.
    object: String,
    name: String,
    key: String,
    value: String,
}

#[derive(Clone)]
pub struct Project {
    pub path: PathBuf,
    pub plates: Vec<Plate>,
    settings: Value,
    /// Modifiers and similar helpers that are not printed.
    helpers: HashSet<(String, String)>,
    /// Each setting that a part has a value of its own for.
    own_settings: Vec<OwnSetting>,
    /// Whether some layer heights differ along a part.
    pub layers_vary: bool,
}

fn read(zip: &mut ZipArchive<File>, name: &str) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    zip.by_name(name).ok()?.read_to_end(&mut data).ok()?;
    Some(data)
}

impl Project {
    pub fn load(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| format!("Cannot open the file: {e}"))?;
        let mut zip = ZipArchive::new(file).map_err(|_| "This is not a valid .3mf file.".to_string())?;
        let raw = read(&mut zip, SETTINGS)
            .ok_or("This .3mf has no print settings. Save it as a project in Orca first.")?;
        let settings: Value =
            serde_json::from_slice(&raw).map_err(|e| format!("Cannot read the print settings: {e}"))?;
        let xml = read(&mut zip, MODEL).ok_or("This .3mf has no plate information.")?;
        let xml = String::from_utf8_lossy(&xml);
        let doc = roxmltree::Document::parse(&xml).map_err(|e| format!("Cannot read the plates: {e}"))?;

        let meta = |node: roxmltree::Node, key: &str| {
            node.children()
                .find(|c| c.has_tag_name("metadata") && c.attribute("key") == Some(key))
                .and_then(|c| c.attribute("value"))
                .unwrap_or("")
                .to_string()
        };
        let root = doc.root_element();
        let objects: Vec<(String, String)> = root
            .children()
            .filter(|n| n.has_tag_name("object"))
            .map(|n| (n.attribute("id").unwrap_or("").to_string(), meta(n, "name")))
            .collect();
        let mut plates = Vec::new();
        for node in root.children().filter(|n| n.has_tag_name("plate")) {
            let Ok(number) = meta(node, "plater_id").parse::<u32>() else { continue };
            let instances: Vec<(String, usize)> = node
                .children()
                .filter(|n| n.has_tag_name("model_instance"))
                .map(|n| (meta(n, "object_id"), meta(n, "instance_id").parse().unwrap_or(0)))
                .collect();
            let names: Vec<String> = instances
                .iter()
                .map(|(id, _)| objects.iter().find(|o| o.0 == *id).map_or(format!("object {id}"), |o| o.1.clone()))
                .collect();
            if names.is_empty() {
                continue; // empty plate, nothing to slice
            }
            plates.push(Plate {
                number,
                name: meta(node, "plater_name"),
                objects: names,
                thumbnail: read(&mut zip, &format!("Metadata/plate_{number}.png")),
                instances,
            });
        }
        if plates.is_empty() {
            return Err("No plate in this project has any parts on it.".into());
        }
        let helpers = root
            .children()
            .filter(|n| n.has_tag_name("object"))
            .flat_map(|o| o.children().filter(|n| n.has_tag_name("part")).map(move |p| (o, p)))
            .filter(|(_, p)| p.attribute("subtype").is_some_and(|s| s != "normal_part"))
            .map(|(o, p)| (o.attribute("id").unwrap_or("").into(), p.attribute("id").unwrap_or("").into()))
            .collect();
        let own_settings = root
            .children()
            .filter(|n| n.has_tag_name("object"))
            .flat_map(|o| o.children().filter(|n| n.has_tag_name("metadata")).map(move |m| (o, m)))
            .filter_map(|(o, m)| {
                let text = |name| m.attribute(name).unwrap_or("").to_string();
                let object = o.attribute("id").unwrap_or("").to_string();
                Some(OwnSetting { object, name: meta(o, "name"), key: m.attribute("key")?.into(), value: text("value") })
            })
            .collect();
        let layers_vary = LAYER_FILES.iter().any(|f| read(&mut zip, f).is_some_and(|d| !d.trim_ascii().is_empty()));
        Ok(Self { path: path.to_path_buf(), plates, settings, helpers, own_settings, layers_vary })
    }

    /// The parts that have their own value for a setting, so a change for the whole project misses them.
    pub fn parts_with_own(&self, key: &str) -> Vec<&str> {
        self.own_settings.iter().filter(|s| s.key == key).map(|s| s.name.as_str()).collect()
    }

    /// Every value for a setting that a part has of its own.
    pub fn own_values(&self, key: &str) -> Vec<&str> {
        self.own_settings.iter().filter(|s| s.key == key).map(|s| s.value.as_str()).collect()
    }

    /// A part's own value for a setting. The part is given by its id, as in `Plate::parts`.
    pub fn own_setting(&self, object: &str, key: &str) -> Option<&str> {
        self.own_settings.iter().find(|s| s.object == object && s.key == key).map(|s| s.value.as_str())
    }

    /// The parts on a plate with their meshes, in the order the slicer handles them.
    pub fn parts(&self, plate: u32) -> Result<Vec<Part>, String> {
        let fail = |what: &str| format!("Cannot read the parts on plate {plate}: {what}");
        let plate = self.plates.iter().find(|p| p.number == plate).ok_or_else(|| fail("no such plate"))?;
        let file = File::open(&self.path).map_err(|e| fail(&e.to_string()))?;
        let mut zip = ZipArchive::new(file).map_err(|e| fail(&e.to_string()))?;
        let scene = read(&mut zip, SCENE).ok_or_else(|| fail("no scene"))?;
        let scene = String::from_utf8_lossy(&scene).into_owned();
        let build = scene.find("<build").ok_or_else(|| fail("no build list"))?;

        let mut seen: Vec<&str> = Vec::new();
        let mut parts = Vec::new();
        for (item, tag) in tags(&scene[build..], "item").enumerate() {
            let id = attribute(tag, "objectid").unwrap_or("");
            let copy = seen.iter().filter(|s| **s == id).count();
            seen.push(id);
            let Some(at) = plate.instances.iter().position(|(o, i)| o == id && *i == copy) else { continue };
            let name = plate.objects[at].clone();
            let body = object_body(&scene, id).ok_or_else(|| fail("missing part"))?;
            let (mut vertices, mut triangles) = (vertices(body), triangles(body));
            for component in tags(body, "component") {
                let mesh_id = attribute(component, "objectid").unwrap_or("");
                if self.helpers.contains(&(id.to_string(), mesh_id.to_string())) {
                    continue;
                }
                let place = matrix(attribute(component, "transform"));
                let (mesh, faces) = match attribute(component, "p:path") {
                    Some(path) => {
                        let data = read(&mut zip, path.trim_start_matches('/')).ok_or_else(|| fail("missing mesh"))?;
                        let text = String::from_utf8_lossy(&data);
                        let body = object_body(&text, mesh_id).ok_or_else(|| fail("missing mesh"))?;
                        (self::vertices(body), self::triangles(body))
                    }
                    None => {
                        let body = object_body(&scene, mesh_id).ok_or_else(|| fail("missing mesh"))?;
                        (self::vertices(body), self::triangles(body))
                    }
                };
                let first = vertices.len() as u32;
                triangles.extend(faces.iter().map(|t| t.map(|v| v + first)));
                vertices.extend(mesh.iter().map(|p| {
                    [0, 1, 2].map(|a| p[0] * place[0][a] + p[1] * place[1][a] + p[2] * place[2][a] + place[3][a])
                }));
            }
            let count = vertices.len() as u32;
            triangles.retain(|t| t.iter().all(|v| *v < count));
            parts.push(Part { item, name, transform: matrix(attribute(tag, "transform")), vertices, triangles });
        }
        Ok(parts)
    }

    /// A setting as text; list settings return their first entry.
    pub fn setting(&self, key: &str) -> Option<&str> {
        match self.settings.get(key)? {
            Value::Array(items) => items.first()?.as_str(),
            value => value.as_str(),
        }
    }

    /// Every entry of a setting. One that is not a list gives a single entry.
    pub fn list(&self, key: &str) -> Vec<&str> {
        match self.settings.get(key) {
            Some(Value::Array(items)) => items.iter().filter_map(Value::as_str).collect(),
            value => value.and_then(Value::as_str).into_iter().collect(),
        }
    }

    pub fn filaments(&self) -> Vec<Filament> {
        let [names, colors, support] = ["filament_settings_id", "filament_colour", "filament_is_support"].map(|k| self.list(k));
        let text = |list: &[&str], i: usize| list.get(i).copied().unwrap_or("").to_string();
        let filament = |(i, kind): (usize, &str)| Filament {
            number: i as u32 + 1, kind: kind.into(), name: text(&names, i), color: text(&colors, i), support: text(&support, i) == "1",
        };
        self.list("filament_type").into_iter().enumerate().map(filament).collect()
    }

    /// This project as it reads with some settings changed. The file stays as it is.
    pub fn with(&self, changes: &Changes) -> Self {
        let mut changed = self.clone();
        set_values(&mut changed.settings, changes);
        changed
    }

    pub fn number(&self, key: &str) -> Option<f64> {
        self.setting(key)?.trim_end_matches('%').parse().ok()
    }

    /// Whether the parts on a plate can have their own settings without affecting another plate.
    pub fn stands_alone(&self, plate: u32) -> bool {
        let ids = |p: &Plate| p.instances.iter().map(|i| i.0.clone()).collect::<HashSet<_>>();
        let Some(own) = self.plates.iter().find(|p| p.number == plate).map(ids) else { return false };
        self.plates.iter().filter(|p| p.number != plate).all(|p| ids(p).is_disjoint(&own))
    }

    /// Write a copy with some settings and part placements changed. Never touches the original.
    pub fn save_copy(
        &self, target: &Path, changes: &Changes, by_plate: &PlateChanges, rotations: &[Rotation],
    ) -> Result<(), String> {
        let same = match (target.canonicalize(), self.path.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        if same {
            return Err("Choose a different name so the original project is kept.".into());
        }
        self.write_copy(target, changes, by_plate, rotations, true).map_err(|e| format!("Cannot write the project copy: {e}"))
    }

    /// A temporary copy for the slicer's command line, which refuses post-processing scripts.
    pub fn slicing_copy(
        &self, target: &Path, changes: &Changes, by_plate: &PlateChanges, rotations: &[Rotation],
    ) -> Result<(), String> {
        self.write_copy(target, changes, by_plate, rotations, false).map_err(|e| format!("Cannot write the project copy: {e}"))
    }

    pub fn has_scripts(&self) -> bool {
        self.setting("post_process").is_some_and(|s| !s.trim().is_empty())
    }

    fn write_copy(
        &self, target: &Path, changes: &Changes, by_plate: &PlateChanges, rotations: &[Rotation], scripts: bool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut settings = self.settings.clone();
        if !scripts && self.has_scripts() {
            settings["post_process"] = Value::Array(vec![]);
        }
        set_values(&mut settings, changes);
        // Lets Orca show the changed settings as modified instead of resetting them.
        if let Some(Value::Array(list)) = settings.get_mut("different_settings_to_system") {
            if let Some(Value::String(first)) = list.first_mut() {
                let mut keys: BTreeSet<&str> = first.split(';').filter(|k| !k.is_empty()).collect();
                keys.extend(changes.iter().map(|(k, _)| k.as_str()));
                *first = keys.into_iter().collect::<Vec<_>>().join(";");
            }
        }
        let mut source = ZipArchive::new(File::open(&self.path)?)?;
        let scene = if rotations.is_empty() {
            None
        } else {
            let mut data = String::new();
            source.by_name(SCENE)?.read_to_string(&mut data)?;
            Some(place_items(&data, rotations).ok_or("the part placements could not be changed")?)
        };
        let mut parts = None;
        if !by_plate.is_empty() {
            let mut data = String::new();
            source.by_name(MODEL)?.read_to_string(&mut data)?;
            for (plate, changes) in by_plate {
                let plate = self.plates.iter().find(|p| p.number == *plate).ok_or("no such plate")?;
                for (id, _) in &plate.instances {
                    data = set_part_values(&data, id, changes).ok_or("the part settings could not be changed")?;
                }
            }
            parts = Some(data);
        }
        let mut out = ZipWriter::new(File::create(target)?);
        for i in 0..source.len() {
            let entry = source.by_index_raw(i)?;
            if entry.name() == SETTINGS {
                out.start_file(SETTINGS, SimpleFileOptions::default())?;
                out.write_all(&serde_json::to_vec_pretty(&settings)?)?;
            } else if let (SCENE, Some(scene)) = (entry.name(), &scene) {
                out.start_file(SCENE, SimpleFileOptions::default())?;
                out.write_all(scene.as_bytes())?;
            } else if let (MODEL, Some(parts)) = (entry.name(), &parts) {
                out.start_file(MODEL, SimpleFileOptions::default())?;
                out.write_all(parts.as_bytes())?;
            } else {
                out.raw_copy_file(entry)?;
            }
        }
        out.finish()?;
        Ok(())
    }
}

/// Change some settings. One that is a list gets the value in every entry.
fn set_values(settings: &mut Value, changes: &Changes) {
    for (key, value) in changes {
        let new = Value::String(value.clone());
        settings[key.as_str()] = match settings.get(key) {
            Some(Value::Array(old)) => Value::Array(vec![new; old.len().max(1)]),
            _ => new,
        };
    }
}

// The scene and mesh files can be huge, so they are scanned as text instead of parsed as XML.

/// Every opening `<name ...>` tag.
fn tags<'a>(text: &'a str, name: &'static str) -> impl Iterator<Item = &'a str> {
    let mut rest = text;
    std::iter::from_fn(move || loop {
        let start = rest.find('<')?;
        rest = &rest[start + 1..];
        let Some(after) = rest.strip_prefix(name) else { continue };
        if !after.starts_with(|c: char| c.is_whitespace() || c == '/' || c == '>') {
            continue;
        }
        let end = rest.find('>')?;
        let tag = &rest[..end];
        rest = &rest[end..];
        return Some(tag);
    })
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut from = 0;
    loop {
        let at = from + tag[from..].find(name)?;
        from = at + name.len();
        let own_word = tag[..at].ends_with(|c: char| c.is_whitespace());
        if let (true, Some(value)) = (own_word, tag[from..].strip_prefix("=\"")) {
            return value.split('"').next();
        }
    }
}

/// The text inside `<object id="...">`.
fn object_body<'a>(text: &'a str, id: &str) -> Option<&'a str> {
    let mut from = 0;
    loop {
        let at = from + text[from..].find("<object ")?;
        let end = at + text[at..].find('>')?;
        if attribute(&text[at..end], "id") == Some(id) {
            let close = text[end..].find("</object>")?;
            return Some(&text[end..end + close]);
        }
        from = end;
    }
}

fn vertices(body: &str) -> Vec<[f64; 3]> {
    tags(body, "vertex")
        .filter_map(|t| {
            let v = |n| attribute(t, n)?.parse().ok();
            Some([v("x")?, v("y")?, v("z")?])
        })
        .collect()
}

fn triangles(body: &str) -> Vec<[u32; 3]> {
    tags(body, "triangle")
        .filter_map(|t| {
            let v = |n| attribute(t, n)?.parse().ok();
            Some([v("v1")?, v("v2")?, v("v3")?])
        })
        .collect()
}

fn matrix(text: Option<&str>) -> [[f64; 3]; 4] {
    let v: Vec<f64> = text.unwrap_or("").split_whitespace().filter_map(|n| n.parse().ok()).collect();
    if v.len() != 12 {
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]];
    }
    [0, 1, 2, 3].map(|r| [v[r * 3], v[r * 3 + 1], v[r * 3 + 2]])
}

/// Give one part its own values for some settings.
fn set_part_values(xml: &str, id: &str, changes: &Changes) -> Option<String> {
    let mut from = 0;
    let start = loop {
        let at = from + xml[from..].find("<object ")?;
        let end = at + xml[at..].find('>')?;
        if attribute(&xml[at..end], "id") == Some(id) {
            break end + 1;
        }
        from = end;
    };
    let close = start + xml[start..].find("</object>")?;
    let end = xml[start..close].find("<part").map_or(close, |n| start + n);
    let mut own = xml[start..end].to_string();
    for (key, value) in changes {
        let marker = format!("key=\"{key}\"");
        if let Some(at) = own.find(&marker).map(|n| n + marker.len()) {
            let from = at + own[at..].find("value=\"")? + "value=\"".len();
            let to = from + own[from..].find('"')?;
            own.replace_range(from..to, value);
        } else {
            own.insert_str(0, &format!("\n    <metadata key=\"{key}\" value=\"{value}\"/>"));
        }
    }
    Some(format!("{}{own}{}", &xml[..start], &xml[end..]))
}

/// Replace the transform of the given build items.
fn place_items(scene: &str, rotations: &[Rotation]) -> Option<String> {
    let build = scene.find("<build")?;
    let mut out = scene[..build].to_string();
    let mut rest = &scene[build..];
    let (mut item, mut placed) = (0, 0);
    while let Some(at) = rest.find("<item ") {
        let end = at + rest[at..].find('>')?;
        let tag = &rest[at..end];
        out.push_str(&rest[..at]);
        match (rotations.iter().find(|r| r.item == item), attribute(tag, "transform")) {
            (Some(r), Some(old)) => {
                out.push_str(&tag.replacen(old, &r.transform, 1));
                placed += 1;
            }
            (Some(r), None) => {
                out.push_str(&format!("<item transform=\"{}\" {}", r.transform, &tag["<item ".len()..]));
                placed += 1;
            }
            (None, _) => out.push_str(tag),
        }
        rest = &rest[end..];
        item += 1;
    }
    out.push_str(rest);
    (placed == rotations.len()).then_some(out)
}

/// Small projects to test with, here and in the modules below.
#[cfg(test)]
pub mod sample {
    use super::*;

    /// One plate with one part, and these settings.
    pub fn project(settings: &str) -> Project {
        project_with(settings, "", &[])
    }

    /// The same, with these entries on the part and these other files.
    pub fn project_with(settings: &str, part: &str, files: &[(&str, &str)]) -> Project {
        let folder = tempfile::tempdir().unwrap();
        Project::load(&write(folder.path(), settings, part, files)).unwrap()
    }

    /// The same, as a file that is still there afterwards.
    pub fn write(folder: &Path, settings: &str, part: &str, files: &[(&str, &str)]) -> PathBuf {
        write_parts(folder, settings, &[part], files)
    }

    /// The same, with these parts on the plate.
    pub fn write_parts(folder: &Path, settings: &str, parts: &[&str], files: &[(&str, &str)]) -> PathBuf {
        let path = folder.join("small.3mf");
        let objects: String = parts.iter().zip(1..).map(|(part, id)| format!(r#"<object id="{id}">{part}</object>"#)).collect();
        let placed: String = (1..=parts.len())
            .map(|id| format!(r#"<model_instance><metadata key="object_id" value="{id}"/><metadata key="instance_id" value="0"/></model_instance>"#))
            .collect();
        let model = format!(r#"<config>{objects}<plate><metadata key="plater_id" value="1"/>{placed}</plate></config>"#);
        let mut zip = ZipWriter::new(File::create(&path).unwrap());
        for (name, text) in [(SETTINGS, settings), (MODEL, &model)].iter().chain(files) {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filaments_are_read_even_when_details_are_missing() {
        let p = sample::project(r##"{"filament_type": ["PLA", "PETG"], "filament_is_support": ["1"], "filament_colour": ["#FFFFFF"]}"##);
        let list: Vec<_> = p.filaments().into_iter().map(|f| (f.number, f.kind, f.color, f.support)).collect();
        assert_eq!(list, [(1, "PLA".into(), "#FFFFFF".into(), true), (2, "PETG".into(), String::new(), false)]);
        assert!(sample::project("{}").filaments().is_empty());
        assert_eq!(sample::project(r#"{"filament_type": "PLA"}"#).filaments().len(), 1, "not a list");
    }

    #[test]
    fn a_changed_project_reads_differently_but_the_original_does_not() {
        let p = sample::project(r#"{"a": "1", "b": ["1", "2"]}"#);
        let changed = p.with(&[("a", "3"), ("b", "4"), ("c", "5")].map(|(k, v)| (k.to_string(), v.to_string())).into());
        assert_eq!((changed.setting("a"), changed.list("b"), changed.list("c")), (Some("3"), vec!["4", "4"], vec!["5"]));
        assert_eq!((p.setting("a"), p.list("b"), p.list("c")), (Some("1"), vec!["1", "2"], vec![]));
    }

    #[test]
    fn layers_vary_only_when_the_file_says_something() {
        let vary = |text| sample::project_with("{}", "", &[(LAYER_FILES[0], text)]).layers_vary;
        assert!(vary("object_id=1|0;0.2") && !vary(" \n") && !sample::project("{}").layers_vary);
    }

    const SCENE: &str = r#"<resources><object id="1" type="model"><mesh><vertices>
        <vertex x="1" y="2" z="3"/></vertices></mesh></object><object id="12"><components>
        <component p:path="/a.model" objectid="1" transform="1 0 0 0 1 0 0 0 1 5 0 0"/></components></object></resources>
        <build><item objectid="12" transform="1 0 0 0 1 0 0 0 1 7 8 9" printable="1"/><item objectid="1"/></build>"#;

    #[test]
    fn scans_parts() {
        assert_eq!(vertices(object_body(SCENE, "1").unwrap()), vec![[1.0, 2.0, 3.0]]);
        let part = tags(object_body(SCENE, "12").unwrap(), "component").next().unwrap();
        assert_eq!(attribute(part, "objectid"), Some("1"));
        assert_eq!(matrix(attribute(part, "transform"))[3], [5.0, 0.0, 0.0]);
        assert!(object_body(SCENE, "2").is_none());
    }

    #[test]
    fn part_values_are_added_or_replaced_for_one_part() {
        let xml = r#"<config><object id="1"><part id="9"/></object><object id="12">
            <metadata key="name" value="a"/><metadata key="x" value="1"/><part id="3"><metadata key="x" value="1"/></part></object></config>"#;
        let set = |id: &str| set_part_values(xml, id, &vec![("x".into(), "0".into())]);
        let replaced = set("12").unwrap();
        assert!(replaced.contains(r#""a"/><metadata key="x" value="0"/><part id="3"><metadata key="x" value="1"/>"#));
        assert!(replaced.contains(r#"<object id="1"><part id="9"/>"#));
        let added = set("1").unwrap();
        assert!(added.contains("<object id=\"1\">\n    <metadata key=\"x\" value=\"0\"/><part id=\"9\"/>"));
        assert!(set("2").is_none());
    }

    #[test]
    fn replaces_only_the_requested_items() {
        let change = |item| place_items(SCENE, &[Rotation { item, transform: "T".into(), angles: [0.0; 3] }]);
        let first = change(0).unwrap();
        assert!(first.contains(r#"objectid="12" transform="T" printable="1""#) && first.contains(r#"<item objectid="1"/>"#));
        assert!(change(1).unwrap().contains(r#"<item transform="T" objectid="1"/>"#));
        assert!(change(2).is_none());
    }
}
