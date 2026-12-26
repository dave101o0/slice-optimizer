//! Finds good ways up for a part, and turns them into placements for the project file.
//!
//! Orca's auto-orient gives a single answer and does not say how well the part will stand.
//! `stances` scores a whole range of directions from the mesh alone, so that only the
//! promising ones need to be sliced.

use std::collections::HashMap;

use crate::hold::{firmness, Contact, STURDY, SUPPORT_SHARE};
use crate::project::Part;

pub type Vec3 = [f64; 3];
type Mat3 = [[f64; 3]; 3];

/// A new placement for one part (`item` counts the project's build items).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Rotation {
    pub item: usize,
    pub transform: String,
    /// Degrees around the plate's X, then Y, then Z axis, from how the part stands in the project.
    /// Missing in runs from before 0.5.
    #[serde(default)]
    pub angles: Vec3,
}

/// An axis of the plate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    pub const ALL: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

    pub fn label(self) -> &'static str {
        match self {
            Axis::X => "X",
            Axis::Y => "Y",
            Axis::Z => "Z",
        }
    }
}

/// One or more axes, in the order of `Axis::ALL`. Stored as a list. Runs from 0.7 and 0.8 have
/// a single name instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(from = "StoredAxes", into = "Vec<Axis>")]
pub struct Axes([bool; 3]);

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum StoredAxes {
    One(Axis),
    Several(Vec<Axis>),
}

impl From<StoredAxes> for Axes {
    fn from(stored: StoredAxes) -> Self {
        match stored {
            StoredAxes::One(axis) => Axes::of(&[axis]),
            StoredAxes::Several(list) => Axes::of(&list),
        }
    }
}

impl From<Axes> for Vec<Axis> {
    fn from(axes: Axes) -> Self {
        axes.list()
    }
}

impl Axes {
    pub fn of(list: &[Axis]) -> Self {
        Axes(Axis::ALL.map(|axis| list.contains(&axis)))
    }

    pub fn has(self, axis: Axis) -> bool {
        self.0[axis as usize]
    }

    pub fn list(self) -> Vec<Axis> {
        Axis::ALL.into_iter().filter(|axis| self.has(*axis)).collect()
    }

    /// With this axis added, or taken out. The last one stays, or there would be nothing to try.
    fn toggled(mut self, axis: Axis) -> Self {
        self.0[axis as usize] = !self.has(axis) || self.list().len() == 1;
        self
    }

    /// "X, Y or Z": each rotation is around one of them.
    fn label(self) -> String {
        let names: Vec<&str> = self.list().into_iter().map(Axis::label).collect();
        match names.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
            _ => names.concat(),
        }
    }
}

/// Which rotations a run tries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Turning {
    /// All the way round each of these axes, one at a time, in steps of `AXIS_STEP`.
    Around(Axes),
    /// Around X and Y together, in each of `STEPS`, and onto every flat side.
    Both,
}

impl Default for Turning {
    /// One axis is easy to repeat in Orca, and the user prefers it over two.
    fn default() -> Self {
        Turning::Around(Axes::of(&[Axis::X]))
    }
}

impl Turning {
    /// Whether the parts are turned all the way round this axis alone.
    pub fn is_around(self, axis: Axis) -> bool {
        matches!(self, Turning::Around(axes) if axes.has(axis))
    }

    /// After a click on this axis. From tilting around two at once, it starts with this one.
    pub fn toggled(self, axis: Axis) -> Self {
        Turning::Around(match self {
            Turning::Around(axes) => axes.toggled(axis),
            Turning::Both => Axes::of(&[axis]),
        })
    }

    pub fn label(self) -> String {
        match self {
            Turning::Around(axes) => axes.label(),
            Turning::Both => "X and Y together".into(),
        }
    }
}

/// How a rotation was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Source {
    /// Standing on one of the part's own flat sides.
    Flat,
    /// Turned around X and Y in steps of this many degrees.
    Step(usize),
    /// Turned around this axis only, in steps of `AXIS_STEP`.
    Around(Axis),
    /// The slicer's auto-orient.
    Slicer,
    /// The best way up of each part on the plate, together.
    Mixed,
    /// One of the best, turned further around Z.
    AroundZ,
}

