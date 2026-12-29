//! How one camera keyframe becomes the next.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ease {
    Linear,
    #[default]
    Sine,
    Quad,
    Cubic,
    Quart,
    Quint,
    Expo,
    InSine,
    InQuad,
    InCubic,
    InQuart,
    InQuint,
    OutSine,
    OutQuad,
    OutCubic,
    OutQuart,
    OutQuint,
}
impl Ease {
    pub const ALL: [(Ease, &str); 17] = [
        (Ease::Linear, "Linear"),
        (Ease::Sine, "In and out, sine"),
        (Ease::Quad, "In and out, quad"),
        (Ease::Cubic, "In and out, cubic"),
        (Ease::Quart, "In and out, quart"),
        (Ease::Quint, "In and out, quint"),
        (Ease::Expo, "In and out, expo"),
        (Ease::InSine, "In, sine"),
        (Ease::InQuad, "In, quad"),
        (Ease::InCubic, "In, cubic"),
        (Ease::InQuart, "In, quart"),
        (Ease::InQuint, "In, quint"),
        (Ease::OutSine, "Out, sine"),
        (Ease::OutQuad, "Out, quad"),
        (Ease::OutCubic, "Out, cubic"),
        (Ease::OutQuart, "Out, quart"),
        (Ease::OutQuint, "Out, quint"),
    ];
    /// From 0 to 1 for 0 to 1.
    pub fn at(self, k: f64) -> f64 {
        use std::f64::consts::PI;
        let k = k.clamp(0.0, 1.0);
        let both = |n: i32| if k < 0.5 { 2f64.powi(n - 1) * k.powi(n) } else { 1.0 - (2.0 - 2.0 * k).powi(n) / 2.0 };
        let out = |n: i32| 1.0 - (1.0 - k).powi(n);
        match self {
            Ease::Linear => k,
            Ease::Sine => (1.0 - (PI * k).cos()) / 2.0,
            Ease::Quad => both(2),
            Ease::Cubic => both(3),
            Ease::Quart => both(4),
            Ease::Quint => both(5),
            Ease::Expo if k == 0.0 || k == 1.0 => k,
            Ease::Expo if k < 0.5 => 2f64.powf(20.0 * k - 10.0) / 2.0,
            Ease::Expo => (2.0 - 2f64.powf(10.0 - 20.0 * k)) / 2.0,
            Ease::InSine => 1.0 - (k * PI / 2.0).cos(),
            Ease::InQuad => k.powi(2),
            Ease::InCubic => k.powi(3),
            Ease::InQuart => k.powi(4),
            Ease::InQuint => k.powi(5),
            Ease::OutSine => (k * PI / 2.0).sin(),
            Ease::OutQuad => out(2),
            Ease::OutCubic => out(3),
            Ease::OutQuart => out(4),
            Ease::OutQuint => out(5),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// At a quarter and at three quarters, worked out by hand from the formulas of the plugin.
    #[test]
    fn as_in_the_plugin() {
        let want = [
            (0.25, 0.75),
            (0.146_446_609, 0.853_553_391),
            (0.125, 0.875),
            (0.0625, 0.9375),
            (0.03125, 0.96875),
            (0.015625, 0.984375),
            (0.015625, 0.984375),
            (0.076_120_467, 0.617_316_568),
            (0.0625, 0.5625),
            (0.015625, 0.421875),
            (0.00390625, 0.31640625),
            (0.0009765625, 0.2373046875),
            (0.382_683_432, 0.923_879_533),
            (0.4375, 0.9375),
            (0.578125, 0.984375),
            (0.68359375, 0.99609375),
            (0.7626953125, 0.9990234375),
        ];
        for ((e, name), (a, b)) in Ease::ALL.into_iter().zip(want) {
            assert!((e.at(0.25) - a).abs() < 1e-8 && (e.at(0.75) - b).abs() < 1e-8, "{name}: {} {}", e.at(0.25), e.at(0.75));
            assert!(e.at(0.0).abs() < 1e-12 && (e.at(1.0) - 1.0).abs() < 1e-12, "{name}");
            assert_eq!((e.at(-3.0), e.at(7.0)), (e.at(0.0), e.at(1.0)), "{name}");
            let all: Vec<f64> = (0..=1000).map(|i| e.at(i as f64 / 1000.0)).collect();
            assert!(all.windows(2).all(|w| w[0] <= w[1] && w[1] - w[0] < 0.01), "{name} jumps or goes back");
        }
    }
}
