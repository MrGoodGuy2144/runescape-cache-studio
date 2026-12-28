//! Running across the ground instead of on the spot.
use crate::anim::{Motion, Rest};
use crate::backdrop::TILE;
use crate::raster::{Camera, Scene};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Travel {
    #[default]
    Spot,
    /// The camera goes along, the ground passes below.
    Across,
    /// The camera stands still.
    Past,
}
impl Travel {
    pub const ALL: [(Self, &str, &str); 3] = [
        (Self::Spot, "On the spot", "Stays in the middle, on ground that does not move"),
        (Self::Across, "Across the ground", "The camera goes along while the ground passes below"),
        (Self::Past, "Past the camera", "The camera stands still: it comes from one side, passes and leaves on the other. Turn the view to choose from where."),
    ];
}
/// How fast.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Pace {
    /// As fast as the feet push.
    #[default]
    Feet,
    Walk,
    Run,
}
impl Pace {
    pub const ALL: [(Self, &str, &str); 3] = [
        (Self::Feet, "As fast as its feet", "Fits the animation, so that the feet do not slide. Animations that stand still go nowhere."),
        (Self::Walk, "Walking pace", "One tile in 0.6 seconds, as in the game. Also for things that fly or float."),
        (Self::Run, "Running pace", "Two tiles in 0.6 seconds, as in the game. Also for things that fly or float."),
    ];
    /// Units per second along x and z, from what the feet do.
    pub fn speed(self, feet: [f32; 2]) -> [f32; 2] {
        let l = feet[0].hypot(feet[1]);
        // Models look towards -z.
        let way = if l > 0.0 { feet.map(|v| v / l) } else { [0.0, -1.0] };
        match self {
            Self::Feet => feet,
            Self::Walk => way.map(|v| v * WALK),
            Self::Run => way.map(|v| v * WALK * 2.0),
        }
    }
}
/// A tile in each tick of the game.
const WALK: f32 = TILE / 0.6;

/// Which way and how fast an animation moves its model, in units per second. While a foot is on
/// the ground it goes backwards just as fast as the rest should go forwards.
pub fn feet(s: &Scene, rest: &Rest, a: &dyn Motion) -> [f32; 2] {
    const DT: f32 = 0.02;
    // Wings, long weapons and what an aura has on the ground are no feet.
    let own = s.legs.as_ref().map(|m| Rest::new(m));
    let (model, rest) = (s.legs.as_deref().unwrap_or(&s.model), own.as_ref().unwrap_or(rest));
    let mut used = vec![false; model.verts.len()];
    model.parts.iter().flat_map(|p| &p.index).for_each(|i| used[*i as usize] = true);
    let pose = |t: f32| -> Vec<_> { a.pose(model, rest, t).into_iter().zip(&used).filter(|p| *p.1).map(|p| p.0).collect() };
    let n = ((a.length() / DT) as usize).clamp(1, 60);
    let mut all: Vec<[f32; 2]> = (0..n)
        .into_par_iter()
        .flat_map_iter(|i| {
            let t = (a.length() - DT).max(0.0) * i as f32 / n as f32;
            let (p, q) = (pose(t), pose(t + DT * 0.99));
            let (low, high) = p.iter().fold((f32::MAX, f32::MIN), |b, v| (b.0.min(v.0[1]), b.1.max(v.0[1])));
            let near = low + (high - low) * 0.035;
            let touch: Vec<_> = p.iter().zip(&q).filter(|(a, b)| a.0[1] < near && b.0[1] < near).map(|(a, b)| [(b.0[0] - a.0[0]) / DT / 0.99, (b.0[2] - a.0[2]) / DT / 0.99]).collect();
            // The same say for every moment, however many corners are down.
            let step = touch.len().div_ceil(16).max(1);
            touch.into_iter().step_by(step)
        })
        .collect();
    all.retain(|v| v[0].is_finite() && v[1].is_finite());
    // Feet on the ground agree with each other, those in the air and hems of robes do not.
    let close = |a: &[f32; 2], b: &[f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) < 160.0;
    let count = |a: &[f32; 2]| all.iter().filter(|b| close(a, b)).count();
    // Tails and hems may rest while the feet walk: a good number that agree on moving is enough.
    let Some((n, best)) = all.par_iter().filter(|v| v[0].hypot(v[1]) > 200.0).map(|a| (count(a), a)).max_by_key(|x| x.0) else { return [0.0; 2] };
    if n * 5 < count(&[0.0; 2]) * 2 {
        return [0.0; 2];
    }
    let with: Vec<_> = all.iter().filter(|b| close(best, b)).collect();
    let mut v = [0, 1].map(|i| -with.iter().map(|b| b[i]).sum::<f32>() / with.len() as f32);
    let l = v[0].hypot(v[1]);
    if l < 130.0 {
        return [0.0; 2];
    }
    // Straight ahead or sideways, unless it is clearly not.
    for i in 0..2 {
        if v[i].abs() < l * 0.25 {
            v[i] = 0.0;
        }
    }
    let l = v[0].hypot(v[1]);
    // The game knows two speeds; most animations are made for one of them.
    let to = [WALK, WALK * 2.0].into_iter().find(|w| (l / w - 1.0).abs() < 0.25).unwrap_or(l);
    v.map(|x| x / l * to)
}

