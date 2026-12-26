//! A compact 3D picture of a sliced plate, and a small software renderer for it.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;

use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Layer {
    Model,
    Interface,
    Support,
    Tower,
    /// Parts of the model with nothing under them.
    Air,
}

const LAYERS: usize = 5;

pub const MODEL_COLOR: [u8; 3] = [214, 208, 192];
pub const INTERFACE_COLOR: [u8; 3] = [255, 62, 150];
pub const SUPPORT_COLOR: [u8; 3] = [86, 156, 226];
pub const TOWER_COLOR: [u8; 3] = [140, 140, 146];
pub const AIR_COLOR: [u8; 3] = [255, 126, 0];

const MAGIC: &[u8; 4] = b"OOP2";
const OLD_MAGIC: &[u8; 4] = b"OOP1"; // the same without the last layer
const UNIT: f64 = 0.02; // mm per stored step
const OFFSET: f64 = 50.0; // keeps coordinates positive
const START_CELL: f64 = 0.4;
const TOWER_COARSER: f64 = 2.5;
const MAX_POINTS: usize = 500_000;

/// Merges extrusion lines into evenly spaced surface points.
pub struct Builder {
    cell: f64,
    cells: HashMap<(Layer, u16, u16, u16), ([f32; 3], u32)>,
}

impl Default for Builder {
    fn default() -> Self {
        Self { cell: START_CELL, cells: HashMap::new() }
    }
}

impl Builder {
    pub fn line(&mut self, layer: Layer, from: [f64; 2], to: [f64; 2], z: f64) {
        let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
        let steps = (dx.hypot(dy) / (self.cell * 0.6)).ceil().max(1.0) as usize;
        for i in 0..=steps {
            let t = i as f64 / steps as f64;
            self.add(layer, [from[0] + dx * t, from[1] + dy * t, z], 1);
        }
        if self.cells.len() > MAX_POINTS {
            self.coarsen();
        }
    }

    fn add(&mut self, layer: Layer, p: [f64; 3], weight: u32) {
        // The tower is only context, so it gets by with far fewer points.
        let cell = if layer == Layer::Tower { self.cell * TOWER_COARSER } else { self.cell };
        let c = |v: f64| ((v + OFFSET) / cell).clamp(0.0, 65535.0) as u16;
        let entry = self.cells.entry((layer, c(p[2]), c(p[1]), c(p[0]))).or_default();
        for (sum, v) in entry.0.iter_mut().zip(p) {
            *sum += v as f32 * weight as f32;
        }
        entry.1 += weight;
    }

    fn coarsen(&mut self) {
        self.cell *= 1.5;
        for ((layer, ..), (sum, n)) in std::mem::take(&mut self.cells) {
            self.add(layer, sum.map(|s| (s / n as f32) as f64), n);
        }
    }

