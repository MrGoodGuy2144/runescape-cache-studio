//! The game's data on top of a [`Source`]: names, lists, details, pictures, models and sound.
use crate::anim::{self, Animation, Sequence, Skeleton};
use crate::audio::{self, Chunk, Pcm};
use crate::core::*;
use crate::image2d::{self, Img};
use crate::model::{Material, Model};
use crate::raster::{MipMap, Scene, Surface};
use crate::schema::{self, Schema};
use crate::source::{LiveSource, Source};
use anyhow::{Context, Result, anyhow, bail};
use rayon::prelude::*;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Kind {
    Item,
    Npc,
    Object,
    Effect,
    Quest,
    Achievement,
    Enum,
    Struct,
    Param,
}

impl Kind {
    pub const ALL: [Kind; 9] = [
        Kind::Item,
        Kind::Npc,
        Kind::Object,
        Kind::Quest,
        Kind::Achievement,
        Kind::Effect,
        Kind::Enum,
        Kind::Struct,
        Kind::Param,
    ];
    pub fn plural(self) -> &'static str {
        match self {
            Kind::Item => "Items",
            Kind::Npc => "NPCs",
            Kind::Object => "Objects",
            Kind::Effect => "Visual effects",
            Kind::Quest => "Quests",
            Kind::Achievement => "Achievements",
            Kind::Enum => "Enums",
            Kind::Struct => "Structs",
            Kind::Param => "Parameters",
        }
    }
    /// Short name for files and the command line.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Item => "items",
            Kind::Npc => "npcs",
            Kind::Object => "objects",
            Kind::Effect => "effects",
            Kind::Quest => "quests",
            Kind::Achievement => "achievements",
            Kind::Enum => "enums",
            Kind::Struct => "structs",
            Kind::Param => "params",
        }
    }
    pub fn index(self) -> u8 {
        match self {
            Kind::Item => idx::ITEMS,
            Kind::Npc => idx::NPCS,
            Kind::Object => idx::OBJECTS,
            Kind::Effect => idx::EFFECTS,
            Kind::Quest | Kind::Param => idx::CONFIG,
            Kind::Achievement => idx::ACHIEVEMENTS,
            Kind::Enum => idx::ENUMS,
            Kind::Struct => idx::STRUCTS,
        }
    }
    /// The one archive that holds everything, for kinds stored that way.
    fn archive(self) -> Option<u32> {
        match self {
            Kind::Quest => Some(35),
            Kind::Param => Some(11),
            _ => None,
        }
    }
    fn bits(self) -> u32 {
        match self {
            Kind::Npc | Kind::Achievement => 7,
            Kind::Struct => 5,
            _ => 8,
        }
    }
    fn place(self, id: u32) -> (u32, u32) {
        match self.archive() {
            Some(a) => (a, id),
            None => (id >> self.bits(), id & ((1 << self.bits()) - 1)),
        }
    }
    pub fn schema(self) -> &'static Schema {
        match self {
            Kind::Item => schema::item(),
            Kind::Npc => schema::npc(),
            Kind::Object => schema::object(),
            Kind::Effect => schema::effect(),
            Kind::Quest => schema::quest(),
            Kind::Achievement => schema::achievement(),
            Kind::Enum => schema::enums(),
            Kind::Struct => schema::structs(),
            Kind::Param => schema::param(),
        }
    }
    pub fn names(self) -> u32 {
        match self {
            Kind::Item => 36,
            Kind::Npc => 35,
            Kind::Object => 28,
            Kind::Effect => u32::MAX, // no name list exists
            Kind::Quest => 41,
            Kind::Achievement => 89,
            Kind::Enum => 16,
            Kind::Struct => 50,
            Kind::Param => 37,
        }
    }
    pub fn from_target(t: &str) -> Option<Kind> {
        Some(match t {
            "item" => Kind::Item,
            "npc" => Kind::Npc,
            "object" => Kind::Object,
            "quest" => Kind::Quest,
            "achievement" => Kind::Achievement,
            "effect" => Kind::Effect,
            "enum" => Kind::Enum,
            "struct" => Kind::Struct,
            _ => return None,
        })
    }
}

/// Name list for things that are not a [`Kind`].
fn name_file(target: &str) -> Option<u32> {
    Some(match target {
        "model" => 34,
        "sprite" => 49,
        "sound" => 64,
        "music" => 69,
        "animation" => 44,
        "animset" => 5,
        "category" => 9,
        "cursor" => 12,
        "material" => 32,
        "varp" => 61,
        "param" => 37,
        t => return Kind::from_target(t).map(Kind::names),
    })
}

pub const SKILLS: [&str; 29] = [
    "Attack", "Defence", "Strength", "Constitution", "Ranged", "Prayer", "Magic", "Cooking", "Woodcutting",
    "Fletching", "Fishing", "Firemaking", "Crafting", "Smithing", "Mining", "Herblore", "Agility", "Thieving",
    "Slayer", "Farming", "Runecrafting", "Hunter", "Construction", "Summoning", "Dungeoneering", "Divination",
    "Invention", "Archaeology", "Necromancy",
];

/// What a script value type number stands for.
pub fn var_type(t: u32) -> &'static str {
    match t {
        0 => "number",
        1 => "boolean",
        3 => "quest",
        6 => "animation",
        11 => "music",
        13 | 33 => "item",
        14 | 57 => "sound",
        17 => "skill",
        22 => "position",
        23 => "sprite",
        26 => "enum",
        30 => "object",
        31 => "model",
        32 => "npc",
        36 => "text",
        37 => "effect",
        41 => "category",
        73 => "struct",
        102 => "material",
        131 => "achievement",
        _ => "",
    }
}

/// Text ids and their Jagex names.
#[derive(Default)]
pub struct Names {
    data: Vec<u8>,
    at: HashMap<u32, u32>,
}
impl Names {
    fn parse(data: Vec<u8>) -> Result<Self> {
        let mut r = Reader::new(&data);
        let (format, n) = (r.u32()?, r.u32()? as usize);
        let base = 8 + n * if format == 2 { 8 } else { 4 };
        if base > data.len() {
            bail!("name list is cut off");
        }
        let mut at = HashMap::with_capacity(n);
        for i in 0..n as u32 {
            let id = if format == 2 { r.u32()? } else { i };
            let o = r.u32()?;
            if o != u32::MAX && base + (o as usize) < data.len() {
                at.insert(id, base as u32 + o);
            }
        }
        Ok(Self { at, data })
    }
    pub fn by_name(&self) -> HashMap<String, u32> {
        self.at.keys().filter_map(|id| Some((self.get(*id)?.to_lowercase(), *id))).collect()
    }
    pub fn get(&self, id: u32) -> Option<String> {
        let mut r = Reader { data: &self.data, pos: *self.at.get(&id)? as usize };
        r.string().ok().filter(|s| !s.is_empty())
    }
}