/// The way past a camera that stands still.
pub struct Path {
    way: [f32; 2],
    /// To the side of the middle, so that it does not run through the camera.
    side: [f32; 2],
    /// Where it comes into view and leaves it, seen from the middle.
    pub from: f32,
    pub to: f32,
}
impl Path {
    /// For a picture this many times as wide as high.
    pub fn new(s: &Scene, cam: &Camera, wide: f32, speed: [f32; 2]) -> Self {
        let l = speed[0].hypot(speed[1]).max(1e-6);
        let way = speed.map(|v| v / l);
        let (r, dist) = (s.radius, s.radius * 3.6);
        let across = [-way[1], way[0]];
        let eye = cam.back([0.0, 0.0, -dist]);
        let off = eye[0] * across[0] + eye[2] * across[1];
        let clear = r * 1.4;
        let aside = if off.abs() < clear && eye[1].abs() < r * 1.6 { off - clear * if off < 0.0 { -1.0 } else { 1.0 } } else { 0.0 };
        let mut p = Self { way, side: across.map(|v| v * aside), from: -3.0 * r, to: 3.0 * r };
        // Distance to the four edges of what the camera sees.
        let (w, h) = if wide > 1.0 { (wide, 1.0) } else { (1.0, 1.0 / wide.max(0.01)) };
        let scale = 0.5 * 3.4 * cam.zoom;
        let seen = |x: f32| {
            let [ox, oz] = p.place(x);
            let q = cam.turn([ox, 0.0, oz]);
            let z = q[2] + dist;
            let out = |v: f32, room: f32| (v * scale - z * room) / scale.hypot(room);
            z > -r && [out(q[0], w * (0.5 - cam.pan[0])), out(-q[0], w * (0.5 + cam.pan[0])), out(-q[1], h * (0.5 - cam.pan[1])), out(q[1], h * (0.5 + cam.pan[1]))].iter().all(|d| *d < r * 1.1)
        };
        // Not from the horizon: that takes too long.
        let step = r * 0.2;
        let hits: Vec<i32> = (-45..=45).filter(|i| seen(*i as f32 * step)).collect();
        if let (Some(a), Some(b)) = (hits.first(), hits.last()) {
            (p.from, p.to) = ((a - 1) as f32 * step, (b + 1) as f32 * step);
        }
        p
    }
    /// Goes on for so much longer, until what it leaves behind is gone as well.
    pub fn trailing(mut self, more: f32) -> Self {
        self.to += more;
        self
    }
    fn place(&self, x: f32) -> [f32; 2] {
        [0, 1].map(|i| self.way[i] * x + self.side[i])
    }
    pub fn length(&self) -> f32 {
        self.to - self.from
    }
    /// The camera with the model at a place of the way.
    pub fn camera(&self, cam: &Camera, x: f32) -> Camera {
        let ground = self.place(x);
        Camera { ground, aim: ground.map(|v| -v), wide: true, ..*cam }
    }
}

