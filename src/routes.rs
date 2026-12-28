//! Where ships, fairy rings, gliders and so on lead to.
use std::sync::LazyLock;

/// A place on the map: x, y and floor.
pub type Place = (u32, u32, u8);

pub struct Stop {
    pub name: &'static str,
    /// One arrives at the first. The others have icons of the same stop.
    pub at: Vec<Place>,
    /// Nobody can leave from there.
    pub end: bool,
}
pub struct Net {
    pub name: &'static str,
    /// All ways go through the first stop.
    pub hub: bool,
    pub stops: Vec<Stop>,
}
/// A way from one stop to another.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Route {
    /// Such as "Fairy rings"; empty when the game itself says where it leads.
    pub kind: &'static str,
    pub name: &'static str,
    pub to: Place,
}

pub static NETS: LazyLock<Vec<Net>> = LazyLock::new(|| read(include_str!("routes.txt")).expect("routes.txt"));

impl Net {
    pub fn from(&self, stop: usize) -> impl Iterator<Item = Route> + '_ {
        let ways = self.stops.iter().enumerate().filter(move |(i, _)| *i != stop && (!self.hub || stop == 0 || *i == 0) && !self.stops[stop].end);
        ways.map(|(_, s)| Route { kind: self.name, name: s.name, to: s.at[0] })
    }
}

fn read(text: &'static str) -> Option<Vec<Net>> {
    let mut out: Vec<Net> = vec![];
    for line in text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if let Some(name) = line.strip_prefix("= ") {
            let hub = name.strip_suffix(" *");
            out.push(Net { name: hub.unwrap_or(name), hub: hub.is_some(), stops: vec![] });
            continue;
        }
        let end = line.strip_suffix(" >");
        let mut parts = end.unwrap_or(line).split(" @ ");
        let name = parts.next()?;
        let at = parts.map(place).collect::<Option<Vec<_>>>().filter(|a| !a.is_empty())?;
        out.last_mut()?.stops.push(Stop { name, at, end: end.is_some() });
    }
    Some(out)
}
pub fn place(s: &str) -> Option<Place> {
    let mut v = s.split(',').map(|n| n.trim().parse::<u32>().ok());
    Some((v.next()??, v.next()??, v.next().unwrap_or(Some(0))? as u8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads() {
        let n = read("# note\n= Boats *\nA @ 1,2\nB @ 3,4,1 @ 5,6\nC @ 7,8 >").unwrap();
        let to = |i| n[0].from(i).map(|r| r.name).collect::<Vec<_>>();
        assert_eq!((to(0), to(1), to(2)), (vec!["B", "C"], vec!["A"], vec![]));
        assert_eq!(n[0].stops[1].at, [(3, 4, 1), (5, 6, 0)]);
        assert!(read("= X\nA").is_none() && read("= X\nA @ 1").is_none() && read("A @ 1,2").is_none());
        // The list itself.
        for n in NETS.iter() {
            assert!(n.stops.len() > 1 && n.stops.iter().all(|s| s.at.iter().all(|p| p.2 < 4)), "{}", n.name);
            assert!(n.stops.iter().enumerate().all(|(i, s)| n.stops[..i].iter().all(|o| o.name != s.name)), "{}", n.name);
        }
    }
}