/// One line of a list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub id: u32,
    pub name: String,
    pub internal: String,
    /// Lower case text the search looks through.
    pub find: String,
    pub note: String,
    /// RuneScore of an achievement.
    pub score: Option<u32>,
    /// When its file was added or last changed, in seconds since 1970. Unknown for game data,
    /// where one file holds many things.
    pub date: Option<u32>,
    pub tags: Vec<Tag>,
}
/// A category this row belongs to, such as Difficulty: Master.
#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
    pub group: &'static str,
    /// Position among the categories of the group; equal ones are sorted by name.
    pub order: u32,
    pub name: String,
}
fn tag(group: &'static str, order: u32, name: impl Into<String>) -> Tag {
    Tag { group, order, name: name.into() }
}

/// The filter menus of a list: for each group the categories with their number of rows.
pub type Groups = Vec<(&'static str, Vec<(String, usize)>)>;
pub fn groups(rows: &[Row]) -> Groups {
    let mut n: BTreeMap<(&'static str, u32, &str), usize> = BTreeMap::new();
    let mut order: Vec<&'static str> = vec![];
    for t in rows.iter().flat_map(|r| &r.tags) {
        if !order.contains(&t.group) {
            order.push(t.group);
        }
        *n.entry((t.group, t.order, &t.name)).or_default() += 1;
    }
    order.sort_by_key(|g| GROUPS.iter().position(|x| x == g));
    let menu = |g: &'static str| {
        // Rare free-form names would only make these menus endless.
        let least = match g {
            "Name" => 40,
            "Action" | "Game group" => 5,
            _ => 1,
        };
        (g, n.iter().filter(|(k, c)| k.0 == g && **c >= least).map(|(k, c)| (k.2.to_string(), *c)).collect::<Vec<_>>())
    };
    order.into_iter().map(menu).filter(|m| !m.1.is_empty()).collect()
}
const GROUPS: [&str; 18] =
    ["Type", "Category", "Subcategory", "Worn on", "Status", "Difficulty", "Length", "Series", "Age", "Level", "Action", "Access", "Properties", "Game group", "Values", "Name", "In the game's menu", "Transform animation"];

/// Grand Exchange categories. The numbers are in the game data, the names are not.
const GE: [&str; 51] = [
    "Miscellaneous", "Ammo", "Arrows", "Bolts", "Construction materials", "Construction products", "Cooking ingredients",
    "Costumes", "Crafting materials", "Familiars", "Farming produce", "Fletching materials", "Food and drink",
    "Herblore materials", "Hunting equipment", "Hunting produce", "Jewellery", "Magic armour", "Magic weapons",
    "Melee armour, low level", "Melee armour, mid level", "Melee armour, high level", "Melee weapons, low level",
    "Melee weapons, mid level", "Melee weapons, high level", "Mining and smithing", "Potions", "Prayer armour",
    "Prayer materials", "Ranged armour", "Ranged weapons", "Runecrafting", "Runes, spells and teleports", "Seeds",
    "Summoning scrolls", "Tools and containers", "Woodcutting products", "Pocket items", "Stone spirits", "Salvage",
    "Firemaking products", "Archaeology materials", "Wood spirits", "Necromancy armour", "Necromancy weapons",
    "Necromancy materials", "Divination energy", "Tokens and codices", "Pyramid Plunder artefacts", "Hybrid armour",
    "Barbarian Assault tickets",
];
fn worn_on(slot: u32) -> &'static str {
    match slot {
        0 => "Head",
        1 => "Back",
        2 => "Neck",
        3 => "Main hand",
        4 => "Body",
        5 => "Off-hand",
        7 => "Legs",
        9 => "Hands",
        10 => "Feet",
        12 => "Finger",
        13 => "Quiver",
        14 => "Aura",
        17 => "Pocket",
        18 => "Wings",
        _ => "Other",
    }
}
/// First letter large, the rest small, no underscores.
pub fn nice(s: &str) -> String {
    let s = s.replace('_', " ").to_lowercase();
    let mut c = s.trim().chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}
/// The first word of an internal name; related things share it.
fn first_word(internal: &str) -> Option<Tag> {
    let w = internal.split('_').next().filter(|w| w.len() > 1 && *w != internal)?;
    Some(tag("Name", 0, w))
}
impl Row {
    pub fn new(id: u32, name: String, internal: String, note: String) -> Self {
        let find = format!("{} {} {}", name.to_lowercase(), internal.to_lowercase(), internal.replace('_', " ").to_lowercase());
        Self { id, name, internal, find, note, score: None, date: None, tags: vec![] }
    }
    pub fn title(&self) -> &str {
        if !self.name.is_empty() {
            &self.name
        } else if !self.internal.is_empty() {
            &self.internal
        } else {
            "(no name)"
        }
    }
}

type Entries = Arc<Vec<(u32, Vec<u8>)>>;

pub struct Cache {
    pub src: Arc<dyn Source>,
    pub live: Option<Arc<LiveSource>>,
    /// Fetch files the local cache lacks from Jagex, or on the website from an archive.
    pub download: AtomicBool,
    tables: Mutex<HashMap<(bool, u8), Arc<RefTable>>>,
    recent: Mutex<(u64, HashMap<(u8, u32), (u64, Entries)>)>,
    names: Mutex<HashMap<u32, Arc<Names>>>,
    param_ids: Mutex<Option<HashMap<String, u32>>>,
    by_skeleton: Mutex<Option<HashMap<u32, Vec<u32>>>>,
    lists: Mutex<HashMap<Kind, Arc<Vec<Row>>>>,
    fonts: Mutex<crate::interface::Fonts>,
    pub errors: Mutex<BTreeMap<Kind, Vec<String>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A name without the game's colour codes, such as <col=ffff00>.
pub fn plain(name: &str) -> String {
    let mut out = String::new();
    let mut rest = name;
    while let Some((a, b)) = rest.split_once('<') {
        out += a;
        rest = b.split_once('>').map_or(b, |x| x.1);
    }
    out += rest;
    out.trim().to_string()
}
pub fn text<'a>(m: &'a Map<String, Value>, k: &str) -> &'a str {
    m.get(k).and_then(Value::as_str).unwrap_or("")
}
pub fn num(m: &Map<String, Value>, k: &str) -> Option<u32> {
    m.get(k).and_then(Value::as_u64).map(|v| v as u32)
}
fn pairs(m: &Map<String, Value>, k: &str) -> Vec<(u16, u16)> {
    let one = |v: &Value| Some((v["from"].as_u64()? as u16, v["to"].as_u64()? as u16));
    m.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(one).collect()).unwrap_or_default()
}
fn numbers(v: Option<&Value>) -> Vec<u32> {
    v.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64).map(|x| x as u32).collect()
}

