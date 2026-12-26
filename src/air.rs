//! Finds plastic that is printed over air: the places that can droop.
//!
//! Each layer is compared with whatever lies directly under it, model or support. Short
//! straight lines held at both ends are bridges, which print well, so they do not count.

use serde::{Deserialize, Serialize};

use crate::preview::{Builder, Layer};

/// Less than this on a plate is not worth a warning, in mm2.
pub const MIN_AREA: f64 = 3.0;

const MIN_REACH: f64 = 1.0; // mm past the nearest support before a line counts
const MAX_REACH: f64 = 5.0; // how far to look for support
const MAX_BRIDGE: f64 = 10.0;
const MIN_LINE_AREA: f64 = 0.5;
const STEP: f64 = 0.2;
const SPOT_DISTANCE: f64 = 5.0;
const MAX_SPOTS: usize = 20;

const CELL: f64 = 0.1;
const SIZE: usize = 5000; // cells per side, covering -20..480 mm
const OFFSET: f64 = 20.0;
const UNITS: f64 = 100.0; // stored heights are in 0.01 mm
const MODEL_GAP: i32 = 5;
const SUPPORT_GAP: i32 = 40; // supports may stop a little below the part on purpose

/// One place on a plate, which may span several layers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Spot {
    pub x: f64,
    pub y: f64,
    /// Height of its first layer.
    pub z: f64,
    pub area: f64,
    /// Furthest distance from anything underneath.
    pub reach: f64,
    #[serde(skip)]
    pub(crate) last: [f64; 3],
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Air {
    pub area: f64,
    pub reach: f64,
    /// Largest first.
    pub spots: Vec<Spot>,
}

#[derive(Clone, Copy)]
struct Line {
    from: [f64; 2],
    to: [f64; 2],
    width: f64,
    z: f64,
    support: bool,
    /// Lines printed without a break share a number; 0 is never checked.
    path: u32,
    /// Checked, as opposed to only showing where the path is held.
    counts: bool,
}

/// A stretch of one path with nothing under it.
#[derive(Default)]
struct Stretch {
    points: Vec<[f64; 2]>,
    length: f64,
    area: f64,
    reach: f64,
    held: [bool; 2],
}

impl Stretch {
    fn droops(&self) -> bool {
        let (Some(a), Some(b)) = (self.points.first(), self.points.last()) else { return false };
        let straight = distance(*a, *b) + STEP >= 0.85 * self.length;
        let bridge = self.held == [true, true] && straight && self.length <= MAX_BRIDGE;
        self.reach >= MIN_REACH && self.area >= MIN_LINE_AREA && !bridge
    }
}

fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Follows a print layer by layer.
pub struct Checker {
    /// Height of the latest plastic in each cell; 0 where there is none.
    model: Vec<u16>,
    support: Vec<u16>,
    lines: Vec<Line>,
    height: Option<f64>,
    path: u32,
    last_z: f64,
    spots: Vec<Spot>,
}

impl Default for Checker {
    fn default() -> Self {
        let empty = || vec![0; SIZE * SIZE];
        Self {
            model: empty(), support: empty(), lines: vec![], height: None, path: 1, last_z: 0.0, spots: vec![],
        }
    }
}

impl Checker {
    /// Thickness of the current layer. Only the first value counts; bridges may report their own.
    pub fn height(&mut self, height: f64) {
        self.height.get_or_insert(height);
    }

    /// The nozzle moved without printing.
    pub fn travel(&mut self) {
        self.path += 1;
    }

    pub fn line(&mut self, kind: &str, from: [f64; 2], to: [f64; 2], width: f64, z: f64) {
        let support = kind.starts_with("Support");
        let counts = matches!(kind, "Outer wall" | "Overhang wall" | "Bridge" | "Bottom surface");
        let path = if counts || kind == "Inner wall" { self.path } else { 0 };
        if path == 0 {
            self.path += 1;
        }
        self.lines.push(Line { from, to, width, z, support, path, counts });
    }

    /// Check the layer that was just printed, and remember it for the next one.
    pub fn end_layer(&mut self, preview: &mut Builder) {
        let lines = std::mem::take(&mut self.lines);
        let height = self.height.take();
        let Some(z) = lines.first().map(|l| l.z) else { return };
        let bottom = z - height.unwrap_or(z - self.last_z);
        self.last_z = z;
        // Closer to the bed than this, the bed itself catches it.
        if bottom * UNITS > SUPPORT_GAP as f64 {
            for path in lines.chunk_by(|a, b| a.path == b.path && a.path != 0).filter(|p| p[0].path != 0) {
                for s in self.stretches(path, bottom).iter().filter(|s| s.droops()) {
                    self.note(s, z);
                    for p in &s.points {
                        preview.line(Layer::Air, *p, *p, z);
                    }
                }
            }
        }
        for line in &lines {
            self.fill(line);
        }
    }

