//! The other way round: what uses a model, a sprite, a sound or anything else.
use crate::cache::{Cache, Kind, var_type};
use crate::core::idx;
use crate::export::Progress;
use crate::gui::Page;
use crate::schema::Ty;
use anyhow::Result;
use rayon::prelude::*;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::Ordering::Relaxed;

/// The page of something a number in the game data can stand for.
pub fn page_of(target: &str) -> Option<Page> {
    Some(match target {
        "model" => Page::Models,
        "sprite" => Page::Sprites,
        "sound" => Page::Sounds,
        "music" => Page::Music,
        "param" => Page::Data(Kind::Param),
        t => Page::Data(Kind::from_target(t)?),
    })
}

/// One thing that uses another, and by which of its properties.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct User {
    pub page: Page,
    pub id: u32,
    field: u32,
}
pub struct Used {
    of: HashMap<(Page, u32), Vec<User>>,
    fields: Vec<String>,
}

/// Every number in a value that points at something.
fn walk(v: &Value, ty: &Ty, found: &mut dyn FnMut(&'static str, u32)) {
    match v {
        Value::Array(a) => a.iter().for_each(|x| walk(x, ty, found)),
        Value::Object(m) => m.iter().for_each(|(k, x)| {
            if let Some(t) = ty.sub(k) {
                walk(x, t, found);
            }
        }),
        Value::Number(n) => {
            if let (Some(t), Some(n)) = (ty.target(), number(n)) {
                found(t, n);
            }
        }
        _ => {}
    }
}
/// Some numbers mean nothing at all.
fn number(n: &serde_json::Number) -> Option<u32> {
    n.as_u64().filter(|n| !matches!(n, 0xffff | 0xff_ffff | 0x7fff_ffff | 0xffff_ffff)).map(|n| n as u32)
}
/// What one config points at: kind of thing, number and property.
fn links(kind: Kind, m: &Map<String, Value>, types: &HashMap<u32, &'static str>, found: &mut dyn FnMut(&'static str, u32, &str)) {
    let ty = |k: &str| m.get(k).and_then(Value::as_u64).map_or("", |t| var_type(t as u32));
    for (k, v) in m {
        match (k.as_str(), v) {
            ("params", Value::Object(p)) => {
                for (n, v) in p {
                    let Ok(n) = n.parse::<u32>() else { continue };
                    found("param", n, "parameter");
                    if let (Some(t), Some(v)) = (types.get(&n), v.as_number().and_then(number)) {
                        found(t, v, &format!("param {n}"));
                    }
                }
            }
            ("text_values" | "number_values" | "text_list" | "number_list", _) if kind == Kind::Enum => {
                let (kt, vt) = (ty("key_type"), ty("value_type"));
                for e in v.as_array().or_else(|| v["values"].as_array()).into_iter().flatten() {
                    for (t, x, name) in [(kt, &e["key"], "key"), (vt, &e["value"], "value")] {
                        if let Some(x) = x.as_number().and_then(number) {
                            found(t, x, name);
                        }
                    }
                }
            }
            _ => {
                if let Some(t) = kind.schema().field_ty(k) {
                    walk(v, t, &mut |t, n| found(t, n, k));
                }
            }
        }
    }
}

impl Used {
    /// Reads through all game data. Takes a second or two.
    pub fn new(c: &Cache) -> Result<Self> {
        let types: HashMap<u32, &'static str> = c
            .all_raw(Kind::Param)?
            .into_iter()
            .filter_map(|(id, d)| Some((id, var_type(Kind::Param.schema().decode(&d).ok()?.get("type")?["type"].as_u64()? as u32))))
            .collect();
        let known: HashMap<Page, std::collections::BTreeSet<u32>> = [Page::Models, Page::Sprites, Page::Sounds, Page::Music]
            .into_iter()
            .filter_map(|p| Some((p, c.table(p.index()).ok()?.files.keys().copied().collect())))
            .collect();
        let mut fields: BTreeMap<String, u32> = BTreeMap::new();
        let mut of: HashMap<(Page, u32), Vec<User>> = HashMap::new();
        for kind in Kind::ALL {
            let raw = c.all_raw(kind)?;
            let parts: Vec<Vec<(Page, u32, u32, String)>> = raw
                .par_iter()
                .map(|(id, d)| {
                    let mut out: Vec<(Page, u32, u32, String)> = vec![];
                    if let Ok(m) = kind.schema().decode(d) {
                        links(kind, &m, &types, &mut |t, n, field| {
                            let Some(p) = page_of(t) else { return };
                            // Many zeros and other numbers in tables stand for nothing.
                            let real = known.get(&p).is_none_or(|k| k.contains(&n)) && (p, n) != (Page::Data(kind), *id);
                            if real && !out.iter().any(|x| (x.0, x.1) == (p, n)) {
                                out.push((p, n, *id, field.to_string()));
                            }
                        });
                    }
                    out
                })
                .collect();
            for (p, n, id, field) in parts.into_iter().flatten() {
                let next = fields.len() as u32;
                let field = *fields.entry(field).or_insert(next);
                of.entry((p, n)).or_default().push(User { page: Page::Data(kind), id, field });
            }
        }
        // Sprites and models of the game's windows.
        let next = fields.len() as u32;
        let field = *fields.entry("part".into()).or_insert(next);
        let ids: Vec<u32> = c.table(idx::INTERFACES)?.files.keys().copied().collect();
        let parts: Vec<(u32, std::collections::BTreeSet<(Page, u32)>)> = ids
            .into_par_iter()
            .filter_map(|id| {
                let i = crate::interface::Interface::once(c, id).ok()?;
                let of = |p: &crate::interface::Part| [p.what.sprite().map(|s| (Page::Sprites, s)), p.what.model().map(|m| (Page::Models, m))];
                Some((id, i.parts.iter().flat_map(of).flatten().filter(|(p, n)| known.get(p).is_none_or(|k| k.contains(n))).collect()))
            })
            .collect();
        for (id, all) in parts {
            for to in all {
                of.entry(to).or_default().push(User { page: Page::Interfaces, id, field });
            }
        }
        let mut names = vec![String::new(); fields.len()];
        for (f, i) in fields {
            names[i as usize] = match f.strip_prefix("param ").and_then(|n| n.parse().ok()) {
                Some(n) => c.internal("param", n).map_or(f, |n| n.to_lowercase()),
                None => f,
            }
            .replace('_', " ");
        }
        Ok(Self { of, fields: names })
    }
    /// Everything that uses this, ordered by kind and number.
    pub fn of(&self, page: Page, id: u32) -> &[User] {
        self.of.get(&(page, id)).map_or(&[], |v| v)
    }
    pub fn field(&self, u: &User) -> &str {
        &self.fields[u.field as usize]
    }
}