impl Cache {
    pub fn new(src: Arc<dyn Source>, live: Option<Arc<LiveSource>>) -> Self {
        Self {
            src,
            live,
            download: AtomicBool::new(false),
            tables: Default::default(),
            recent: Default::default(),
            names: Default::default(),
            fonts: Default::default(),
            param_ids: Default::default(),
            by_skeleton: Default::default(),
            lists: Default::default(),
            errors: Default::default(),
        }
    }

    fn table_of(&self, live: bool, index: u8) -> Result<Arc<RefTable>> {
        if let Some(t) = lock(&self.tables).get(&(live, index)) {
            return Ok(t.clone());
        }
        let raw = match (live, &self.live) {
            (true, Some(l)) => l.table(index)?,
            // An index the game never downloaded can still be looked at live.
            (_, Some(l)) if self.download.load(Relaxed) => self.src.table(index).or_else(|e| l.table(index).map_err(|_| e))?,
            _ => self.src.table(index)?,
        };
        let t = Arc::new(RefTable::parse(&unpack(&raw)?).with_context(|| format!("file list of index {index}"))?);
        lock(&self.tables).insert((live, index), t.clone());
        Ok(t)
    }
    pub fn table(&self, index: u8) -> Result<Arc<RefTable>> {
        self.table_of(false, index)
    }

    /// Like [`Self::fetch`], but never downloads: for reading through very many files.
    fn fetch_local(&self, index: u8, id: u32) -> Result<(Vec<u8>, Vec<u32>, bool)> {
        let info = self.table(index)?.files.get(&id).cloned();
        let raw = self.src.file(index, id, info.as_ref())?.ok_or_else(|| anyhow!("file {index}/{id} is not here"))?;
        Ok((raw, info.map(|i| i.entries).unwrap_or_default(), self.src.nxt_layout()))
    }
    /// The files of an index that may all be read in one go, or None for every one. The website
    /// does not ask somebody else's site for thousands of files at once.
    pub fn at_hand(&self, index: u8) -> Result<Option<BTreeSet<u32>>> {
        if crate::sys::WEB { self.src.present(index) } else { Ok(None) }
    }
    /// Raw file, its entry numbers and whether it uses the NXT archive layout.
    fn fetch(&self, index: u8, id: u32) -> Result<(Vec<u8>, Vec<u32>, bool)> {
        let info = self.table(index).ok().and_then(|t| t.files.get(&id).cloned());
        if let Some(raw) = self.src.file(index, id, info.as_ref())? {
            return Ok((raw, info.map(|i| i.entries).unwrap_or_default(), self.src.nxt_layout()));
        }
        if let Some(l) = self.live.as_ref().filter(|_| self.download.load(Relaxed)) {
            let t = self.table_of(true, index)?;
            if let Some(i) = t.files.get(&id) {
                // The archive can be older or newer than the game here: versions are never mixed.
                if crate::sys::WEB && info.as_ref().is_none_or(|x| x.crc != i.crc) {
                    bail!("file {index}/{id} is not in this cache, and {} has another version of it", crate::sys::FROM);
                }
                if let Some(raw) = l.file(index, id, Some(i))? {
                    return Ok((raw, i.entries.clone(), false));
                }
            }
        }
        bail!("file {index}/{id} is not in this cache (the game has not downloaded it yet)")
    }
    pub fn file(&self, index: u8, id: u32) -> Result<Vec<u8>> {
        unpack(&self.fetch(index, id)?.0).with_context(|| format!("file {index}/{id}"))
    }
    pub fn entries_once(&self, index: u8, id: u32) -> Result<Vec<(u32, Vec<u8>)>> {
        let (raw, ids, nxt) = self.fetch(index, id)?;
        split(unpack(&raw)?, &ids, nxt).with_context(|| format!("file {index}/{id}"))
    }
    /// A font of the game, made once. None when it cannot be read.
    pub fn font(&self, id: u32) -> Option<Arc<crate::interface::Font>> {
        if let Some(f) = lock(&self.fonts).get(&id) {
            return f.clone();
        }
        let f = crate::interface::Font::new(self, id).ok().map(Arc::new);
        lock(&self.fonts).insert(id, f.clone());
        f
    }
    /// One entry of a file, without keeping the file for later.
    pub fn entry_once(&self, index: u8, id: u32, entry: u32) -> Result<Vec<u8>> {
        self.entries_once(index, id)?.into_iter().find(|e| e.0 == entry).map(|e| e.1).ok_or_else(|| anyhow!("file {index}/{id} has no entry {entry}"))
    }
    pub fn entries(&self, index: u8, id: u32) -> Result<Entries> {
        {
            let mut r = lock(&self.recent);
            r.0 += 1;
            let now = r.0;
            if let Some(e) = r.1.get_mut(&(index, id)) {
                e.0 = now;
                return Ok(e.1.clone());
            }
        }
        let (raw, ids, nxt) = self.fetch(index, id)?;
        let e = Arc::new(split(unpack(&raw)?, &ids, nxt).with_context(|| format!("file {index}/{id}"))?);
        let mut r = lock(&self.recent);
        if r.1.len() >= 48 {
            if let Some(old) = r.1.iter().min_by_key(|x| x.1.0).map(|x| *x.0) {
                r.1.remove(&old);
            }
        }
        let now = r.0;
        r.1.insert((index, id), (now, e.clone()));
        Ok(e)
    }

    pub fn names(&self, file: u32) -> Arc<Names> {
        if let Some(n) = lock(&self.names).get(&file) {
            return n.clone();
        }
        let n = if file == u32::MAX { None } else { self.file(idx::NAMES, file).and_then(Names::parse).ok() };
        let n = Arc::new(n.unwrap_or_default());
        lock(&self.names).insert(file, n.clone());
        n
    }
    pub fn names_of(&self, kind: Kind, id: u32) -> Option<String> {
        self.names(kind.names()).get(id)
    }
    /// One more than the highest NPC number.
    pub fn last_npc(&self) -> u32 {
        self.table(Kind::Npc.index()).ok().and_then(|t| t.files.keys().max().map(|a| (a + 1) * 128)).unwrap_or(0)
    }
    pub fn internal(&self, target: &str, id: u32) -> Option<String> {
        self.names(name_file(target)?).get(id)
    }