    pub fn finish(mut self, preview: &mut Builder) -> Air {
        self.end_layer(preview);
        let round = |v: f64| (v * 100.0).round() / 100.0;
        for s in &mut self.spots {
            (s.x, s.y, s.z, s.area, s.reach) = (round(s.x), round(s.y), round(s.z), round(s.area), round(s.reach));
        }
        self.spots.sort_by(|a, b| b.area.total_cmp(&a.area));
        let area = self.spots.iter().map(|s| s.area).fold(0.0, |a, b| a + b);
        let reach = self.spots.iter().map(|s| s.reach).fold(0.0, f64::max);
        self.spots.truncate(MAX_SPOTS);
        Air { area: round(area), reach, spots: self.spots }
    }

    fn stretches(&self, path: &[Line], bottom: f64) -> Vec<Stretch> {
        let mut all: Vec<Stretch> = Vec::new();
        let mut open: Option<Stretch> = None;
        let (mut first, mut held) = (None, false);
        for line in path {
            let length = distance(line.from, line.to);
            let steps = (length / STEP).ceil().max(1.0);
            for i in 0..steps as usize {
                let t = (i as f64 + 0.5) / steps;
                let p = [0, 1].map(|a| line.from[a] + (line.to[a] - line.from[a]) * t);
                let gap = self.gap(p, bottom);
                let supported = gap < line.width / 2.0;
                first.get_or_insert(supported);
                if supported {
                    if let Some(mut s) = open.take() {
                        s.held[1] = true;
                        all.push(s);
                    }
                } else {
                    let s = open.get_or_insert_with(|| Stretch { held: [held, false], ..Default::default() });
                    s.points.push(p);
                    s.length += length / steps;
                    if line.counts {
                        s.area += length / steps * line.width;
                        s.reach = s.reach.max(gap);
                    }
                }
                held = supported;
            }
        }
        let starts_open = first == Some(false);
        let closed = distance(path[0].from, path[path.len() - 1].to) < 0.6;
        match open {
            // A loop that starts and ends over air: both halves are one stretch.
            Some(mut last) if closed && starts_open && !all.is_empty() => {
                let start = all.remove(0);
                last.points.extend(start.points);
                last.length += start.length;
                last.area += start.area;
                last.reach = last.reach.max(start.reach);
                last.held[1] = start.held[1];
                all.push(last);
            }
            Some(mut last) => {
                last.held[1] = closed && !starts_open;
                all.push(last);
            }
            None if closed && starts_open => {
                if let Some(s) = all.first_mut() {
                    s.held[0] = true;
                }
            }
            None => {}
        }
        all
    }

    /// Distance from a point to the nearest plastic directly below.
    fn gap(&self, p: [f64; 2], bottom: f64) -> f64 {
        let [cx, cy] = p.map(|v| ((v + OFFSET) / CELL) as i32);
        let bottom = (bottom * UNITS).round() as i32;
        let solid = |x: i32, y: i32| {
            if x < 0 || y < 0 || x >= SIZE as i32 || y >= SIZE as i32 {
                return false;
            }
            let i = y as usize * SIZE + x as usize;
            let holds = |top: u16, gap: i32| top > 0 && top as i32 >= bottom - gap;
            holds(self.model[i], MODEL_GAP) || holds(self.support[i], SUPPORT_GAP)
        };
        if solid(cx, cy) {
            return 0.0;
        }
        // Growing squares, until nothing closer can turn up.
        let mut best = MAX_REACH / CELL;
        let mut r = 1;
        while (r as f64) < best {
            let mut look = |dx: i32, dy: i32| {
                if solid(cx + dx, cy + dy) {
                    best = best.min((dx as f64).hypot(dy as f64));
                }
            };
            for i in -r..=r {
                look(i, -r);
                look(i, r);
                look(-r, i);
                look(r, i);
            }
            r += 1;
        }
        best * CELL
    }

    fn fill(&mut self, line: &Line) {
        let r = line.width / 2.0 / CELL;
        let reach = r as i32;
        let top = (line.z * UNITS).round().clamp(1.0, 65535.0) as u16;
        let cells = if line.support { &mut self.support } else { &mut self.model };
        let steps = (distance(line.from, line.to) / CELL).ceil().max(1.0);
        for i in 0..=steps as usize {
            let t = i as f64 / steps;
            let [cx, cy] = [0, 1].map(|a| ((line.from[a] + (line.to[a] - line.from[a]) * t + OFFSET) / CELL) as i32);
            for dy in -reach..=reach {
                for dx in -reach..=reach {
                    let (x, y) = (cx + dx, cy + dy);
                    let inside = ((dx * dx + dy * dy) as f64) <= r * r;
                    if inside && x >= 0 && y >= 0 && x < SIZE as i32 && y < SIZE as i32 {
                        cells[y as usize * SIZE + x as usize] = top;
                    }
                }
            }
        }
    }