/// The models each texture is on. Has to read every model, which takes a while.
pub fn textures(c: &Cache, p: &Progress) -> Result<HashMap<u32, Vec<u32>>> {
    let have = c.src.present(idx::MODELS)?;
    let ids: Vec<u32> = c.table(idx::MODELS)?.files.keys().copied().filter(|i| have.as_ref().is_none_or(|h| h.contains(i))).collect();
    p.total.store(ids.len(), Relaxed);
    let on = |m: i32| c.material(m as u32).ok().and_then(|m| m.texture);
    let pairs: Vec<(u32, u32)> = ids
        .par_iter()
        .filter(|_| !p.cancel.load(Relaxed))
        .filter_map(|id| {
            p.done.fetch_add(1, Relaxed);
            Some((*id, c.model(*id).ok()?))
        })
        .flat_map_iter(|(id, m)| {
            let mut t: Vec<u32> = m.parts.iter().filter(|p| p.material >= 0).filter_map(|p| on(p.material as i32)).collect();
            t.sort();
            t.dedup();
            t.into_iter().map(move |t| (t, id))
        })
        .collect();
    let mut out: HashMap<u32, Vec<u32>> = HashMap::new();
    for (t, id) in pairs {
        out.entry(t).or_default().push(id);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn used_by() {
        let dir = std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE");
        let c = Cache::new(crate::source::open_dir(std::path::Path::new(&dir)).unwrap(), None);
        let t = crate::sys::Instant::now();
        let u = Used::new(&c).unwrap();
        println!("{} things are used {} times, {} ms", u.of.len(), u.of.values().map(Vec::len).sum::<usize>(), t.elapsed().as_millis());
        // The abyssal whip and its worn model.
        let whip = Page::Data(Kind::Item);
        let m = c.config(Kind::Item, 4151).unwrap();
        for (k, id) in [("models", &m["models"][0]), ("male_model", &m["male_model"])] {
            let v = u.of(Page::Models, id.as_u64().unwrap() as u32);
            let x = v.iter().find(|x| (x.page, x.id) == (whip, 4151)).expect(k);
            assert_eq!(u.field(x), k.replace('_', " "));
        }
        assert!(u.of(whip, 4151).iter().any(|x| x.page == whip), "its note");
        assert!(u.of.values().all(|v| v.is_sorted_by_key(|x| (Kind::ALL.iter().position(|k| Page::Data(*k) == x.page).unwrap_or(99), x.id))));
        assert!(u.of(Page::Sprites, 541).iter().chain(u.of.values().flatten()).any(|x| x.page == Page::Interfaces), "windows of the game");
        for p in [Page::Models, Page::Sprites, Page::Sounds, Page::Music, Page::Data(Kind::Npc), Page::Data(Kind::Struct), Page::Data(Kind::Param)] {
            assert!(u.of.keys().filter(|k| k.0 == p).count() > 20, "{p:?}");
        }
    }

    #[test]
    #[ignore = "needs a game cache: set RSCT_CACHE"]
    fn texture_users() {
        let dir = std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE");
        let c = Cache::new(crate::source::open_dir(std::path::Path::new(&dir)).unwrap(), None);
        let t = crate::sys::Instant::now();
        let u = textures(&c, &Progress::default()).unwrap();
        println!("{} textures on {} models, {} ms", u.len(), u.values().map(Vec::len).sum::<usize>(), t.elapsed().as_millis());
        assert!(u.len() > 1000);
    }
}