    // -------------------------------------------------------------- configs

    pub fn raw_config(&self, kind: Kind, id: u32) -> Result<Vec<u8>> {
        let (a, e) = kind.place(id);
        let list = self.entries(kind.index(), a)?;
        list.iter().find(|x| x.0 == e).map(|x| x.1.clone()).ok_or_else(|| anyhow!("{} {id} does not exist", kind.key()))
    }
    pub fn config(&self, kind: Kind, id: u32) -> Result<Map<String, Value>> {
        kind.schema().decode(&self.raw_config(kind, id)?).with_context(|| format!("{} {id}", kind.key()))
    }
    /// Every config of a kind that is present, raw.
    pub fn all_raw(&self, kind: Kind) -> Result<Vec<(u32, Vec<u8>)>> {
        let files: Vec<u32> = match kind.archive() {
            Some(a) => vec![a],
            None => self.table(kind.index())?.files.keys().copied().collect(),
        };
        let have = if self.download.load(Relaxed) { None } else { self.src.present(kind.index())? };
        let files: Vec<u32> = files.into_iter().filter(|f| have.as_ref().is_none_or(|h| h.contains(f))).collect();
        let parts: Vec<Result<Vec<(u32, Vec<u8>)>>> = files
            .par_iter()
            .map(|f| {
                let (raw, ids, nxt) = self.fetch(kind.index(), *f)?;
                let base = if kind.archive().is_some() { 0 } else { f << kind.bits() };
                Ok(split(unpack(&raw)?, &ids, nxt)?.into_iter().map(|(e, d)| (base + e, d)).collect())
            })
            .collect();
        let mut out = vec![];
        for p in parts {
            out.extend(p?);
        }
        Ok(out)
    }

    /// The keys and values of an enum.
    pub fn enum_values(&self, id: u32) -> Result<BTreeMap<i64, Value>> {
        let m = self.config(Kind::Enum, id)?;
        let long = ["text_values", "number_values"].iter().find_map(|k| m.get(*k)?.as_array().cloned());
        let short = ["text_list", "number_list"].iter().find_map(|k| m.get(*k)?["values"].as_array().cloned());
        let all = long.or(short).unwrap_or_default();
        Ok(all.into_iter().filter_map(|v| Some((v["key"].as_i64()?, v["value"].clone()))).collect())
    }

    /// The categories of one thing.
    fn tags(&self, kind: Kind, m: &Map<String, Value>, row: &Row, enums: &[BTreeMap<i64, String>]) -> Vec<Tag> {
        let mut t = vec![];
        let param = |name: &str| {
            // Parameters are stored by number; look the number up by its internal name.
            let id = lock(&self.param_ids).get_or_insert_with(|| self.names(37).by_name()).get(name).copied()?;
            m.get("params")?.get(id.to_string())?.as_u64()
        };
        let from = |n: usize, k: Option<u64>| k.and_then(|k| Some((k as u32, enums.get(n)?.get(&(k as i64))?.clone())));
        match kind {
            Kind::Item => {
                if let Some(g) = param("ge_category").and_then(|g| GE.get(g as usize)) {
                    t.push(tag("Type", 0, *g));
                }
                if let Some(s) = num(m, "equip_slot") {
                    t.push(tag("Worn on", 0, worn_on(s)));
                }
                for (k, name) in [("members", "Members"), ("tradeable", "Tradeable"), ("stackable", "Stackable"), ("note_template", "Bank note")] {
                    if m.contains_key(k) {
                        t.push(tag("Properties", 0, name));
                    }
                }
                if let Some(c) = num(m, "category").and_then(|c| self.internal("category", c)) {
                    t.push(tag("Game group", 0, nice(&c)));
                }
            }
            Kind::Npc | Kind::Object => {
                if let Some(l) = num(m, "combat_level").filter(|l| *l > 0) {
                    let (n, name) = match l {
                        1..=25 => (0, "1 to 25"),
                        26..=50 => (1, "26 to 50"),
                        51..=100 => (2, "51 to 100"),
                        101..=200 => (3, "101 to 200"),
                        201..=500 => (4, "201 to 500"),
                        _ => (5, "above 500"),
                    };
                    t.push(tag("Level", n, name));
                }
                for i in 1..=5 {
                    for k in ["option", "members_option"] {
                        let o = nice(&text(m, &format!("{k}_{i}")).replace('-', " "));
                        if !o.is_empty() && !o.starts_with('<') && !t.iter().any(|x: &Tag| x.name == o) {
                            t.push(tag("Action", 0, o));
                        }
                    }
                }
            }
            Kind::Quest => {
                let real = !row.name.is_empty();
                // The game keeps old versions of quests and marks them.
                let off = param("quest_disabled").is_some_and(|v| v != 0);
                t.push(tag("Status", off as u32, if off { "Disabled" } else { "Enabled" }));
                for (n, group, v) in [
                    (0, "Difficulty", num(m, "difficulty").map(u64::from)),
                    (1, "Length", param("quest_length")),
                    (2, "Series", param("quest_series")),
                    (3, "Age", param("quest_age")),
                ] {
                    if let Some((k, name)) = from(n, v) {
                        t.push(tag(group, if group == "Series" { 0 } else { k }, name));
                    }
                }
                if real {
                    t.push(tag("Access", 0, if m.contains_key("members") { "Members" } else { "Free" }));
                }
            }
            Kind::Achievement => {
                let c = num(m, "category").map(u64::from);
                if let Some((_, name)) = from(0, c) {
                    let sub = num(m, "subcategory").map(u64::from);
                    if let Some((_, s)) = from(1, sub).or_else(|| from(2, sub)) {
                        t.push(tag("Subcategory", 0, format!("{name}: {s}")));
                    }
                    t.push(tag("Category", 0, name));
                }
            }
            Kind::Enum => {
                if let Some(v) = num(m, "value_type") {
                    t.push(tag("Values", 0, nice(var_type(v))));
                }
                t.extend(first_word(&row.internal));
            }
            Kind::Param => t.extend((!row.note.is_empty()).then(|| tag("Values", 0, nice(&row.note)))),
            _ => t.extend(first_word(&row.internal)),
        }
        t
    }

