//! Finds good ways up for a part, and turns them into placements for the project file.
//!
//! Orca's auto-orient gives a single answer and does not say how well the part will stand.
//! `stances` scores a whole range of directions from the mesh alone, so that only the
//! promising ones need to be sliced.

use std::collections::HashMap;

use crate::hold::{firmness, Contact, STURDY, SUPPORT_SHARE};
use crate::project::Part;

type Vec3 = [f64; 3];
type Mat3 = [[f64; 3]; 3];

/// A new placement for one part (`item` counts the project's build items).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Rotation {
    pub item: usize,
    pub transform: String,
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

/// The smallest rotation that points `v` straight up.
fn upright(v: Vec3) -> Mat3 {
    let len = dot(v, v).sqrt();
    let v = v.map(|c| c / len);
    if v[2] < -0.999_999 {
        return [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]];
    }
    // Rodrigues' formula for axis v x z.
    let (x, y, k) = (v[1], -v[0], 1.0 / (1.0 + v[2]));
    [
        [1.0 - y * y * k, x * y * k, y],
        [x * y * k, 1.0 - x * x * k, -x],
        [-y, x, 1.0 - (x * x + y * y) * k],
    ]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Degrees between directions tried, on top of every flat face.
const STEP: usize = 15;
/// Stances closer together than this are the same for our purpose.
const APART: f64 = 10.0;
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

/// Every `STEP` degrees around X and Y, and every flat face big enough to stand on.
fn directions(faces: &[Face]) -> Vec<Vec3> {
    let mut list = Vec::new();
    for x in (0..360).step_by(STEP) {
        for y in (-90i32..=90).step_by(STEP) {
            // Turned straight sideways, the angle around X makes no difference.
            if y.abs() == 90 && x > 0 {
                continue;
            }
            let ((sx, cx), (sy, cy)) = ((x as f64).to_radians().sin_cos(), (y as f64).to_radians().sin_cos());
            list.push([-sy, cy * sx, cy * cx]);
        }
    }
    let mut flat: HashMap<[i32; 3], (f64, Vec3)> = HashMap::new();
    for f in faces {
        let sum = flat.entry(f.normal.map(|v| (v * 50.0).round() as i32)).or_default();
        sum.0 += f.area;
        sum.1 = [0, 1, 2].map(|i| sum.1[i] + f.normal[i] * f.area);
    }
    let mut flat: Vec<(f64, Vec3)> = flat.into_values().filter(|f| f.0 >= 10.0).collect();
    flat.sort_by(|a, b| b.0.total_cmp(&a.0));
    list.extend(flat.iter().take(250).map(|(_, n)| {
        let length = dot(*n, *n).sqrt();
        n.map(|v| -v / length)
    }));
    list
}

/// The most promising ways up, best first: in turn for speed, for speed while standing
/// sturdily, and for standing as firmly as possible.
/// `overhang` is the support threshold angle. Straight up means leaving the part as it is.
/// The number is what each costs in time and support, compared with 1.0 for the part as it is.
pub fn stances(part: &Part, overhang: f64, count: usize) -> Vec<(Vec3, f64)> {
    let faces = faces(part);
    if faces.is_empty() {
        return vec![];
    }
    let overhang = if overhang > 0.0 { overhang.min(80.0) } else { 30.0 };
    let now = stand(&faces, [0.0, 0.0, 1.0], overhang);
    // Some allowance, or parts without any support now would never be turned.
    let spare = 500.0;
    let (support, height) = (now.support + spare, now.height.max(0.1));
    let cost = |s: &Stance| 0.6 * (s.support + spare) / support + 0.4 * s.height / height;
    let shaky = |s: &Stance| (1.0 - s.hold / STURDY).max(0.0);
    let all: Vec<Stance> =
        directions(&faces).into_iter().map(|up| stand(&faces, up, overhang)).chain([now]).collect();

    let mut quick: Vec<&Stance> = all.iter().collect();
    quick.sort_by(|a, b| (cost(a) * (1.0 + 0.5 * shaky(a))).total_cmp(&(cost(b) * (1.0 + 0.5 * shaky(b)))));
    let mut firm: Vec<&Stance> = all.iter().filter(|s| s.hold >= STURDY).collect();
    firm.sort_by(|a, b| cost(a).total_cmp(&cost(b)));

    let mut picked: Vec<(Vec3, f64)> = Vec::new();
    let mut firmest: Vec<&Stance> = all.iter().collect();
    firmest.sort_by(|a, b| (b.hold / cost(b)).total_cmp(&(a.hold / cost(a))));
    let mut lists = [quick.into_iter(), firm.into_iter(), firmest.into_iter()];
    let limit = APART.to_radians().cos();
    while picked.len() < count {
        let new = |picked: &[(Vec3, f64)], s: &&Stance| picked.iter().all(|p| dot(p.0, s.up) < limit);
        let before = picked.len();
        for list in &mut lists {
            if let Some(s) = list.find(|s| new(&picked, s)) {
                picked.push((s.up, cost(s)));
            }
        }
        if picked.len() == before {
            break;
        }
    }
    picked.truncate(count);
    picked
}