impl Source {
    pub fn label(self) -> String {
        match self {
            Source::Flat => "On a flat side".into(),
            Source::Step(degrees) => format!("Steps of {degrees}\u{b0} around X and Y"),
            Source::Around(axis) => format!("Steps of {AXIS_STEP}\u{b0} around {}", axis.label()),
            Source::Slicer => "Orca's own suggestion".into(),
            Source::Mixed => "The best way up of each part together".into(),
            Source::AroundZ => "The best ones, turned around Z".into(),
        }
    }
}

/// Auto-orient logs one "best:x y z" line per part: the direction that should point up.
pub fn read_directions(log: &str) -> Vec<Vec3> {
    log.lines()
        .filter_map(|l| {
            let text = l.trim().strip_prefix("best:")?.split(',').next()?;
            let v: Vec<f64> = text.split_whitespace().filter_map(|n| n.parse().ok()).collect();
            <Vec3>::try_from(v).ok()
        })
        .collect()
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Turning by `angles` degrees around X, then Y, then Z. Its rows are the new axes.
fn turn(angles: Vec3) -> Mat3 {
    let [(sx, cx), (sy, cy), (sz, cz)] = angles.map(|a| a.to_radians().sin_cos());
    [
        [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
        [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
        [-sy, cy * sx, cy * cx],
    ]
}

/// The turns around X and Y that point `v` straight up.
fn tilt(v: Vec3) -> [f64; 2] {
    let len = dot(v, v).sqrt();
    let v = v.map(|c| c / len);
    // Turned straight sideways, the angle around X makes no difference.
    let x = if v[1].hypot(v[2]) < 1e-9 { 0.0 } else { v[1].atan2(v[2]) };
    [x.to_degrees(), (-v[0]).clamp(-1.0, 1.0).asin().to_degrees()]
}

fn upright(v: Vec3) -> Mat3 {
    let [x, y] = tilt(v);
    turn([x, y, 0.0])
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Degrees between the directions tried. Each size gets its own picks, so that the plain positions
/// (on the back, on a side) are sliced too, and not only the finest steps around one good spot.
pub const STEPS: [usize; 4] = [90, 45, 30, 15];
/// How many ways up to slice for each of `STEPS`, and for the flat sides.
pub const PER_SOURCE: usize = 5;
/// Degrees between the turns around a single axis. The user asked for 15.
pub const AXIS_STEP: usize = 15;
/// How many turns that gives, without the part as it is.
pub const AXIS_TURNS: usize = 360 / AXIS_STEP - 1;
/// Degrees between turns around Z that are tried for the least room.
const Z_STEP: usize = 15;
/// Ways up from the same source are at least this many degrees apart.
const APART: f64 = 10.0;
/// Ways up closer together than this are the same, whatever the source. A flat side only holds
/// when it is met exactly: 8 degrees off cut the foot of a helmet from 88 to 3 mm2.
const SAME: f64 = 2.0;
/// How much of an overhang supports usually touch once sliced.
const TOUCHED: f64 = 0.5;

struct Face {
    /// The middle of each side. Three points stand in for the whole triangle exactly.
    points: [Vec3; 3],
    normal: Vec3,
    area: f64,
}

/// What standing a certain way costs, from the mesh alone.
struct Stance {
    up: Vec3,
    /// Space between the overhangs and the bed, in mm3.
    support: f64,
    height: f64,
    hold: f64,
}

fn faces(part: &Part) -> Vec<Face> {
    let m = &part.transform;
    let placed: Vec<Vec3> = part
        .vertices
        .iter()
        .map(|p| [0, 1, 2].map(|a| p[0] * m[0][a] + p[1] * m[1][a] + p[2] * m[2][a]))
        .collect();
    // A mirrored part has its triangles the other way round.
    let side = if dot(cross(m[0], m[1]), m[2]) < 0.0 { -1.0 } else { 1.0 };
    part.triangles
        .iter()
        .filter_map(|t| {
            let [a, b, c] = t.map(|i| placed[i as usize]);
            let sub = |a: Vec3, b: Vec3| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
            let n = cross(sub(b, a), sub(c, a));
            let twice = dot(n, n).sqrt();
            let half = |a: Vec3, b: Vec3| [0, 1, 2].map(|i| (a[i] + b[i]) / 2.0);
            (twice > 1e-9).then(|| Face {
                points: [half(a, b), half(b, c), half(c, a)],
                normal: n.map(|v| v * side / twice),
                area: twice / 2.0,
            })
        })
        .collect()
}

fn stand(faces: &[Face], up: Vec3, overhang: f64) -> Stance {
    let r = upright(up);
    let level = |f: &Face| f.points.map(|p| dot(r[2], p));
    let (low, high) = faces.iter().flat_map(level).fold((f64::MAX, f64::MIN), |(l, h), z| (l.min(z), h.max(z)));
    let flat = -overhang.to_radians().cos();
    let mut contacts: Vec<Contact> = Vec::new();
    let mut support = 0.0;
    for f in faces {
        let down = dot(r[2], f.normal);
        if down > flat {
            continue;
        }
        let z = level(f).iter().sum::<f64>() / 3.0 - low;
        let share = if z < 0.25 {
            if down < -0.97 { 1.0 } else { continue }
        } else {
            support += f.area * -down * z;
            SUPPORT_SHARE * TOUCHED
        };
        contacts.extend(f.points.map(|p| ([dot(r[0], p), dot(r[1], p)], f.area * -down * share / 3.0)));
    }
    Stance { up, support, height: high - low, hold: firmness(&contacts, high - low) }
}

/// Every direction reached by turning around X and Y in steps of this many degrees.
fn grid(step: usize) -> Vec<Vec3> {
    let mut list = Vec::new();
    for x in (0..360).step_by(step) {
        for y in (-90i32..=90).step_by(step) {
            // Turned straight sideways, the angle around X makes no difference.
            if y.abs() == 90 && x > 0 {
                continue;
            }
            list.push(turn([x as f64, y as f64, 0.0])[2]);
        }
    }
    list
}

/// Every flat side big enough to stand on, the largest first.
fn flat_sides(faces: &[Face]) -> Vec<Vec3> {
    let mut flat: HashMap<[i32; 3], (f64, Vec3)> = HashMap::new();
    for f in faces {
        let sum = flat.entry(f.normal.map(|v| (v * 50.0).round() as i32)).or_default();
        sum.0 += f.area;
        sum.1 = [0, 1, 2].map(|i| sum.1[i] + f.normal[i] * f.area);
    }
    let mut flat: Vec<(f64, Vec3)> = flat.into_values().filter(|f| f.0 >= 10.0).collect();
    flat.sort_by(|a, b| b.0.total_cmp(&a.0));
    flat.iter()
        .take(250)
        .map(|(_, n)| {
            let length = dot(*n, *n).sqrt();
            n.map(|v| -v / length)
        })
        .collect()
}

/// Whether two directions are less than this many degrees apart.
fn close(a: Vec3, b: Vec3, degrees: f64) -> bool {
    dot(a, b) > degrees.to_radians().cos()
}

/// The most promising stances, best first: in turn for speed, for speed while standing
/// sturdily, and for standing as firmly as possible. Leaves out what is `taken` already.
fn most_promising<'a>(all: &'a [Stance], cost: &dyn Fn(&Stance) -> f64, taken: &[Vec3]) -> Vec<&'a Stance> {
    let shaky = |s: &Stance| (1.0 - s.hold / STURDY).max(0.0);
    let sorted = |keep: &dyn Fn(&Stance) -> bool, by: &dyn Fn(&Stance) -> f64| {
        let new = |s: &&Stance| keep(s) && !taken.iter().any(|t| close(*t, s.up, SAME));
        let mut list: Vec<&Stance> = all.iter().filter(new).collect();
        list.sort_by(|a, b| by(a).total_cmp(&by(b)));
        list.into_iter()
    };
    let mut lists = [
        sorted(&|_| true, &|s| cost(s) * (1.0 + 0.5 * shaky(s))),
        sorted(&|s| s.hold >= STURDY, cost),
        sorted(&|_| true, &|s| -s.hold / cost(s)),
    ];
    let mut picked: Vec<&Stance> = Vec::new();
    loop {
        let before = picked.len();
        for list in &mut lists {
            let next = list.find(|s| picked.iter().all(|p| !close(p.up, s.up, APART)));
            picked.extend(next);
        }
        if picked.len() == before || picked.len() >= PER_SOURCE {
            picked.truncate(PER_SOURCE);
            return picked;
        }
    }
}

/// What the part as it is costs, to compare other stances with.
struct Scale {
    support: f64,
    height: f64,
}

impl Scale {
    /// Some allowance in mm3, or parts without any support now would never be turned.
    const SPARE: f64 = 500.0;

    fn new(now: &Stance) -> Self {
        Self { support: now.support + Self::SPARE, height: now.height.max(0.1) }
    }

    /// Time and support, from the mesh alone. 1.0 is the part as it is.
    fn cost(&self, s: &Stance) -> f64 {
        0.6 * (s.support + Self::SPARE) / self.support + 0.4 * s.height / self.height
    }
}

/// The support threshold angle to use for a setting, which can be 0 for automatic.
fn overhang_limit(setting: f64) -> f64 {
    if setting > 0.0 { setting.min(80.0) } else { 30.0 }
}

const AS_IS: Vec3 = [0.0, 0.0, 1.0];

/// The part turned around one axis and nothing else: `AXIS_TURNS` placements, in order, each with
/// its estimated cost. All of them are returned, because there are few enough to slice.
/// None for a part without a mesh, which stays as it is.
pub fn around(part: &Part, axis: Axis, overhang: f64) -> Vec<(Option<Rotation>, f64)> {
    let faces = faces(part);
    if faces.is_empty() {
        return vec![(None, 1.0); AXIS_TURNS];
    }
    let overhang = overhang_limit(overhang);
    let scale = Scale::new(&stand(&faces, AS_IS, overhang));
    (1..=AXIS_TURNS)
        .map(|n| {
            let mut angles = [0.0; 3];
            angles[axis as usize] = (n * AXIS_STEP) as f64;
            (Some(place(part, angles)), scale.cost(&stand(&faces, turn(angles)[2], overhang)))
        })
        .collect()
}

/// The most promising ways up from each source: the flat sides, then each of `STEPS`.
/// `overhang` is the support threshold angle. Straight up means leaving the part as it is, which
/// competes with the flat sides only.
/// The number is what each costs in time and support, compared with 1.0 for the part as it is.
pub fn stances(part: &Part, overhang: f64) -> Vec<(Source, Vec<(Vec3, f64)>)> {
    let faces = faces(part);
    if faces.is_empty() {
        return vec![];
    }
    let overhang = overhang_limit(overhang);
    let scale = Scale::new(&stand(&faces, AS_IS, overhang));
    let cost = |s: &Stance| scale.cost(s);

    let sides = flat_sides(&faces).into_iter().chain([AS_IS]).collect();
    let sources = [(Source::Flat, sides)].into_iter().chain(STEPS.map(|step| (Source::Step(step), grid(step))));
    let mut taken: Vec<Vec3> = Vec::new();
    let mut list = Vec::new();
    for (source, ups) in sources {
        let all: Vec<Stance> = ups.into_iter().map(|up| stand(&faces, up, overhang)).collect();
        let picked: Vec<(Vec3, f64)> = most_promising(&all, &cost, &taken).iter().map(|s| (s.up, cost(s))).collect();
        taken.extend(picked.iter().map(|p| p.0).chain([AS_IS]));
        list.push((source, picked));
    }
    list
}

/// A part's extent along one axis when placed like this.
fn range(part: &Part, m: &[Vec3; 4], axis: usize) -> (f64, f64) {
    part.vertices.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| {
        let v = p[0] * m[0][axis] + p[1] * m[1][axis] + p[2] * m[2][axis] + m[3][axis];
        (lo.min(v), hi.max(v))
    })
}

/// How a part is turned by `angles`, before it is put back in place.
fn turned(part: &Part, angles: Vec3) -> [Vec3; 4] {
    let r = turn(angles);
    let mut new = part.transform;
    for row in 0..3 {
        new[row] = [0, 1, 2].map(|col| dot(r[col], part.transform[row]));
    }
    new
}

/// New placement for a part turned by `angles`, resting on the bed and centred where it was.
fn place(part: &Part, angles: Vec3) -> Rotation {
    let mut new = turned(part, angles);
    for axis in 0..2 {
        let (a, b) = (range(part, &part.transform, axis), range(part, &new, axis));
        new[3][axis] += (a.0 + a.1) / 2.0 - (b.0 + b.1) / 2.0;
    }
    new[3][2] -= range(part, &new, 2).0;
    let transform = new.iter().flatten().map(|v| format!("{v:.9}")).collect::<Vec<_>>().join(" ");
    Rotation { item: part.item, transform, angles: angles.map(|a| a.rem_euclid(360.0)) }
}

/// The turn around Z that takes up the least room compared with the part as it is.
fn least_room(part: &Part, [x, y]: [f64; 2]) -> f64 {
    let size = |m: &[Vec3; 4], axis: usize| {
        let (lo, hi) = range(part, m, axis);
        hi - lo
    };
    let room = [0, 1].map(|axis| size(&part.transform, axis));
    let growth = |z: f64| {
        let m = turned(part, [x, y, z]);
        (0..2).map(|axis| (size(&m, axis) - room[axis]).max(0.0)).sum::<f64>()
    };
    let (mut best, mut least) = (0.0, growth(0.0));
    for z in (Z_STEP..360).step_by(Z_STEP).map(|z| z as f64) {
        let grows = growth(z);
        if grows < least - 0.5 {
            (best, least) = (z, grows);
        }
    }
    best
}

/// New placement for a part with `up` on top, turned around Z to take up no more room than before.
/// None if it already stands that way.
pub fn rotate(part: &Part, up: Vec3) -> Option<Rotation> {
    let len = dot(up, up).sqrt();
    if len < 0.5 || up[2] / len > 0.99996 || part.vertices.is_empty() {
        return None; // within half a degree
    }
    let [x, y] = tilt(up);
    Some(place(part, [x, y, least_room(part, [x, y])]))
}

/// The same way up, turned `degrees` further around Z.
pub fn spin(part: &Part, rotation: &Rotation, degrees: f64) -> Rotation {
    let [x, y, z] = rotation.angles;
    place(part, [x, y, z + degrees])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_the_winning_directions() {
        let log = "orientation: 1 0 0, cost:1,\nbest:-0.000449 -0.685060  0.728487, costs:135.5,\t225.5\n";
        assert_eq!(read_directions(log), vec![[-0.000449, -0.685060, 0.728487]]);
    }

    #[test]
    fn chosen_direction_ends_up_vertical() {
        for v in [[0.6, 0.0, 0.8], [-0.0057, -0.2517, -0.9678], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]] {
            let r = upright(v);
            let out = [0, 1, 2].map(|i| dot(r[i], v));
            assert!(out[0].abs() < 1e-4 && out[1].abs() < 1e-4 && out[2] > 0.99, "{v:?} -> {out:?}");
            // A pure rotation, never a mirror image.
            let det = r[0][0] * (r[1][1] * r[2][2] - r[1][2] * r[2][1])
                - r[0][1] * (r[1][0] * r[2][2] - r[1][2] * r[2][0])
                + r[0][2] * (r[1][0] * r[2][1] - r[1][1] * r[2][0]);
            assert!((det - 1.0).abs() < 1e-4);
        }
    }

    #[test]
    fn rotated_part_sits_on_the_bed_in_place() {
        let part = Part {
            item: 3,
            name: String::new(),
            transform: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [100.0, 50.0, 5.0]],
            vertices: vec![[-2.0, -1.0, -5.0], [2.0, 1.0, 5.0]],
            triangles: vec![],
        };
        let r = rotate(&part, [0.0, 0.0, -1.0]).unwrap();
        let t: Vec<f64> = r.transform.split(' ').map(|v| v.parse().unwrap()).collect();
        assert_eq!((r.item, t[9], t[10], t[11]), (3, 100.0, 50.0, 5.0));
        assert!(rotate(&part, [0.0, 0.0, 1.0]).is_none());
    }

    /// A closed box, turned by `up` from standing straight.
    fn block(size: Vec3, up: Vec3) -> Part {
        let vertices: Vec<Vec3> =
            (0..8).map(|i| [0, 1, 2].map(|a| if i >> a & 1 == 1 { size[a] / 2.0 } else { -size[a] / 2.0 })).collect();
        let sides = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let r = upright(up);
        let mut transform = [[0.0; 3]; 4];
        for row in 0..3 {
            for col in 0..3 {
                transform[row][col] = r[col][row];
            }
        }
        transform[3] = [100.0, 100.0, 50.0];
        Part {
            item: 0, name: String::new(), transform, vertices,
            triangles: sides.iter().flat_map(|s| [[s[0], s[1], s[2]], [s[0], s[2], s[3]]]).collect(),
        }
    }

    #[test]
    fn faces_point_outwards() {
        for f in faces(&block([10.0, 20.0, 30.0], [0.0, 0.0, 1.0])) {
            assert!(dot(f.normal, f.points[0]) > 0.0);
        }
    }

    #[test]
    fn a_tilted_box_is_laid_on_its_widest_side() {
        // Tilted by an angle that is not on the grid, so only the flat faces can find it.
        let up = [0.0, (37.0f64).to_radians().sin(), (37.0f64).to_radians().cos()];
        let part = block([40.0, 30.0, 10.0], up);
        let r = rotate(&part, stances(&part, 35.0)[0].1[0].0).unwrap();
        let t: Vec<f64> = r.transform.split(' ').map(|v| v.parse().unwrap()).collect();
        assert!((t[8].abs() - 1.0).abs() < 1e-4 && (t[11] - 5.0).abs() < 1e-3, "{t:?}");
    }

    #[test]
    fn a_part_that_stands_well_is_left_alone() {
        let part = block([40.0, 30.0, 10.0], [0.0, 0.0, 1.0]);
        assert!(rotate(&part, stances(&part, 35.0)[0].1[0].0).is_none());
    }

    #[test]
    fn a_turned_part_takes_little_room() {
        // A cube on its edge is 30 x 42 mm, but 51 x 51 if left lying diagonally.
        let part = block([30.0, 30.0, 30.0], [0.0, 0.0, 1.0]);
        let r = rotate(&part, [1.0, 1.0, 0.0]).unwrap();
        let t: Vec<f64> = r.transform.split(' ').map(|v| v.parse().unwrap()).collect();
        let size = |axis: usize| (0..3).map(|row| 30.0 * t[row * 3 + axis].abs()).sum::<f64>();
        assert!((size(0) + size(1) - 72.4).abs() < 0.1, "{} x {}", size(0), size(1));
    }

    #[test]
    fn every_step_gets_its_own_ways_up() {
        let part = block([40.0, 30.0, 10.0], [0.0, 0.0, 1.0]);
        let all = stances(&part, 35.0);
        let sources: Vec<Source> = all.iter().map(|s| s.0).collect();
        assert_eq!(sources, [Source::Flat].into_iter().chain(STEPS.map(Source::Step)).collect::<Vec<_>>());
        for (source, ups) in &all[1..] {
            // A box has six sides: as it is, four more that are flat, and one that is left for the 90 degree steps.
            let left = if *source == Source::Step(90) { 6 - all[0].1.len() } else { PER_SOURCE };
            assert_eq!(ups.len(), left, "{source:?}");
            assert!(ups.iter().all(|u| !close(u.0, [0.0, 0.0, 1.0], SAME)), "{source:?} repeats the part as it is");
        }
        // No way up is sliced twice, and those of one source are not all around the same spot.
        let ups: Vec<(usize, Vec3)> = all.iter().enumerate().flat_map(|(i, s)| s.1.iter().map(move |u| (i, u.0))).collect();
        for (n, a) in ups.iter().enumerate() {
            for b in &ups[n + 1..] {
                assert!(!close(a.1, b.1, if a.0 == b.0 { APART } else { SAME }), "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn the_widest_steps_cover_every_side() {
        assert_eq!(STEPS.map(|s| grid(s).len()), [6, 26, 62, 266]);
        // On its back, on its face, both sides and upside down, for a part whose sides are flat or not.
        let mut leaning = block([40.0, 30.0, 60.0], [0.2, 0.3, 0.9]);
        leaning.triangles.truncate(9); // an open mesh must not matter
        let ups = &stances(&leaning, 35.0)[1].1;
        for side in [[0.0, -1.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, -1.0]] {
            assert!(ups.iter().any(|u| close(u.0, side, SAME)), "{side:?} in {ups:?}");
        }
    }

    #[test]
    fn directions_just_inside_and_outside_the_limit() {
        let at = |degrees: f64| turn([degrees, 0.0, 0.0])[2];
        assert!(close(at(0.0), at(SAME - 0.01), SAME) && !close(at(0.0), at(SAME + 0.01), SAME));
    }

    #[test]
    fn a_part_without_a_mesh_has_nothing_to_try() {
        let part = Part { vertices: vec![], triangles: vec![], ..block([1.0, 1.0, 1.0], [0.0, 0.0, 1.0]) };
        assert!(stances(&part, 35.0).is_empty() && rotate(&part, [0.0, 1.0, 0.0]).is_none());
    }

    #[test]
    fn angles_reproduce_the_placement() {
        // Around X, then Y, then Z: the order in which someone would repeat it in Orca.
        let corner = [1.0, 2.0, 3.0];
        let apply = |m: Mat3, p: Vec3| m.map(|row| dot(row, p));
        let one_by_one = [[90.0, 0.0, 0.0], [0.0, 45.0, 0.0], [0.0, 0.0, 30.0]].iter().fold(corner, |p, a| apply(turn(*a), p));
        let at_once = apply(turn([90.0, 45.0, 30.0]), corner);
        assert!((0..3).all(|i| (one_by_one[i] - at_once[i]).abs() < 1e-9), "{one_by_one:?} {at_once:?}");
        assert!((apply(turn([90.0, 0.0, 0.0]), [0.0, 1.0, 0.0])[2] - 1.0).abs() < 1e-9, "the back goes up");

        let mut part = block([40.0, 30.0, 10.0], [0.0, 0.0, 1.0]);
        for mirrored in [false, true] {
            if mirrored {
                part.transform[0] = part.transform[0].map(|v| -v);
            }
            let r = rotate(&part, [0.0, -1.0, 0.0]).unwrap();
            assert_eq!((r.angles[0].round(), r.angles[1].round()), (270.0, 0.0));
        }
    }

    #[test]
    fn one_axis_leaves_the_others_alone() {
        let mut part = block([40.0, 30.0, 10.0], [0.2, 0.3, 0.9]);
        for mirrored in [false, true] {
            if mirrored {
                part.transform[0] = part.transform[0].map(|v| -v);
            }
            for (i, axis) in [Axis::X, Axis::Y, Axis::Z].into_iter().enumerate() {
                let turns: Vec<Rotation> = around(&part, axis, 35.0).into_iter().map(|t| t.0.unwrap()).collect();
                assert_eq!(turns.len(), AXIS_TURNS);
                for (n, r) in turns.iter().enumerate() {
                    let mut angles = [0.0; 3];
                    angles[i] = ((n + 1) * AXIS_STEP) as f64;
                    assert_eq!(r.angles, angles, "{axis:?}");
                    // Rests on the bed, and what lies along the axis did not move.
                    let t: Vec<f64> = r.transform.split(' ').map(|v| v.parse().unwrap()).collect();
                    let m = [0, 1, 2, 3].map(|row| [t[row * 3], t[row * 3 + 1], t[row * 3 + 2]]);
                    assert!(range(&part, &m, 2).0.abs() < 1e-6);
                    assert!((0..3).all(|row| (m[row][i] - part.transform[row][i]).abs() < 1e-6), "{axis:?}");
                }
            }
        }
        assert_eq!(AXIS_TURNS * AXIS_STEP, 360 - AXIS_STEP, "a whole turn is the part as it is");
    }

    #[test]
    fn any_axes_can_be_picked_together_but_never_none() {
        let around = |list: &[Axis]| Turning::Around(Axes::of(list));
        let [x, y, z] = Axis::ALL;
        assert_eq!(Turning::default(), around(&[x]));
        assert_eq!(around(&[x]).toggled(x), around(&[x]), "the last one stays");
        assert_eq!(around(&[x]).toggled(z), around(&[x, z]));
        assert_eq!(around(&[x, z]).toggled(x), around(&[z]));
        assert_eq!(around(&[x, y, z]).toggled(y), around(&[x, z]));
        assert_eq!(Turning::Both.toggled(y), around(&[y]));
        assert!(!Axis::ALL.into_iter().any(|a| Turning::Both.is_around(a)));
        assert_eq!(Axis::ALL.map(|a| around(&[x, z]).is_around(a)), [true, false, true]);
        assert_eq!(Axes::of(&[z, x, z]).list(), [x, z], "in order, and each once");
    }

    #[test]
    fn axes_read_as_a_choice_and_two_at_once_do_not() {
        let label = |list: &[Axis]| Turning::Around(Axes::of(list)).label();
        assert_eq!(label(&[Axis::Y]), "Y");
        assert_eq!(label(&[Axis::X, Axis::Y]), "X or Y");
        assert_eq!(label(&Axis::ALL), "X, Y or Z");
        assert_eq!(Turning::Both.label(), "X and Y together");
    }

    #[test]
    fn axes_of_older_runs_still_open() {
        let read = |text: &str| serde_json::from_str::<Turning>(text).unwrap();
        assert_eq!(read(r#"{"Around":"Y"}"#), Turning::Around(Axes::of(&[Axis::Y])));
        assert_eq!(read(r#""Both""#), Turning::Both);
        for list in [&[Axis::Z][..], &[Axis::X, Axis::Y], &Axis::ALL] {
            let turning = Turning::Around(Axes::of(list));
            assert_eq!(read(&serde_json::to_string(&turning).unwrap()), turning);
        }
    }

    #[test]
    fn turning_around_one_axis_costs_what_the_way_up_costs() {
        let flat = block([40.0, 30.0, 10.0], AS_IS);
        let cost = |axis, degrees: usize| around(&flat, axis, 35.0)[degrees / AXIS_STEP - 1].1;
        assert!(cost(Axis::X, 90) > 1.0 && cost(Axis::Y, 90) > cost(Axis::X, 90), "stood on ever smaller sides");
        assert!((cost(Axis::X, 180) - 1.0).abs() < 1e-6, "upside down, a box is the same");
        assert!(around(&flat, Axis::Z, 35.0).iter().all(|t| (t.1 - 1.0).abs() < 1e-6), "Z never changes the way up");
        assert!(cost(Axis::X, 15) > cost(Axis::X, 180), "leaning needs support");
    }

    #[test]
    fn a_part_without_a_mesh_stays_as_it_is_around_any_axis() {
        let part = Part { vertices: vec![], triangles: vec![], ..block([1.0, 1.0, 1.0], AS_IS) };
        let turns = around(&part, Axis::X, 0.0);
        assert!(turns.len() == AXIS_TURNS && turns.iter().all(|t| *t == (None, 1.0)));
    }

    #[test]
    fn spinning_keeps_the_way_up() {
        let part = block([40.0, 30.0, 10.0], [0.0, 0.0, 1.0]);
        let numbers = |r: &Rotation| r.transform.split(' ').map(|v| v.parse().unwrap()).collect::<Vec<f64>>();
        let first = rotate(&part, [0.0, 1.0, 0.0]).unwrap();
        for degrees in [0.0, 90.0, 359.0, 360.0] {
            let other = spin(&part, &first, degrees);
            let (a, b) = (numbers(&first), numbers(&other));
            for i in [2, 5, 8, 9, 10, 11] {
                assert!((a[i] - b[i]).abs() < 1e-6, "{degrees}: {a:?} {b:?}");
            }
            assert!(other.angles.iter().all(|v| (0.0..360.0).contains(v)));
        }
        assert_ne!(numbers(&first)[..2], numbers(&spin(&part, &first, 90.0))[..2]);
    }

    #[test]
    fn rotations_from_older_runs_still_open() {
        let old: Rotation = serde_json::from_str(r#"{"item":2,"transform":"1 0 0"}"#).unwrap();
        assert_eq!((old.item, old.angles), (2, [0.0; 3]));
    }

    /// Not a check: `PROJECT=a.3mf PLATE=1 cargo test show_stances -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn show_stances() {
        let var = |n: &str| std::env::var(n).unwrap();
        let project = crate::project::Project::load(var("PROJECT").as_ref()).unwrap();
        for part in project.parts(var("PLATE").parse().unwrap()).unwrap() {
            let (start, faces) = (std::time::Instant::now(), faces(&part));
            let angle = project.number("support_threshold_angle").unwrap_or(0.0);
            println!("part {}: {} faces", part.item, faces.len());
            for (source, ups) in stances(&part, angle) {
                println!("  {}", source.label());
                for (up, cost) in ups {
                    let (s, [x, y]) = (stand(&faces, up, angle), tilt(up));
                    println!("    x {x:.0} y {y:.0} cost {cost:.2} support {:.0} height {:.1} hold {:.2}", s.support, s.height, s.hold);
                }
            }
            println!("  {:?}", start.elapsed());
        }
    }
}