    pub fn list(&self, kind: Kind) -> Result<Arc<Vec<Row>>> {
        if let Some(l) = lock(&self.lists).get(&kind) {
            return Ok(l.clone());
        }
        let raw = self.all_raw(kind)?;
        let names = self.names(kind.names());
        let mut errors = vec![];
        let decoded: Vec<_> = raw.par_iter().map(|(id, d)| (*id, kind.schema().decode(d))).collect();
        let mut names_plain: HashMap<u32, String> = HashMap::new();
        if kind == Kind::Item {
            for (id, m) in &decoded {
                if let Ok(m) = m {
                    if !text(m, "name").is_empty() {
                        names_plain.insert(*id, plain(text(m, "name")));
                    }
                }
            }
        }
        // Names of the categories, from the game's own tables.
        let wanted: &[u32] = match kind {
            Kind::Quest => &[2251, 13354, 3618, 13275],
            Kind::Achievement => &[16073, 16086, 3482],
            _ => &[],
        };
        let text_of = |v: Value| v.as_str().map(|s| s.replace("<br>", " ").split_whitespace().collect::<Vec<_>>().join(" "));
        let enums: Vec<BTreeMap<i64, String>> = wanted
            .iter()
            .map(|e| self.enum_values(*e).unwrap_or_default().into_iter().filter_map(|(k, v)| Some((k, text_of(v)?))).collect())
            .collect();
        let mut rows = Vec::with_capacity(decoded.len());
        for (id, m) in decoded {
            let m = m.unwrap_or_else(|e| {
                errors.push(format!("{id}: {e:#}"));
                Map::new()
            });
            let mut name = plain(text(&m, "name"));
            let mut note = String::new();
            match kind {
                Kind::Item => {
                    for (k, what) in [("note_of", "noted"), ("lent_of", "lent"), ("bound_of", "bound"), ("shard_of", "shard")] {
                        let from = num(&m, k).or_else(|| num(&m, &format!("{k}_old")));
                        if let (Some(n), true) = (from.and_then(|f| names_plain.get(&f)), name.is_empty()) {
                            name = format!("{n} ({what})");
                        }
                    }
                    if m.contains_key("members") {
                        note = "members".into();
                    }
                }
                Kind::Npc => {
                    if let Some(l) = num(&m, "combat_level").filter(|l| *l > 0) {
                        note = format!("level {l}");
                    }
                }
                Kind::Achievement => {
                    if let Some(l) = num(&m, "runescore") {
                        note = format!("{l} RuneScore");
                    }
                }
                Kind::Quest => {
                    if let Some(l) = num(&m, "quest_points") {
                        note = format!("{l} QP");
                    }
                }
                Kind::Enum => {
                    let n = ["text_values", "number_values"].iter().find_map(|k| m.get(*k)?.as_array());
                    let l = ["text_list", "number_list"].iter().find_map(|k| m.get(*k)?["values"].as_array());
                    if let Some(a) = n.or(l) {
                        note = format!("{} values", a.len());
                    }
                }
                Kind::Param => {
                    if let Some(t) = m.get("type").and_then(|t| t["type"].as_u64()) {
                        note = var_type(t as u32).into();
                    }
                }
                _ => {}
            }
            let mut internal = names.get(id).unwrap_or_default();
            if kind == Kind::Effect {
                (name, internal) = self.effect_names(&m);
            }
            let mut row = Row::new(id, name, internal, note);
            row.score = num(&m, "runescore").filter(|_| kind == Kind::Achievement);
            row.tags = self.tags(kind, &m, &row, &enums);
            rows.push(row);
        }
        lock(&self.errors).insert(kind, errors);
        let rows = Arc::new(rows);
        lock(&self.lists).insert(kind, rows.clone());
        Ok(rows)
    }