/// New placement for a part, resting on the bed and centred where it was.
/// It is turned around Z as well, to take up no more room than before.
/// None if it already stands that way.
pub fn rotate(part: &Part, up: Vec3) -> Option<Rotation> {
    let len = dot(up, up).sqrt();
    if len < 0.5 || up[2] / len > 0.99996 || part.vertices.is_empty() {
        return None; // within half a degree
    }
    let tilt = upright(up);
    let old = part.transform;
    let placed = |angle: usize| {
        let (s, c) = (angle as f64).to_radians().sin_cos();
        let turned = [0, 1].map(|i| [0, 1, 2].map(|k| if i == 0 { c * tilt[0][k] - s * tilt[1][k] } else { s * tilt[0][k] + c * tilt[1][k] }));
        let r = [turned[0], turned[1], tilt[2]];
        let mut new = old;
        for row in 0..3 {
            for col in 0..3 {
                new[row][col] = dot(r[col], old[row]);
            }
        }
        new
    };
    let range = |m: &[Vec3; 4], axis: usize| {
        part.vertices.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| {
            let v = p[0] * m[0][axis] + p[1] * m[1][axis] + p[2] * m[2][axis] + m[3][axis];
            (lo.min(v), hi.max(v))
        })
    };
    let size = |m: &[Vec3; 4], axis: usize| {
        let (lo, hi) = range(m, axis);
        hi - lo
    };
    let room = [size(&old, 0), size(&old, 1)];
    let growth = |m: &[Vec3; 4]| (size(m, 0) - room[0]).max(0.0) + (size(m, 1) - room[1]).max(0.0);
    let mut new = placed(0);
    let mut least = growth(&new);
    for angle in (STEP..360).step_by(STEP) {
        let other = placed(angle);
        let grows = growth(&other);
        if grows < least - 0.5 {
            (new, least) = (other, grows);
        }
    }
    for axis in 0..2 {
        let (a, b) = (range(&old, axis), range(&new, axis));
        new[3][axis] += (a.0 + a.1) / 2.0 - (b.0 + b.1) / 2.0;
    }
    new[3][2] -= range(&new, 2).0;
    let transform = new.iter().flatten().map(|v| format!("{v:.9}")).collect::<Vec<_>>().join(" ");
    Some(Rotation { item: part.item, transform })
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
        let best = stances(&part, 35.0, 4);
        assert_eq!(best.len(), 4);
        let r = rotate(&part, best[0].0).unwrap();
        let t: Vec<f64> = r.transform.split(' ').map(|v| v.parse().unwrap()).collect();
        assert!((t[8].abs() - 1.0).abs() < 1e-4 && (t[11] - 5.0).abs() < 1e-3, "{t:?}");
    }

    #[test]
    fn a_part_that_stands_well_is_left_alone() {
        let part = block([40.0, 30.0, 10.0], [0.0, 0.0, 1.0]);
        assert!(rotate(&part, stances(&part, 35.0, 3)[0].0).is_none());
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

    /// Not a check: `PROJECT=a.3mf PLATE=1 cargo test show_stances -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn show_stances() {
        let var = |n: &str| std::env::var(n).unwrap();
        let project = crate::project::Project::load(var("PROJECT").as_ref()).unwrap();
        for part in project.parts(var("PLATE").parse().unwrap()).unwrap() {
            let (start, faces) = (std::time::Instant::now(), faces(&part));
            let angle = project.number("support_threshold_angle").unwrap_or(0.0);
            println!("part {}: {} faces, {} directions", part.item, faces.len(), directions(&faces).len());
            for up in [[0.0, 0.0, 1.0]].into_iter().chain(stances(&part, angle, 10).into_iter().map(|s| s.0)) {
                let s = stand(&faces, up, angle);
                println!("  up {:.2?} support {:.0} height {:.1} hold {:.2}", s.up, s.support, s.height, s.hold);
            }
            println!("  {:?}", start.elapsed());
        }
    }
}