    /// Add a stretch to the spot it continues, or start a new one.
    fn note(&mut self, s: &Stretch, z: f64) {
        let n = s.points.len() as f64;
        let [x, y] = [0, 1].map(|a| s.points.iter().map(|p| p[a]).sum::<f64>() / n);
        let near = |spot: &&mut Spot| z - spot.last[2] < 1.0 && distance([x, y], [spot.last[0], spot.last[1]]) < SPOT_DISTANCE;
        match self.spots.iter_mut().find(near) {
            Some(spot) => {
                spot.area += s.area;
                if s.reach > spot.reach {
                    (spot.x, spot.y, spot.reach) = (x, y, s.reach);
                }
                spot.last = [x, y, z];
            }
            None => self.spots.push(Spot { x, y, z, area: s.area, reach: s.reach, last: [x, y, z] }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Lines = Vec<(&'static str, [f64; 2], [f64; 2])>;

    /// Layers are 0.2 mm thick; each is a list of unbroken paths.
    fn check(layers: &[Vec<Lines>]) -> Air {
        let mut c = Checker::default();
        let mut preview = Builder::default();
        for (n, layer) in layers.iter().enumerate() {
            c.end_layer(&mut preview);
            c.height(0.2);
            for path in layer {
                c.travel();
                for (kind, a, b) in path {
                    c.line(kind, *a, *b, 0.4, 0.2 * (n + 1) as f64);
                }
            }
        }
        c.finish(&mut preview)
    }

    fn block(kind: &'static str, x0: f64, x1: f64) -> Vec<Lines> {
        (0..26).map(|i| vec![(kind, [x0, i as f64 * 0.4], [x1, i as f64 * 0.4])]).collect()
    }

    fn tall() -> Vec<Lines> {
        block("Outer wall", 0.0, 10.0)
    }

    /// Out 3 mm over the edge at x = 10, across, and back.
    fn ledge() -> Vec<Lines> {
        vec![vec![
            ("Outer wall", [5.0, 2.0], [13.0, 2.0]),
            ("Overhang wall", [13.0, 2.0], [13.0, 6.0]),
            ("Outer wall", [13.0, 6.0], [5.0, 6.0]),
        ]]
    }

    #[test]
    fn a_ledge_with_nothing_under_it_droops() {
        let air = check(&[tall(), tall(), tall(), ledge()]);
        assert!((2.6..3.0).contains(&air.reach), "{air:?}");
        assert!((3.0..4.5).contains(&air.area), "{air:?}");
        assert_eq!(air.spots.len(), 1);
    }

    #[test]
    fn support_under_the_ledge_holds_it() {
        let mut below = tall();
        below.extend(block("Support interface", 10.0, 14.0));
        assert_eq!(check(&[tall(), tall(), below.clone(), ledge()]), Air::default());
        // Still held when the support stops one layer short, as with a 0.2 mm gap.
        assert_eq!(check(&[tall(), tall(), below, tall(), ledge()]), Air::default());
    }

    #[test]
    fn a_short_bridge_is_fine_and_a_long_one_is_not() {
        let gap = |width: f64| {
            let mut piers = tall();
            piers.extend(block("Outer wall", 10.0 + width, 20.0 + width));
            check(&[piers.clone(), piers.clone(), piers, vec![vec![("Bridge", [5.0, 5.0], [15.0 + width, 5.0])]]])
        };
        assert_eq!(gap(6.0), Air::default());
        assert!(gap(20.0).area > 5.0);
    }

    #[test]
    fn a_part_starting_in_mid_air_is_one_spot() {
        let corners = [[30.0, 2.0], [34.0, 2.0], [34.0, 6.0], [30.0, 6.0], [30.0, 2.0]];
        let ring: Vec<Lines> = vec![corners.windows(2).map(|w| ("Outer wall", w[0], w[1])).collect()];
        let air = check(&[tall(), tall(), tall(), ring.clone(), ring]);
        assert_eq!(air.spots.len(), 1);
        assert_eq!((air.reach, air.spots[0].z), (MAX_REACH, 0.8));
        assert!((air.area - 6.4).abs() < 0.1, "only the first layer counts: {air:?}");
    }

    #[test]
    fn the_bed_catches_what_is_just_above_it() {
        assert_eq!(check(&[block("Outer wall", 0.0, 10.0), ledge()]), Air::default());
        assert!(check(&[tall(), tall(), tall(), ledge()]).area > 3.0);
    }

    #[test]
    fn hidden_walls_and_infill_are_not_checked() {
        let hidden = ["Inner wall", "Sparse infill", "Internal Bridge"]
            .map(|k| vec![(k, [5.0, 2.0], [16.0, 2.0]), (k, [16.0, 2.0], [16.0, 6.0])]);
        assert_eq!(check(&[tall(), tall(), tall(), hidden.to_vec()]), Air::default());
    }
}