    pub fn finish(self) -> Preview {
        let mut cells: Vec<_> = self.cells.into_iter().collect();
        cells.sort_unstable_by_key(|((_, z, y, x), _)| (*z, *y, *x));
        let mut preview = Preview { cell: self.cell as f32, points: Default::default() };
        for ((layer, ..), (sum, n)) in cells {
            preview.points[layer as usize].push(
                sum.map(|s| (((s / n as f32) as f64 + OFFSET) / UNIT).round().clamp(0.0, 65535.0) as u16),
            );
        }
        preview
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preview {
    cell: f32,
    points: [Vec<[u16; 3]>; LAYERS],
}

fn mm(p: &[u16; 3]) -> [f32; 3] {
    p.map(|v| (v as f64 * UNIT - OFFSET) as f32)
}

impl Preview {
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut out = DeflateEncoder::new(Vec::new(), Compression::default());
        for points in &self.points {
            // Differences between neighbours, one axis at a time, compress far better.
            for axis in 0..3 {
                let mut last = 0u16;
                for p in points {
                    out.write_all(&p[axis].wrapping_sub(last).to_le_bytes())?;
                    last = p[axis];
                }
            }
        }
        let mut data = MAGIC.to_vec();
        data.extend(self.cell.to_le_bytes());
        for points in &self.points {
            data.extend((points.len() as u32).to_le_bytes());
        }
        data.extend(out.finish()?);
        std::fs::write(path, data)
    }

    pub fn load(path: &Path) -> Option<Self> {
        let data = std::fs::read(path).ok()?;
        let u32_at = |i: usize| Some(u32::from_le_bytes(data.get(i..i + 4)?.try_into().ok()?));
        let layers = match data.get(..4)? {
            m if m == MAGIC => LAYERS,
            m if m == OLD_MAGIC => LAYERS - 1,
            _ => return None,
        };
        let mut preview = Preview { cell: f32::from_bits(u32_at(4)?), points: Default::default() };
        let mut input = DeflateDecoder::new(data.get(8 + layers * 4..)?);
        for (i, points) in preview.points[..layers].iter_mut().enumerate() {
            let count = u32_at(8 + i * 4)? as usize;
            if count > MAX_POINTS * 4 {
                return None;
            }
            *points = vec![[0; 3]; count];
            let mut raw = vec![0u8; count * 2];
            for axis in 0..3 {
                input.read_exact(&mut raw).ok()?;
                let mut last = 0u16;
                for (p, b) in points.iter_mut().zip(raw.chunks_exact(2)) {
                    last = last.wrapping_add(u16::from_le_bytes([b[0], b[1]]));
                    p[axis] = last;
                }
            }
        }
        Some(preview)
    }

    /// Lowest and highest corner of the parts and their supports.
    pub fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        let mut low = [f32::MAX; 3];
        let mut high = [f32::MIN; 3];
        for p in self.points[..3].iter().flatten().map(mm) {
            for a in 0..3 {
                low[a] = low[a].min(p[a]);
                high[a] = high[a].max(p[a]);
            }
        }
        if low[0] > high[0] { ([0.0; 3], [1.0; 3]) } else { (low, high) }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Camera {
    /// Degrees around the plate; 0 looks from the front.
    pub yaw: f32,
    /// Degrees above the plate; negative looks from below.
    pub pitch: f32,
    pub zoom: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self { yaw: -35.0, pitch: -18.0, zoom: 1.0 }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Show {
    pub supports: bool,
    pub interface: bool,
    pub tower: bool,
    pub air: bool,
    /// Also show interface that is hidden behind the part.
    pub xray: bool,
    /// Hide everything above this fraction of the height.
    pub cut: f32,
}

impl Default for Show {
    fn default() -> Self {
        Self { supports: true, interface: true, tower: false, air: true, xray: false, cut: 1.0 }
    }
}

struct Surface {
    depth: Vec<f32>,
    color: Vec<[u8; 3]>,
}

/// Draw the plate to transparent RGBA pixels.
pub fn render(preview: &Preview, camera: Camera, show: Show, width: usize, height: usize) -> Vec<u8> {
    let (low, high) = preview.bounds();
    let center = [0, 1, 2].map(|a| (low[a] + high[a]) / 2.0);
    let size = [0, 1, 2].map(|a| high[a] - low[a]);
    let radius = (size[0].hypot(size[1]).hypot(size[2]) / 2.0).max(1.0);
    let scale = width.min(height) as f32 / 2.0 / radius * 1.2 * camera.zoom;

    let (sy, cy) = camera.yaw.to_radians().sin_cos();
    let (sp, cp) = camera.pitch.to_radians().sin_cos();
    let right = [cy, sy, 0.0];
    let forward = [-sy * cp, cy * cp, -sp];
    let up = [-sy * sp, cy * sp, cp];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let project = |p: [f32; 3]| {
        let d = [p[0] - center[0], p[1] - center[1], p[2] - center[2]];
        (width as f32 / 2.0 + dot(d, right) * scale, height as f32 / 2.0 - dot(d, up) * scale, dot(d, forward))
    };

    let count = width * height;
    let blank = || Surface { depth: vec![f32::MAX; count], color: vec![[0; 3]; count] };
    let top = low[2] + size[2] * show.cut + 0.01;
    let draw = |surface: &mut Surface, layer: Layer, color: [u8; 3]| {
        let cell = if layer == Layer::Tower { preview.cell * TOWER_COARSER as f32 } else { preview.cell };
        let splat = (cell * scale * 1.35).ceil().clamp(1.0, 60.0) as i32;
        for p in preview.points[layer as usize].iter().map(mm) {
            if p[2] > top {
                continue;
            }
            let (x, y, d) = project(p);
            let (x0, y0) = ((x - splat as f32 / 2.0).round() as i32, (y - splat as f32 / 2.0).round() as i32);
            for py in y0.max(0)..(y0 + splat).min(height as i32) {
                for px in x0.max(0)..(x0 + splat).min(width as i32) {
                    let i = py as usize * width + px as usize;
                    if d < surface.depth[i] {
                        surface.depth[i] = d;
                        surface.color[i] = color;
                    }
                }
            }
        }
    };

    let mut solid = blank();
    draw(&mut solid, Layer::Model, MODEL_COLOR);
    if show.tower {
        draw(&mut solid, Layer::Tower, TOWER_COLOR);
    }
    let mut interface = blank();
    if show.interface {
        draw(&mut interface, Layer::Interface, INTERFACE_COLOR);
        for i in 0..count {
            // The interface touches the part, so let it win ties.
            if interface.depth[i] < f32::MAX && interface.depth[i] < solid.depth[i] + preview.cell * 1.5 {
                solid.depth[i] = interface.depth[i];
                solid.color[i] = INTERFACE_COLOR;
            }
        }
    }
    if show.air {
        let mut air = blank();
        draw(&mut air, Layer::Air, AIR_COLOR);
        for i in 0..count {
            if air.depth[i] < f32::MAX && air.depth[i] < solid.depth[i] + preview.cell * 1.5 {
                solid.depth[i] = air.depth[i];
                solid.color[i] = AIR_COLOR;
            }
        }
    }
    let mut support = blank();
    if show.supports {
        draw(&mut support, Layer::Support, SUPPORT_COLOR);
    }

    let mut out = vec![0u8; count * 4];
    let pixel = 1.0 / scale; // mm
    draw_bed(&mut out, &solid, low, high, width, height, &project);
    let solid_light = light(&solid.depth, width, height, pixel);
    let support_light = if show.supports { light(&support.depth, width, height, pixel) } else { vec![] };
    for i in 0..count {
        let mut under = None;
        if solid.depth[i] < f32::MAX {
            let mut c = solid.color[i].map(|v| v as f32 * solid_light[i]);
            if show.xray && interface.depth[i] < f32::MAX && solid.color[i] != INTERFACE_COLOR {
                c = blend(c, INTERFACE_COLOR.map(f32::from), 0.55);
            }
            under = Some(c);
        }
        if show.supports && support.depth[i] < f32::MAX && support.depth[i] <= solid.depth[i] {
            let c = SUPPORT_COLOR.map(|v| v as f32 * support_light[i]);
            // See-through, so the interface behind the supports stays visible.
            let (c, alpha) = match under {
                Some(u) => (blend(u, c, 0.30), 255.0),
                None => (c, 120.0),
            };
            put(&mut out, i, c, alpha);
        } else if let Some(c) = under {
            put(&mut out, i, c, 255.0);
        }
    }
    out
}

fn put(out: &mut [u8], i: usize, c: [f32; 3], alpha: f32) {
    for a in 0..3 {
        out[i * 4 + a] = c[a].clamp(0.0, 255.0) as u8;
    }
    out[i * 4 + 3] = alpha as u8;
}

fn blend(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] * (1.0 - t) + b[i] * t)
}

/// A faint 10 mm grid at the height of the bed, to show which way is down.
fn draw_bed(
    out: &mut [u8], solid: &Surface, low: [f32; 3], high: [f32; 3], width: usize, height: usize,
    project: &dyn Fn([f32; 3]) -> (f32, f32, f32),
) {
    let snap = |v: f32, up: bool| if up { ((v + 8.0) / 10.0).ceil() * 10.0 } else { ((v - 8.0) / 10.0).floor() * 10.0 };
    let (x0, x1) = (snap(low[0], false), snap(high[0], true));
    let (y0, y1) = (snap(low[1], false), snap(high[1], true));
    let mut line = |a: [f32; 3], b: [f32; 3]| {
        let (p, q) = (project(a), project(b));
        let steps = (p.0 - q.0).abs().max((p.1 - q.1).abs()).ceil().max(1.0) as usize;
        for s in 0..=steps.min(20_000) {
            let t = s as f32 / steps as f32;
            let (x, y, d) = (p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t, p.2 + (q.2 - p.2) * t);
            if x < 0.0 || y < 0.0 || x >= width as f32 || y >= height as f32 {
                continue;
            }
            let i = y as usize * width + x as usize;
            if d < solid.depth[i] {
                put(out, i, [128.0, 132.0, 140.0], 110.0);
            }
        }
    };
    let mut x = x0;
    while x <= x1 {
        line([x, y0, 0.0], [x, y1, 0.0]);
        x += 10.0;
    }
    let mut y = y0;
    while y <= y1 {
        line([x0, y, 0.0], [x1, y, 0.0]);
        y += 10.0;
    }
}

/// Brightness per pixel, from the slope of the (smoothed) depth.
fn light(depth: &[f32], width: usize, height: usize, pixel: f32) -> Vec<f32> {
    let limit = (pixel * 6.0).max(1.2); // larger steps are edges, not slopes
    let mut smooth = depth.to_vec();
    for _ in 0..3 {
        let source = smooth.clone();
        for y in 1..height.saturating_sub(1) {
            for x in 1..width.saturating_sub(1) {
                let i = y * width + x;
                let d = source[i];
                if d == f32::MAX {
                    continue;
                }
                let (mut sum, mut n) = (0.0, 0.0);
                for j in [i - width - 1, i - width, i - width + 1, i - 1, i, i + 1, i + width - 1, i + width, i + width + 1] {
                    if (source[j] - d).abs() < limit {
                        sum += source[j];
                        n += 1.0;
                    }
                }
                smooth[i] = sum / n;
            }
        }
    }
    let mut out = vec![1.0; depth.len()];
    for y in 0..height {
        for x in 0..width {
            let i = y * width + x;
            let d = smooth[i];
            if d == f32::MAX {
                continue;
            }
            let near = |ok: bool, j: usize| (ok && smooth[j] != f32::MAX && (smooth[j] - d).abs() < limit * 2.0).then(|| smooth[j]);
            let slope = |a: Option<f32>, b: Option<f32>| match (a, b) {
                (Some(a), Some(b)) => (b - a) / (4.0 * pixel),
                (Some(a), None) => (d - a) / (2.0 * pixel),
                (None, Some(b)) => (b - d) / (2.0 * pixel),
                _ => 0.0,
            };
            let dx = slope(near(x >= 2, i.wrapping_sub(2)), near(x + 2 < width, i + 2));
            let dy = slope(near(y >= 2, i.wrapping_sub(2 * width)), near(y + 2 < height, i + 2 * width));
            // Normal towards the viewer, lit from the upper left.
            let len = (dx * dx + dy * dy + 1.0).sqrt();
            let lit = (0.79 - dx * 0.35 - dy * 0.50) / len;
            let edge = (x > 0 && depth[i - 1] - depth[i] > limit * 2.0)
                || (y > 0 && depth[i - width] - depth[i] > limit * 2.0);
            out[i] = (0.34 + 0.74 * lit.max(0.0)) * if edge { 0.72 } else { 1.0 };
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Preview {
        let mut b = Builder::default();
        for z in 0..50 {
            b.line(Layer::Model, [10.0, 10.0], [30.0, 10.0], z as f64 * 0.2);
        }
        b.line(Layer::Interface, [10.0, 10.0], [30.0, 10.0], 0.0);
        b.line(Layer::Air, [10.0, 10.0], [10.0, 10.0], 0.0);
        b.finish()
    }

    #[test]
    fn survives_saving() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let preview = sample();
        preview.save(file.path()).unwrap();
        assert_eq!(Preview::load(file.path()), Some(preview.clone()));
        // Runs stored by older versions have no unsupported points.
        let mut old = preview;
        old.points[Layer::Air as usize].clear();
        old.save(file.path()).unwrap();
        let mut data = std::fs::read(file.path()).unwrap();
        data[..4].copy_from_slice(OLD_MAGIC);
        data.drain(24..28);
        std::fs::write(file.path(), data).unwrap();
        assert_eq!(Preview::load(file.path()), Some(old));
        std::fs::write(file.path(), [0u8; 200]).unwrap();
        assert_eq!(Preview::load(file.path()), None);
    }

    #[test]
    fn draws_interface_in_its_color() {
        let has = |show: Show| {
            let camera = Camera { yaw: 0.0, pitch: -60.0, zoom: 1.0 };
            render(&sample(), camera, show, 120, 90)
                .chunks(4)
                .any(|p| p[3] == 255 && p[0] as i32 - p[1] as i32 > 60)
        };
        assert!(has(Show::default()));
        assert!(!has(Show { interface: false, air: false, ..Show::default() }));
    }
}

/// Not a check: `PREVIEW=in.preview PICTURE=out.png VIEW=yaw,pitch cargo test draw_to_file -- --ignored`
#[cfg(test)]
#[test]
#[ignore]
fn draw_to_file() {
    let var = |n: &str| std::env::var(n).unwrap();
    let preview = Preview::load(Path::new(&var("PREVIEW"))).unwrap();
    let view: Vec<f32> = var("VIEW").split(',').map(|v| v.parse().unwrap()).collect();
    let start = std::time::Instant::now();
    let camera = Camera { yaw: view[0], pitch: view[1], zoom: 1.0 };
    let pixels = render(&preview, camera, Show::default(), 700, 560);
    println!("{} points, drawn in {:?}", preview.points.iter().map(Vec::len).sum::<usize>(), start.elapsed());
    image::RgbaImage::from_raw(700, 560, pixels).unwrap().save(var("PICTURE")).unwrap();
}
