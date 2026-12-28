//! Estimates how firmly each part is held down while it prints.
//!
//! The nozzle pushes a part sideways, and the push levers harder on the bed the taller the
//! part gets. What resists it is the area stuck to the bed and how far that area spreads.
//! Supports help a little: they are made to come off, so their contact counts for less.
//! Brims are left out. A 0.2 mm brim tears off a narrow foot, which is how the print that
//! led to this check failed.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Below this a part may be knocked loose.
pub const STURDY: f64 = 1.0;
/// Between this and sturdy only options that trade safety for speed may go.
/// The print that came loose scored 0.25.
pub const SHAKY: f64 = 0.5;
/// How much support contact counts compared with the bed. A guess: contact made to break
/// away holds little, but the order of the orientations compared was the same from 0.02 to 0.3.
pub const SUPPORT_SHARE: f64 = 0.02;
/// Support this close under a part holds it, in mm.
const REACH: f64 = 0.45;

/// How one part is held.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Hold {
    pub part: String,
    /// 1.0 is the least that counts as sturdy.
    pub score: f64,
    /// Area of the part itself on the bed, in mm2.
    pub foot: f64,
    pub height: f64,
    /// What the score would be without its supports. None in runs from before 0.7.
    #[serde(default)]
    pub own: Option<f64>,
}

/// Contact with whatever holds a part: position and weight in mm2.
pub type Contact = ([f64; 2], f64);

/// Resistance to being tipped over the weakest way, divided by height.
pub fn firmness(contacts: &[Contact], height: f64) -> f64 {
    let total: f64 = contacts.iter().map(|c| c.1).sum();
    if total <= 0.0 || height <= 0.0 {
        return 0.0;
    }
    let mean = [0, 1].map(|a| contacts.iter().map(|c| c.0[a] * c.1).sum::<f64>() / total);
    let weakest = (0..12)
        .map(|i| {
            let (sin, cos) = (i as f64 * std::f64::consts::PI / 12.0).sin_cos();
            let (mut inertia, mut edge) = (0.0, 0.0f64);
            for (p, w) in contacts {
                let d = (p[0] - mean[0]) * cos + (p[1] - mean[1]) * sin;
                inertia += w * d * d;
                edge = edge.max(d.abs());
            }
            // Half a line width, so that a single line is not infinitely thin.
            (inertia + total * 0.02) / (edge + 0.2)
        })
        .fold(f64::MAX, f64::min);
    weakest / height
}

#[derive(Default)]
struct Part {
    foot: Vec<Contact>,
    rest: Vec<Contact>,
    top: f64,
}

/// Fed with the printed lines of a file, in order.
#[derive(Default)]
pub struct Meter {
    parts: HashMap<u16, Part>,
    /// Height of the last support line and part line in each 1 mm cell.
    cells: HashMap<(i32, i32), (f64, f64)>,
}

impl Meter {
    pub fn line(&mut self, support: bool, part: u16, layer: u32, from: [f64; 2], to: [f64; 2], width: f64, z: f64) {
        let length = (to[0] - from[0]).hypot(to[1] - from[1]);
        let steps = (length / 0.5).ceil().max(1.0) as usize;
        for i in 0..steps {
            let t = (i as f64 + 0.5) / steps as f64;
            let p = [0, 1].map(|a| from[a] + (to[a] - from[a]) * t);
            let cell = self.cells.entry((p[0].floor() as i32, p[1].floor() as i32)).or_insert((-9.0, -9.0));
            if support {
                cell.0 = z;
                continue;
            }
            let own = self.parts.entry(part).or_default();
            own.top = own.top.max(z);
            if layer <= 1 {
                own.foot.push((p, length / steps as f64 * width));
            } else if cell.0 > cell.1 && z > cell.0 && z - cell.0 < REACH {
                own.rest.push((p, 1.0));
            }
            cell.1 = z;
        }
    }