/// How often something that takes `once` seconds should repeat, and how far it gets in that time,
/// so that ground which repeats every `unit` looks the same at the end.
pub fn whole(speed: [f32; 2], once: f32, unit: f32, most: usize) -> (usize, [f32; 2]) {
    let far = |n: usize| speed.map(|v| v * once * n as f32);
    let fit = |n: usize| far(n).map(|v| (v / unit).round() * unit);
    let error = |n: usize| {
        let (a, b) = (far(n), fit(n));
        (a[0] - b[0]).hypot(a[1] - b[1]) / a[0].hypot(a[1]).max(1e-6)
    };
    let most = most.max(1);
    let n = (1..=most).find(|n| error(*n) < 0.04).unwrap_or_else(|| (1..=most).min_by(|a, b| error(*a).total_cmp(&error(*b))).unwrap_or(1));
    // Better a jump at the end than no movement at all.
    (n, if fit(n) == [0.0; 2] { far(n) } else { fit(n) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Model, Part, Vertex};

    /// Two feet that take turns: one goes back on the ground, the other forwards through the air.
    struct Walk(f32);
    impl Motion for Walk {
        fn key(&self) -> u32 {
            1
        }
        fn length(&self) -> f32 {
            0.8
        }
        fn pose(&self, m: &Model, _: &Rest, t: f32) -> Vec<([f32; 3], [f32; 3])> {
            let foot = |k: f32| {
                let k = k.rem_euclid(1.0);
                let half = self.0 * 0.2;
                if k < 0.5 { [0.0, 0.0, half * (k * 4.0 - 1.0)] } else { [0.0, 100.0 * (0.5 - (k - 0.75).abs() * 2.0), half * (3.0 - k * 4.0)] }
            };
            m.verts.iter().enumerate().map(|(i, v)| {
                let f = match i / 3 { 0 => foot(t / 0.8), 1 => foot(t / 0.8 + 0.5), _ => [0.0; 3] };
                (std::array::from_fn(|c| v.pos[c] + f[c]), v.normal)
            }).collect()
        }
    }
    fn legs() -> Scene {
        let v = |x: f32, y: f32| Vertex { pos: [x, y, 0.0], normal: [0.0, 0.0, -1.0], hsl: 960, alpha: 255, ..Default::default() };
        let verts = vec![v(-60.0, 0.0), v(-20.0, 0.0), v(-40.0, 5.0), v(20.0, 0.0), v(60.0, 0.0), v(40.0, 5.0), v(-90.0, 300.0), v(90.0, 300.0), v(0.0, 800.0)];
        Scene::new(Model { verts, parts: vec![Part { material: -1, index: (0..9).collect() }], ..Default::default() }, Default::default())
    }

    #[test]
    fn as_fast_as_the_feet() {
        let s = legs();
        let r = Rest::new(&s.model);
        for (feet_speed, want) in [(800.0, WALK), (1650.0, WALK * 2.0), (400.0, 400.0), (0.0, 0.0)] {
            let v = feet(&s, &r, &Walk(feet_speed));
            assert!(v[0].abs() < 1.0 && (v[1] + want).abs() < want * 0.03 + 1.0, "{feet_speed}: {v:?}");
        }
    }
    #[test]
    fn comes_and_goes() {
        let s = legs();
        for (yaw, pitch, wide) in [(0.45, 0.2, 1.0), (1.57, 0.1, 1.6), (0.0, 0.05, 1.6), (3.14, 0.3, 0.7), (4.0, 1.2, 1.0)] {
            let cam = Camera { yaw, pitch, ..Default::default() };
            let p = Path::new(&s, &cam, wide, [0.0, -WALK]);
            assert!(p.from < 0.0 && p.to > 0.0, "{yaw}: {} {}", p.from, p.to);
            let (h, w) = (80, (80.0 * wide) as usize);
            let seen = |x: f32| s.render(w, h, &p.camera(&cam, x), 1).px.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count();
            // It leaves the picture on the side of the camera, and can be seen in between.
            let ends = [seen(p.from), seen(p.to)];
            assert!(ends[0].min(ends[1]) == 0, "{yaw}: {ends:?}");
            assert!((1..20).any(|i| seen(p.from + p.length() * i as f32 / 20.0) > 40), "{yaw}");
        }
    }
    #[test]
    fn ground_fits_at_the_end() {
        let (n, d) = whole([0.0, -WALK * 2.0], 0.72, TILE, 8);
        assert_eq!((n, d), (3, [0.0, -7.0 * TILE]));
        assert_eq!(whole([0.0, -WALK], 0.6, TILE, 8).0, 1);
        assert!(whole([0.0, -100.0], 0.5, 4096.0, 2).1[1] < 0.0);
    }
}