    /// The game has no names for effects, but their models and animations have some.
    /// Gives a name made of the model's, and the animation's as it is.
    fn effect_names(&self, m: &Map<String, Value>) -> (String, String) {
        let of = |k: &str, target| num(m, k).and_then(|i| self.internal(target, i)).unwrap_or_default();
        let (model, animation) = (of("model", "model"), of("animation", "animation"));
        let words = |s: &str| nice(&s.split('_').filter(|w| *w != "SPOTANIM").collect::<Vec<_>>().join(" "));
        let name = [&model, &animation].into_iter().map(|s| words(s)).find(|s| !s.is_empty());
        (name.unwrap_or_default(), animation)
    }
    /// Display name of anything a config can point at.
    pub fn name_of(&self, target: &str, id: i64) -> Option<String> {
        if id < 0 {
            return None;
        }
        let id = id as u32;
        match target {
            "skill" => return SKILLS.get(id as usize).map(|s| s.to_string()),
            "position" => return Some(format!("{}, {}, level {}", id >> 14 & 0x3fff, id & 0x3fff, id >> 28 & 3)),
            _ => {}
        }
        if let Some(k) = Kind::from_target(target) {
            if let Some(l) = lock(&self.lists).get(&k) {
                let i = l.binary_search_by_key(&id, |r| r.id).ok()?;
                return Some(l[i].title().to_string());
            }
            if let Ok(m) = self.config(k, id) {
                if !plain(text(&m, "name")).is_empty() {
                    return Some(plain(text(&m, "name")));
                }
                if k == Kind::Effect {
                    return Some(self.effect_names(&m).0).filter(|n| !n.is_empty());
                }
            }
        }
        self.internal(target, id)
    }
    /// In-game icon camera of an item: pitch, yaw and roll in radians.
    pub fn icon_angles(&self, id: u32) -> Option<[f32; 3]> {
        let m = self.config(Kind::Item, id).ok()?;
        if let Some(f) = num(&m, "note_of").filter(|_| !m.contains_key("models")) {
            return self.icon_angles(f);
        }
        let a = |k| num(&m, k).unwrap_or(0) as f32 * std::f32::consts::TAU / 2048.0;
        Some([a("icon_pitch"), a("icon_yaw"), a("icon_roll")])
    }
    pub fn param_type(&self, id: u32) -> &'static str {
        let t = self.config(Kind::Param, id).ok().and_then(|m| m.get("type")?["type"].as_u64());
        t.map_or("", |t| var_type(t as u32))
    }
    /// Config with parameter numbers replaced by their names, for people and for JSON files.
    pub fn readable(&self, kind: Kind, mut m: Map<String, Value>) -> Map<String, Value> {
        let names = self.names(Kind::Param.names());
        if let Some(Value::Object(p)) = m.get_mut("params") {
            *p = std::mem::take(p)
                .into_iter()
                .map(|(k, v)| (k.parse().ok().and_then(|i| names.get(i)).map_or(k, |n| n.to_lowercase()), v))
                .collect();
        }
        // Prices are stored in two halves nowadays.
        if let (Some(h), Some(l)) = (m.get("big_value").and_then(|v| v["high"].as_u64()), m.get("big_value").and_then(|v| v["low"].as_u64())) {
            m.insert("value".into(), (h << 32 | l).into());
            m.shift_remove("big_value");
            m.shift_remove("has_big_value");
        }
        if kind == Kind::Enum {
            for k in ["key_type", "value_type"] {
                if let Some(t) = num(&m, k) {
                    m.insert(format!("{k}_name"), var_type(t).into());
                }
            }
        }
        m
    }

    // ------------------------------------------------------------- pictures

    pub fn sprite(&self, id: u32) -> Result<Vec<Img>> {
        image2d::sprites(&self.file(idx::SPRITES, id)?)
    }
    pub fn texture(&self, id: u32, max: usize) -> Result<Img> {
        self.file(idx::TEXTURES_DDS, id)
            .and_then(|d| image2d::texture(&d, max))
            .or_else(|e| self.file(idx::TEXTURES_RAW, id).and_then(|d| image2d::texture(&d, max)).map_err(|_| e))
            .map(Img::without_border)
    }
    pub fn material(&self, id: u32) -> Result<Material> {
        let all = self.entries(idx::MATERIALS, 0)?;
        let d = all.binary_search_by_key(&id, |x| x.0).map_err(|_| anyhow!("material {id} does not exist"))?;
        Material::parse(&all[d].1, id)
    }

    // --------------------------------------------------------------- models

    pub fn model(&self, id: u32) -> Result<Model> {
        let mut m = Model::parse(&self.file(idx::MODELS, id)?).with_context(|| format!("model {id}"))?;
        m.hide();
        Ok(m)
    }
    /// Adds materials and textures to a model.
    pub fn scene(&self, model: Model, max_texture: usize) -> Scene {
        let kinds: BTreeSet<u32> = model.emitters.iter().map(|e| e.kind).collect();
        let sparks: HashMap<_, _> = kinds.into_iter().filter_map(|k| Some((k, Arc::new(crate::particles::Source::load(self, k).ok()?)))).collect();
        let of_sparks: BTreeSet<i32> = sparks.values().flat_map(|s| s.materials()).collect();
        let used: BTreeSet<i32> = model.parts.iter().map(|p| p.material).filter(|m| *m >= 0).chain(of_sparks.iter().copied()).collect();
        let surfaces = used
            .into_par_iter()
            .filter_map(|m| {
                let mut material = self.material(m as u32).ok()?;
                // Particles need the shape of the texture in any case.
                let solid = material.alpha == 0 && !of_sparks.contains(&m);
                let texture = material.texture.and_then(|t| self.texture(t, max_texture).ok()).map(|i| if solid { i.opaque() } else { i });
                if let Some(i) = &texture {
                    material = material.with(i);
                    material.tint = material.seen(model.scenery);
                }
                let texture = texture.map(MipMap::new);
                Some((m, Arc::new(Surface { material, texture })))
            })
            .collect();
        Scene { sparks, ..Scene::new(model, surfaces) }
    }
    /// Model numbers that show a config, with its own colours applied.
    pub fn config_model(&self, kind: Kind, id: u32) -> Result<Model> {
        self.config_model_depth(kind, id, 0)
    }
    fn config_model_depth(&self, kind: Kind, id: u32, depth: u8) -> Result<Model> {
        let m = self.config(kind, id)?;
        let mut ids: Vec<u32> = match kind {
            Kind::Item | Kind::Effect => num(&m, "model").into_iter().chain(numbers(m.get("models"))).collect(),
            Kind::Npc => numbers(m.get("models")),
            Kind::Object => {
                let groups = m.get("models").and_then(Value::as_array).cloned().unwrap_or_default();
                let g = groups.iter().find(|g| g["shape"] == 10).or(groups.first());
                g.map(|g| numbers(g.get("models"))).unwrap_or_default()
            }
            _ => vec![],
        };
        if ids.is_empty() && depth < 3 {
            // Noted items show the item, changing NPCs and objects show their first form.
            if kind == Kind::Item {
                for k in ["note_of", "lent_of", "bound_of", "shard_of"] {
                    if let Some(f) = num(&m, k) {
                        return self.config_model_depth(kind, f, depth + 1);
                    }
                }
            }
            for f in crate::stages::forms(kind, &m).into_iter().filter(|f| *f != id) {
                if let Ok(x) = self.config_model_depth(kind, f, depth + 1) {
                    return Ok(x);
                }
            }
        }
        ids.dedup();
        if ids.is_empty() {
            bail!("this one has no model");
        }
        let mut whole = Model::default();
        for i in ids {
            let m = self.model(i)?;
            if kind == Kind::Object { whole.merge(m) } else { whole.join(m) }
        }
        whole.recolour(&pairs(&m, "recolour"), &pairs(&m, "retexture"));
        whole.scenery = kind == Kind::Object;
        Ok(whole)
    }

    // ------------------------------------------------------------ animations

    pub fn sequence(&self, id: u32) -> Result<Sequence> {
        let list = self.entries(idx::ANIMATIONS, id >> 7)?;
        let d = list.iter().find(|e| e.0 == id & 127).ok_or_else(|| anyhow!("animation {id} does not exist"))?;
        Sequence::parse(&d.1).with_context(|| format!("animation {id}"))
    }
    /// All animation numbers.
    pub fn animation_ids(&self) -> Result<Vec<u32>> {
        let t = self.table(idx::ANIMATIONS)?;
        Ok(t.files.iter().flat_map(|(a, f)| f.entries.iter().map(move |e| a << 7 | e)).collect())
    }
    pub fn animation(&self, id: u32) -> Result<Animation> {
        let s = self.sequence(id)?;
        if let Some(f) = s.skeletal {
            let d = self.file(idx::SKELETAL, f)?;
            let sk = self.skeleton(anim::curves_skeleton(&d)?)?;
            return Animation::from_curves(id, &s, &d, sk);
        }
        let mut frames = HashMap::new();
        for a in s.frames.iter().map(|f| f.2).collect::<BTreeSet<_>>() {
            for (n, d) in self.entries(idx::FRAMES, a as u32)?.iter() {
                frames.insert((a, *n as u16), d.clone());
            }
        }
        let first = s.frames.iter().find_map(|f| frames.get(&(f.2, f.1))).ok_or_else(|| anyhow!("this animation has no frames"))?;
        let skeleton = anim::frame_skeleton(first)?;
        Animation::from_frames(id, &s, skeleton, self.skeleton(skeleton)?, &frames)
    }
    fn skeleton(&self, id: u32) -> Result<Arc<Skeleton>> {
        Ok(Arc::new(Skeleton::parse(&self.file(idx::SKELETONS, id)?).with_context(|| format!("skeleton {id}"))?))
    }
    /// All animations made for one skeleton. The first call reads through all frame files.
    pub fn animations_with(&self, skeleton: u32) -> Result<Vec<(u32, String)>> {
        let mut all = lock(&self.by_skeleton);
        if all.is_none() {
            let list: Vec<(u32, Sequence)> = self.animation_ids()?.into_iter().filter_map(|i| Some((i, self.sequence(i).ok()?))).collect();
            let place = |s: &Sequence| s.skeletal.map(|f| (idx::SKELETAL, f)).or_else(|| s.frames.first().map(|f| (idx::FRAMES, f.2 as u32)));
            let files: BTreeSet<(u8, u32)> = list.iter().filter_map(|(_, s)| place(s)).collect();
            let of: HashMap<(u8, u32), u32> = files
                .into_par_iter()
                .filter_map(|(i, f)| {
                    let (raw, ids, nxt) = self.fetch_local(i, f).ok()?;
                    let e = if i == idx::SKELETAL { unpack(&raw).ok()? } else { split(unpack(&raw).ok()?, &ids, nxt).ok()?.into_iter().next()?.1 };
                    Some(((i, f), anim::frame_skeleton(&e).ok()?))
                })
                .collect();
            let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
            for (id, s) in &list {
                if let Some(k) = place(s).and_then(|p| of.get(&p)) {
                    map.entry(*k).or_default().push(*id);
                }
            }
            *all = Some(map);
        }
        let ids = all.as_ref().and_then(|m| m.get(&skeleton)).cloned().unwrap_or_default();
        Ok(ids.into_iter().map(|i| (i, self.internal("animation", i).unwrap_or_default())).collect())
    }
    /// The animations a thing uses by itself: name and number.
    pub fn own_animations(&self, kind: Kind, id: u32) -> Vec<(String, u32)> {
        let Ok(m) = self.config(kind, id) else { return vec![] };
        let mut out: Vec<(String, u32)> = vec![];
        let mut add = |name: &str, v: &Value| {
            if let Some(a) = v.as_u64().map(|a| a as u32).filter(|a| *a != 0x7fff && *a != 0xffff && *a != 0x7fff_ffff) {
                if !out.iter().any(|x| x.1 == a) {
                    out.push((nice(name), a));
                }
            }
        };
        if let Some(a) = m.get("animation") {
            add("Animation", a);
        }
        for (i, a) in m.get("animations").and_then(Value::as_array).into_iter().flatten().enumerate() {
            add(&format!("Animation {}", i + 1), &a["animation"]);
        }
        if let Some(s) = num(&m, "animation_set") {
            out.extend(self.set_animations(s).into_iter().filter(|x| !out.iter().any(|o| o.1 == x.1)).collect::<Vec<_>>());
        }
        Self::sort_animations(&mut out);
        out
    }
    fn sort_animations(out: &mut [(String, u32)]) {
        let first = |n: &str| ["Animation", "Stand", "Walk", "Run"].iter().position(|p| n.starts_with(p)).unwrap_or(9);
        out.sort_by_key(|x| first(&x.0));
    }
    /// Standing, walking and so on, as creatures and weapons have them.
    pub fn set_animations(&self, id: u32) -> Vec<(String, u32)> {
        let mut out: Vec<(String, u32)> = vec![];
        let mut add = |name: &str, v: &Value| {
            if let Some(a) = v.as_u64().map(|a| a as u32).filter(|a| *a != 0x7fff && *a != 0xffff && *a != 0x7fff_ffff) {
                if !out.iter().any(|x| x.1 == a) {
                    out.push((nice(name), a));
                }
            }
        };
        let set = self.entries(idx::CONFIG, 32).ok().and_then(|list| schema::animset().decode(&list.iter().find(|e| e.0 == id)?.1).ok());
        for (k, v) in set.iter().flatten() {
            match v {
                Value::Object(o) if k == "stand_walk" => o.iter().filter(|x| matches!(x.0.as_str(), "stand" | "walk")).for_each(|(k, v)| add(k, v)),
                Value::Array(l) => l.iter().enumerate().for_each(|(i, v)| add(&format!("stand variation {}", i + 1), &v["animation"])),
                Value::Object(_) => {}
                v => add(k, v),
            }
        }
        Self::sort_animations(&mut out);
        out
    }
    /// Animations of the things that are made with a model.
    pub fn animations_of_model(&self, model: u32) -> Result<Vec<(String, u32)>> {
        let mut out: Vec<(String, u32)> = vec![];
        for kind in [Kind::Npc, Kind::Object, Kind::Effect] {
            for r in self.list(kind)?.iter() {
                let Ok(m) = self.config(kind, r.id) else { continue };
                let groups = m.get("models").and_then(Value::as_array);
                let hit = num(&m, "model") == Some(model)
                    || numbers(m.get("models")).contains(&model)
                    || groups.is_some_and(|g| g.iter().any(|g| numbers(g.get("models")).contains(&model)));
                if hit {
                    for (n, a) in self.own_animations(kind, r.id) {
                        if out.len() < 200 && !out.iter().any(|x| x.1 == a) {
                            out.push((format!("{}, {}", r.title(), n.to_lowercase()), a));
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    /// Animations of talking heads, those of people first.
    pub fn chat_animations(&self) -> Vec<(String, u32)> {
        let ids = self.animation_ids().unwrap_or_default();
        let mut out: Vec<(String, u32)> = ids.into_iter().filter_map(|i| Some((self.internal("animation", i).filter(|n| n.contains("_CHATHEAD") || n.contains("_CHAT_") || n.starts_with("CHAT"))?, i))).collect();
        out.sort_by_key(|x| !x.0.starts_with("HUMAN"));
        out
    }

    /// The different models of one thing, such as a chat head or the shapes of a wall.
    pub fn looks(&self, kind: Kind, id: u32) -> Vec<(String, Vec<u32>)> {
        let Ok(m) = self.config(kind, id) else { return vec![] };
        let mut out = vec![];
        match kind {
            Kind::Npc => out.push(("Chat head".to_string(), numbers(m.get("head_models")))),
            Kind::Item => {
                for (name, keys) in [
                    ("Worn, male", ["male_model", "male_model_2", "male_model_3"]),
                    ("Worn, female", ["female_model", "female_model_2", "female_model_3"]),
                    ("Chat head, male", ["male_head", "male_head_2", ""]),
                    ("Chat head, female", ["female_head", "female_head_2", ""]),
                ] {
                    out.push((name.to_string(), keys.iter().filter_map(|k| num(&m, k)).collect()));
                }
            }
            Kind::Object => {
                let groups = m.get("models").and_then(Value::as_array).cloned().unwrap_or_default();
                if groups.len() > 1 {
                    let shape = |n: u64| match n {
                        0 => "Wall",
                        1 => "Wall corner, diagonal",
                        2 => "Wall corner",
                        3 => "Wall pillar",
                        4..=8 => "Wall decoration",
                        9 => "Diagonal wall",
                        10 => "Standard",
                        11 => "Standard, diagonal",
                        12..=21 => "Roof",
                        22 => "Floor decoration",
                        _ => "Shape",
                    };
                    out.extend(groups.iter().map(|g| {
                        let n = g["shape"].as_u64().unwrap_or(0);
                        (format!("{} ({n})", shape(n)), numbers(g.get("models")))
                    }));
                }
            }
            _ => {}
        }
        out.retain(|x| !x.1.is_empty());
        out
    }
    /// An item as a man or woman wears it. A few exist for one of them only.
    pub fn worn_model(&self, id: u32, woman: bool) -> Result<Model> {
        let m = self.config(Kind::Item, id)?;
        let of = |sex: &str| -> Vec<u32> { ["", "_2", "_3"].iter().filter_map(|n| num(&m, &format!("{sex}_model{n}"))).collect() };
        let (mut sex, other) = if woman { ("female", "male") } else { ("male", "female") };
        if of(sex).is_empty() {
            sex = other;
        }
        let mut whole = self.look_model(Kind::Item, id, &of(sex))?;
        if let Some(o) = m.get(&format!("{sex}_offset")) {
            // The game counts height downwards.
            let by = ["x", "y", "z"].map(|k| o[k].as_f64().unwrap_or(0.0) as f32);
            whole.verts.iter_mut().for_each(|v| v.pos = [v.pos[0] + by[0], v.pos[1] - by[1], v.pos[2] + by[2]]);
        }
        Ok(whole)
    }
    /// The model of one of the [`Self::looks`].
    pub fn look_model(&self, kind: Kind, id: u32, models: &[u32]) -> Result<Model> {
        let m = self.config(kind, id)?;
        let mut whole = Model::default();
        for i in models {
            let m = self.model(*i)?;
            if kind == Kind::Object { whole.merge(m) } else { whole.join(m) }
        }
        if kind == Kind::Item {
            whole.join_loose();
        }
        whole.recolour(&pairs(&m, "recolour"), &pairs(&m, "retexture"));
        Ok(whole)
    }

    // ---------------------------------------------------------------- sound

    /// Named music tracks: (file, title). Tracks without a title get their internal name.
    pub fn tracks(&self) -> Result<Vec<Row>> {
        // Enum 1345 (file 5, entry 65) holds titles, enum 1351 the music files.
        let (titles, files) = (self.enum_values(5 << 8 | 65)?, self.enum_values(5 << 8 | 71)?);
        let mut seen = HashSet::new();
        let mut out = vec![];
        let have = self.src.present(idx::MUSIC)?;
        let t = self.table(idx::MUSIC)?;
        let mut add = |id: u32, name: String| {
            if seen.insert(id) {
                let here = have.as_ref().is_none_or(|h| h.contains(&id));
                let note = if here { "" } else { "not downloaded" };
                let mut r = Row::new(id, name, self.internal("music", id).unwrap_or_default(), note.into());
                r.date = t.files.get(&id).and_then(FileInfo::date);
                out.push(r);
            }
        };
        for (k, v) in &files {
            if let (Some(f), Some(t)) = (v.as_u64(), titles.get(k).and_then(Value::as_str)) {
                if !t.trim().is_empty() {
                    add(f as u32, t.to_string());
                }
            }
        }
        out.sort_by(|a, b| a.find.cmp(&b.find));
        Ok(out)
    }
    /// The Ogg pieces of a music track or sound effect.
    pub fn sound_pieces(&self, index: u8, id: u32) -> Result<Vec<Vec<u8>>> {
        let d = self.file(index, id)?;
        if d.starts_with(b"OggS") {
            return Ok(vec![d]);
        }
        let chunks = audio::jaga(&d)?;
        // Missing pieces come over the network one by one, so ask for several at a time.
        let next = AtomicUsize::new(0);
        let out: Vec<Mutex<Option<Result<Vec<u8>>>>> = chunks.iter().map(|_| Mutex::new(None)).collect();
        let work = || {
            loop {
                let i = next.fetch_add(1, Relaxed);
                let Some(c) = chunks.get(i) else { break };
                let r = match c {
                    Chunk::Here(d) => Ok(d.clone()),
                    Chunk::File(f) => self.file(index, *f),
                };
                let failed = r.is_err();
                *lock(&out[i]) = Some(r);
                if failed {
                    next.store(chunks.len(), Relaxed);
                }
            }
        };
        if crate::sys::WEB {
            rayon::scope(|s| (0..chunks.len().min(8)).for_each(|_| s.spawn(|_| work())));
        } else {
            std::thread::scope(|s| (0..chunks.len().min(8)).for_each(|_| drop(s.spawn(work))));
        }
        let mut parts = Vec::with_capacity(out.len());
        let mut skipped = false;
        for m in out {
            match m.into_inner().unwrap_or_else(|e| e.into_inner()) {
                Some(r) => parts.push(r?),
                None => skipped = true,
            }
        }
        if skipped {
            bail!("a piece of this sound is missing");
        }
        Ok(parts)
    }
    pub fn sound(&self, index: u8, id: u32) -> Result<Pcm> {
        audio::decode(&self.sound_pieces(index, id)?)
    }

    /// Everything in an index with internal names, for sprites, models, sounds and textures.
    pub fn index_rows(&self, index: u8) -> Result<Vec<Row>> {
        let target = match index {
            idx::SPRITES => "sprite",
            idx::MODELS => "model",
            idx::SOUNDS => "sound",
            idx::MUSIC => "music",
            _ => "",
        };
        let names = name_file(target).map(|f| self.names(f)).unwrap_or_default();
        let have = self.src.present(index)?;
        let t = self.table(index)?;
        let row = |(id, f): (&u32, &FileInfo)| {
            let here = have.as_ref().is_none_or(|h| h.contains(id));
            let mut r = Row::new(*id, String::new(), names.get(*id).unwrap_or_default(), if here { "" } else { "not downloaded" }.into());
            r.tags.extend(first_word(&r.internal));
            r.date = f.date();
            r
        };
        Ok(t.files.iter().map(row).collect())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_without_colours() {
        for (a, b) in [("<col=ffff00>Guard</col>", "Guard"), ("Leslie <col=CCCF3A>th<col=777856>e B", "Leslie the B"), ("Rope", "Rope"), ("a <col=1", "a col=1"), ("<col=0>", "")] {
            assert_eq!(super::plain(a), b);
        }
    }
}