    /// `names` holds the number given to each named part.
    pub fn finish(self, names: &HashMap<&str, u16>) -> Vec<Hold> {
        let mut list: Vec<Hold> = self
            .parts
            .into_iter()
            .map(|(number, p)| {
                let part = names.iter().find(|n| *n.1 == number).map_or(String::new(), |n| n.0.to_string());
                let foot = p.foot.iter().map(|c| c.1).sum();
                let own = Some(firmness(&p.foot, p.top));
                let contacts: Vec<Contact> =
                    p.foot.into_iter().chain(p.rest.into_iter().map(|(at, w)| (at, w * SUPPORT_SHARE))).collect();
                Hold { part, score: firmness(&contacts, p.top), foot, height: p.top, own }
            })
            .collect();
        list.sort_by(|a, b| a.score.total_cmp(&b.score));
        list
    }
}

/// Whether every part is held well enough: sturdy if asked, and otherwise not shaky.
pub fn firm_enough(list: &[Hold], sturdy: bool) -> bool {
    list.iter().all(|h| h.score >= if sturdy { STURDY } else { SHAKY })
}

/// Whether no part is both shaky and clearly less firm than it is now.
pub fn as_firm_as(new: &[Hold], now: &[Hold]) -> bool {
    new.iter().all(|h| {
        let old = now.iter().find(|o| o.part == h.part).map_or(f64::MAX, |o| o.score * 0.9);
        h.score >= SHAKY.min(old)
    })
}

impl Hold {
    /// The part's name as the project has it; the slicer adds a number and a copy.
    pub fn name(&self) -> &str {
        self.part.split(" id:").next().unwrap_or("")
    }

    /// Whether it stands on supports alone, so that its score rests on a guess. A thin edge can have
    /// more than `FOOT` and hold nothing: 14.5 mm of two lines wide scored 0.01 under a 116 mm part,
    /// and came out messy. A small, low part can have a tiny foot and still stand well on it.
    pub fn on_supports(&self) -> bool {
        match self.own {
            Some(own) => own < SHAKY || (self.foot < FOOT && own < STURDY),
            None => self.foot < FOOT,
        }
    }
}

/// A part with less of its own on the bed than this, in mm2, relies on its supports.
const FOOT: f64 = 10.0;

/// From 0 when everything is sturdy to 1 when nothing is held at all. How well supports hold is
/// only an estimate, so relying on them alone counts a little even if the score is good.
pub fn shakiness(list: &[Hold]) -> f64 {
    let one = |h: &Hold| (1.0 - h.score / STURDY).max(if h.on_supports() { 0.25 } else { 0.0 });
    list.iter().map(one).sum::<f64>() / list.len().max(1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square of printed lines, one per mm.
    fn slab(m: &mut Meter, support: bool, part: u16, layer: u32, size: f64, z: f64) {
        for y in 0..size as i32 {
            let y = y as f64 + 0.5;
            m.line(support, part, layer, [0.0, y], [size, y], 1.0, z);
        }
    }

    fn tower(foot: f64, height: f64) -> Hold {
        let mut m = Meter::default();
        slab(&mut m, false, 1, 1, foot, 0.2);
        m.line(false, 1, 9, [0.0, 0.0], [1.0, 0.0], 0.4, height);
        m.finish(&HashMap::from([("tower", 1)])).remove(0)
    }

    #[test]
    fn wide_and_low_is_firmer() {
        assert!((tower(10.0, 50.0).foot - 100.0).abs() < 1e-6 && tower(10.0, 50.0).part == "tower");
        assert!(tower(10.0, 50.0).score > 3.0 * tower(5.0, 50.0).score);
        assert!((tower(10.0, 50.0).score / tower(10.0, 100.0).score - 2.0).abs() < 1e-6);
        assert!(tower(3.0, 55.0).score < SHAKY && tower(20.0, 50.0).score > STURDY);
    }

    #[test]
    fn a_part_on_supports_alone_is_recognised() {
        let part = |foot, own| Hold { score: 2.0, foot, own, ..Default::default() }.on_supports();
        assert!(part(FOOT - 0.01, Some(SHAKY)) && !part(FOOT, Some(SHAKY)) && !part(FOOT + 0.01, Some(SHAKY)));
        assert!(part(500.0, Some(SHAKY - 0.01)) && !part(500.0, Some(SHAKY + 0.01)), "a foot that does not hold is no foot");
        assert!(part(1.0, Some(STURDY - 0.01)) && !part(1.0, Some(STURDY)), "a low part can stand on a tiny foot");
        assert!(part(1.0, None) && !part(50.0, None), "runs from before the score of the foot was kept");
        // The same 3 x 3 mm foot under a tall and a low part.
        assert!(tower(3.0, 55.0).on_supports() && !tower(3.0, 1.0).on_supports());
        let old: Hold = serde_json::from_str(r#"{"part":"a","score":1.5,"foot":2.0,"height":50.0}"#).unwrap();
        assert!(old.own.is_none() && old.on_supports());
    }

    #[test]
    fn a_thin_edge_is_no_foot() {
        // The body that was printed on 2026-12-27: two lines of 14.5 mm, supports around them, 116 mm tall.
        let mut m = Meter::default();
        for y in [0.0, 0.5] {
            m.line(false, 1, 1, [0.0, y], [14.5, y], 0.5, 0.2);
        }
        slab(&mut m, true, 1, 20, 60.0, 4.0);
        slab(&mut m, false, 1, 21, 60.0, 4.2);
        m.line(false, 1, 99, [0.0, 0.0], [1.0, 0.0], 0.5, 116.0);
        let h = m.finish(&HashMap::new()).remove(0);
        assert!(h.foot > FOOT && h.score > STURDY && h.on_supports(), "{h:?}");
        assert!(!tower(20.0, 116.0).on_supports());
    }

    #[test]
    fn supports_do_not_count_in_the_score_of_the_foot() {
        let mut m = Meter::default();
        slab(&mut m, false, 1, 1, 3.0, 0.2);
        slab(&mut m, true, 1, 20, 30.0, 4.0);
        slab(&mut m, false, 1, 21, 30.0, 4.2);
        let h = m.finish(&HashMap::new()).remove(0);
        assert!((h.own.unwrap() - tower(3.0, 4.2).score).abs() < 1e-9 && h.own.unwrap() < h.score);
    }

    #[test]
    fn a_strip_is_only_as_firm_as_its_narrow_side() {
        let strip = |w: usize, l: usize| -> f64 {
            let all: Vec<Contact> = (0..w * l).map(|i| ([(i % w) as f64, (i / w) as f64], 1.0)).collect();
            firmness(&all, 50.0)
        };
        assert!(strip(10, 10) > 2.0 * strip(2, 50));
        assert!((strip(4, 25) - strip(25, 4)).abs() < 1e-9);
    }

    #[test]
    fn support_under_a_part_helps() {
        let held = |support: bool| {
            let mut m = Meter::default();
            slab(&mut m, false, 1, 1, 3.0, 0.2);
            if support {
                slab(&mut m, true, 1, 20, 30.0, 4.0);
            }
            slab(&mut m, false, 1, 21, 30.0, 4.2);
            slab(&mut m, false, 1, 22, 30.0, 4.4); // resting on itself, not counted again
            m.finish(&HashMap::new()).remove(0).score
        };
        assert!(held(true) > 5.0 * held(false));
    }

    #[test]
    fn each_part_is_compared_with_itself() {
        let hold = |part: &str, score| Hold { part: part.into(), score, foot: 50.0, ..Default::default() };
        let now = [hold("fin", 0.1), hold("helmet", 1.4)];
        assert!(as_firm_as(&now, &now) && !firm_enough(&now, false));
        assert!(firm_enough(&now[1..], true) && !firm_enough(&[hold("helmet", 0.6)], true));
        assert!(as_firm_as(&[hold("fin", 0.1), hold("helmet", 0.6)], &now));
        assert!(!as_firm_as(&[hold("fin", 0.1), hold("helmet", 0.25)], &now));
        assert!((shakiness(&now) - 0.45).abs() < 1e-9 && shakiness(&[]) == 0.0);
        assert_eq!(shakiness(&[Hold { score: 2.0, foot: 1.0, ..Default::default() }]), 0.25);
    }
}
