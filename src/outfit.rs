//! A player character: its body, what it wears, and ready-made outfits found in the game files.
use crate::cache::{Cache, Kind, num, text};
use crate::core::{Reader, idx};
use crate::model::{Model, hsl_to_rgb};
use crate::raster::Scene;
use anyhow::{Result, bail};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// The places something can be worn, in the order they are shown.
pub const SLOTS: [(u8, &str); 14] = [
    (0, "Head"), (1, "Back"), (2, "Neck"), (4, "Body"), (7, "Legs"), (9, "Hands"), (10, "Feet"),
    (3, "Main hand"), (5, "Off-hand"), (18, "Wings"), (13, "Quiver"), (17, "Pocket"), (12, "Finger"), (14, "Aura"),
];
/// Parts of the body with the slot that covers them, and the usual one of a man and a woman.
pub const PARTS: [(&str, u8, [Option<u32>; 2]); 7] = [
    ("Hair", 8, [Some(5), Some(48)]),
    ("Beard", 11, [Some(10), None]),
    ("Top", 4, [Some(18), Some(56)]),
    ("Sleeves", 6, [Some(26), Some(61)]),
    ("Hands", 9, [Some(33), Some(67)]),
    ("Legs", 7, [Some(36), Some(70)]),
    ("Shoes", 10, [Some(42), Some(79)]),
];
/// Stands for a part that was left out.
pub const NOTHING: u32 = u32::MAX;
/// What can be coloured: the colour that stands for it in the models, the game's lists of
/// colours and of their names, and the usual one.
pub const COLOURS: [(&str, u16, u32, u32, &str); 5] = [
    ("Skin", 4550, 746, 0, ""),
    ("Hair", 6798, 2343, 2344, "Mahogany brown"),
    ("Top", 8741, 2347, 2348, "Rusted bronze"),
    ("Legs", 25238, 2347, 2348, "Tumeken brown"),
    ("Shoes", 4626, 753, 3296, "Dwarven stout grey"),
];
pub struct Colour {
    pub name: String,
    pub rgb: [u8; 3],
    /// The same as models have it.
    hsl: u16,
}
const AURA: u8 = 14;
/// Archive with the parts of the body.
const KITS: u32 = 3;

/// What a character looks like. Kept in the settings.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub woman: bool,
    /// Slot and item.
    pub worn: BTreeMap<u8, u32>,
    /// Chosen body parts of a man and of a woman, by their place in `PARTS`.
    pub parts: [BTreeMap<u8, u32>; 2],
    /// Chosen colours, by their place in `COLOURS`.
    pub colours: BTreeMap<u8, u16>,
}

/// Something that can be worn.
pub struct Piece {
    pub id: u32,
    pub name: String,
    pub internal: String,
    /// Lower case text for searching.
    pub find: String,
    pub slot: u8,
    /// Other slots it covers, such as the hair under a helmet.
    pub hides: Vec<u8>,
    style: Option<&'static str>,
    /// Movements that belong to a weapon.
    pub stance: Option<u32>,
}
pub struct Preset {
    pub name: String,
    pub group: &'static str,
    /// For a man and for a woman.
    pub items: [Vec<u32>; 2],
    /// A single thing that is put on over what is worn already.
    pub over: bool,
}
pub struct Wardrobe {
    pub pieces: BTreeMap<u32, Piece>,
    pub presets: Vec<Preset>,
    /// Numbers of the body parts to choose from, for a man and a woman.
    pub kits: [[Vec<u32>; 7]; 2],
    pub colours: [Vec<Colour>; 5],
}
impl Piece {
    pub fn title(&self) -> &str {
        if self.name.is_empty() { &self.internal } else { &self.name }
    }
}

pub const GROUPS: [&str; 19] = [
    "Best in slot", "Classic looks", "Rares", "Christmas", "Halloween", "Easter", "Summer and other events", "God armour", "Barrows", "Treasure Trails",
    "Melee armour", "Ranged armour", "Magic armour", "Necromancy armour", "Other armour", "Dungeoneering", "Skill capes", "Skilling outfits", "Costumes",
];

/// The strongest things for each way of fighting, after the pages "Recommended equipment for
/// PvM" of the RuneScape Wiki as of December 2026. Rings cannot be seen, so they are left out.
pub const BEST: [(&str, &[&str]); 9] = [
    ("Melee: two-handed", &["Vestments of havoc hood", "Vestments of havoc robe top", "Vestments of havoc robe bottom", "Vestments of havoc boots", "Trimmed masterwork melee gloves", "Tumeken's Light", "Igneous Kal-Zuk", "Essence of Finality amulet (or)"]),
    ("Melee: dual wield", &["Vestments of havoc hood", "Vestments of havoc robe top", "Vestments of havoc robe bottom", "Vestments of havoc boots", "Trimmed masterwork melee gloves", "Dark Shard of Leng", "Dark Sliver of Leng", "Igneous Kal-Zuk", "Essence of Finality amulet (or)"]),
    ("Melee: masterwork", &["Trimmed masterwork melee helm", "Trimmed masterwork melee platebody", "Trimmed masterwork melee platelegs", "Trimmed masterwork melee boots", "Trimmed masterwork melee gloves", "Masterwork 2h sword", "Igneous Kal-Zuk", "Essence of Finality amulet (or)"]),
    ("Ranged: bow", &["Elite Dracolich coif", "Elite Dracolich hauberk", "Elite Dracolich chaps", "Elite Dracolich vambraces", "Elite Dracolich boots", "Bow of the Last Guardian", "Igneous Kal-Zuk", "Essence of Finality amulet (or)"]),
    ("Ranged: dual wield", &["Masterwork ranged cowl", "Masterwork ranged body", "Masterwork ranged chaps", "Masterwork ranged vambraces", "Masterwork ranged boots", "Malachi's tooth", "Malachi's claw", "Igneous Kal-Zuk", "Essence of Finality amulet (or)"]),
    ("Magic: staff", &["Mask of Tumeken's resplendence", "Robe top of Tumeken's resplendence", "Robe bottom of Tumeken's resplendence", "Gloves of Tumeken's resplendence", "Boots of Tumeken's resplendence", "Fractured Staff of Armadyl", "Igneous Kal-Zuk", "Essence of Finality amulet (or)"]),
    ("Magic: dual wield", &["Mask of Tumeken's resplendence", "Robe top of Tumeken's resplendence", "Robe bottom of Tumeken's resplendence", "Gloves of Tumeken's resplendence", "Boots of Tumeken's resplendence", "Roar of Awakening", "Ode to Deceit", "Igneous Kal-Zuk", "Essence of Finality amulet (or)"]),
    ("Magic: masterwork", &["Masterwork magic hat", "Masterwork magic robe top", "Masterwork magic robe bottom", "Masterwork magic gloves", "Masterwork magic boots", "Masterwork staff", "Igneous Kal-Zuk", "Essence of Finality amulet (or)"]),
    ("Necromancy", &["Crown of the First Necromancer", "Robe top of the First Necromancer", "Robe bottom of the First Necromancer", "Hand wrap of the First Necromancer", "Foot wraps of the First Necromancer", "Devourer's Guard", "Soulbound lantern", "Igneous Kal-Zuk", "Essence of Finality amulet (or)"]),
];
/// Put together by hand, by the names of the items, or #number where two share a name.
pub const CLASSIC: [(&str, &[&str]); 14] = [
    ("Old school warrior", &["Rune full helm", "Rune platebody", "Rune platelegs", "Rune kiteshield", "Rune scimitar", "Amulet of power", "Leather boots", "Cape"]),
    ("Abyssal fighter", &["Helm of neitiznot", "Fighter torso", "Dragon platelegs", "Abyssal whip", "Dragon defender", "Fire cape", "Dragon boots", "Culinaromancer's gloves 10", "Amulet of fury"]),
    ("Dragon slayer", &["Dragon full helm", "Dragon platebody", "Dragon platelegs", "Dragonfire shield", "Dragon longsword", "Dragon boots", "Obsidian cape"]),
    ("Forest ranger", &["Robin Hood hat", "Ranger boots", "Green dragonhide body", "Green dragonhide chaps", "Green dragonhide vambraces", "Magic shortbow", "Ava's accumulator"]),
    ("Ancient mage", &["Mystic hat", "Mystic robe top", "Mystic robe bottom", "Mystic gloves", "Mystic boots", "Ancient staff", "Saradomin cape"]),
    ("Rich merchant", &["Blue partyhat", "Third age robe top", "Third age robe", "Third age amulet", "Wizard boots"]),
    ("Gilded show-off", &["White partyhat", "Rune platebody (Gilded)", "Rune platelegs (Gilded)", "Rune kiteshield (Gilded)", "Rune scimitar", "Amulet of glory"]),
    ("Bandos bully", &["Santa hat", "Bandos chestplate", "Bandos tassets", "Bandos boots", "Bandos godsword", "Fire cape"]),
    ("Monk", &["#544", "#542", "Holy symbol", "Villager sandals"]),
    ("Barbarian", &["Berserker helm", "Rock-shell plate", "Rock-shell legs", "Rock-shell boots", "Rock-shell gloves", "Dragon battleaxe"]),
    ("Halloween night", &["Red hallowe'en mask", "Skeleton shirt", "Skeleton leggings", "Skeleton gloves", "Skeleton boots", "Scythe"]),
    ("Father Christmas", &["Santa hat", "Santa costume top", "Santa costume legs", "Santa costume gloves", "Santa costume boots"]),
    ("Easter Sunday", &["Bunny ears", "Easter carrot", "Pink robe top", "Pink robe bottoms", "Pink boots"]),
    ("Duel arena regular", &["Green hallowe'en mask", "Rune platebody", "Rune platelegs", "Dragon scimitar", "Rune defender", "Cape", "Climbing boots"]),
];
const RARES: [&str; 4] = ["Scythe", "Bunny ears", "Fish mask", "Disk of returning"];

/// Words for kinds of clothes, the usual choice first. The rest of a name says what belongs together.
const HEAD: &str = "full helm,helm,helmet,hood,hat,coif,cowl,mask,headdress,headgear,med helm,med,crown,bandana,crest,visor,face,head,wreath,mitre,faceguard,hair,ears";
const BODY: &str = "platebody,chestplate,body,robe top,top,torso,cuirass,hauberk,garb,tunic,jacket,chainbody,chest,shirt,coat,plate,vest,robe";
const LEGS: &str = "platelegs,tassets,legs,chaps,robe bottoms,robe bottom,robe skirt,robe legs,bottoms,bottom,trousers,leggings,greaves,legguards,plateskirt,chainskirt,skirt,tights,trews,pants,shorts,gown,faulds,robe";
const HANDS: &str = "gauntlets,gloves,vambraces,bracers,hands,cuffs,mitts,handwraps,wraps,kote,arms";
const FEET: &str = "boots,shoes,sabatons,sandals,feet,footwraps,kogake,slippers";
const BACK: &str = "cape,cloak,back";
const MAIN: &str = "longsword,scimitar,sword,katana,mace,warhammer,battleaxe,rapier,staff,wand,shortbow,bow,crossbow,2h sword,warspear,spear,halberd,maul,claws,dagger";
const OFF: &str = "kiteshield,shield,sq shield,defender,ward,orb,book,wakizashi";
fn words(slot: u8) -> &'static str {
    match slot {
        0 => HEAD,
        1 => BACK,
        4 => BODY,
        7 => LEGS,
        9 => HANDS,
        10 => FEET,
        3 => MAIN,
        5 => OFF,
        2 => "amulet,necklace,scarf",
        12 => "ring",
        18 => "wings",
        _ => "",
    }
}
/// A name without the kind of clothes: ("bandos", "Bandos", how usual that kind is).
fn stem(name: &str, slot: u8) -> (String, String, usize) {
    // What stands in brackets tells variants apart and stays.
    let all: Vec<&str> = name.split_whitespace().collect();
    let low: Vec<String> = all.iter().map(|w| w.to_lowercase()).collect();
    let mut best: Option<(usize, usize, usize)> = None;
    for (rank, w) in words(slot).split(',').enumerate() {
        let w: Vec<&str> = w.split(' ').collect();
        for at in 0..(low.len() + 1).saturating_sub(w.len()) {
            if low[at..at + w.len()].iter().zip(&w).all(|(a, b)| a == b) && best.is_none_or(|b| w.len() > b.1) {
                best = Some((at, w.len(), rank));
            }
        }
    }
    let Some((at, n, rank)) = best else { return (low.join(" "), name.into(), 99) };
    let mut rest: Vec<&str> = all[..at].iter().chain(&all[at + n..]).copied().collect();
    for w in ["armoured", "off-hand"] {
        rest.retain(|x| x.to_lowercase() != w);
    }
    while rest.first().is_some_and(|w| matches!(w.to_lowercase().as_str(), "of" | "the")) && rest.len() > 1 {
        rest.remove(0);
    }
    if rest.last().is_some_and(|w| *w == "of") {
        rest.pop();
    }
    let title = rest.join(" ");
    let mut c = title.chars();
    let title = c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect());
    (title.to_lowercase(), title, rank)
}
/// Copies of an item that would only repeat an outfit: worn out, borrowed, for display.
fn spare(p: &Piece) -> bool {
    let n = p.name.to_lowercase();
    let i = &p.internal;
    n.is_empty()
        || n.starts_with("augmented ")
        || n.starts_with("broken ")
        // Upgrades look like the thing itself.
        || n.contains(" + ")
        || ["(broken)", "(deg)", "(b)", "(worn)", "(used)", "(damaged)", "(lent)", "(uncharged)", "(bugged)", "(class ", "(tier "].iter().any(|w| n.contains(w))
        || n.rsplit(' ').next().is_some_and(|w| matches!(w, "0" | "20" | "25" | "40" | "50" | "60" | "75" | "80" | "100"))
        || i.starts_with("DUMMY")
        || i.contains("_DUMMY")
        || i.starts_with("DELETED")
}
fn for_woman(internal: &str) -> Option<bool> {
    let w = |list: &[&str]| internal.split('_').any(|x| list.contains(&x));
    if w(&["FEMALE", "WOMAN", "WOMENS", "F"]) { Some(true) } else if w(&["MALE", "MAN", "MENS", "M"]) { Some(false) } else { None }
}
fn event(internal: &str) -> Option<&'static str> {
    let i = internal;
    let any = |l: &[&str]| l.iter().any(|w| i.contains(w));
    if any(&["XMAS", "CHRISTMAS", "SANTA", "FESTIVE"]) {
        Some("Christmas")
    } else if any(&["HALLOWEEN", "HWEEN", "SPOOKY"]) || i.strip_prefix("HW").is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())) {
        Some("Halloween")
    } else if i.contains("EASTER") && !i.contains("EASTERN") {
        Some("Easter")
    } else if any(&["VALENTINE", "SUMMER", "BEACH", "ANNIVERSARY", "THANKSGIV", "NEWYEAR", "NEW_YEAR", "Q200", "SPRING", "AUTUMN"]) || i.starts_with("MTX15Y") {
        Some("Summer and other events")
    } else {
        None
    }
}
const GODS: [&str; 10] = ["saradomin", "zamorak", "guthix", "bandos", "armadyl", "zaros", "seren", "ancient ceremonial", "subjugation", "sliske"];
const SKILLS: [&str; 29] = [
    "attack", "strength", "defence", "constitution", "ranged", "prayer", "magic", "cooking", "woodcutting", "fletching", "fishing", "firemaking", "crafting", "smithing", "mining",
    "herblore", "agility", "thieving", "slayer", "farming", "runecrafting", "hunter", "construction", "summoning", "dungeoneering", "divination", "invention", "archaeology", "necromancy",
];

impl Wardrobe {
    pub fn load(c: &Cache) -> Result<Self> {
        let schema = Kind::Item.schema();
        let names = c.names(Kind::Item.names());
        let params = c.names(Kind::Param.names()).by_name();
        let param = |n: &str| params.get(n).map(|i| i.to_string()).unwrap_or_default();
        let styles = [("combatv2_melee_item", "Melee armour"), ("combatv2_ranged_item", "Ranged armour"), ("combatv2_magic_item", "Magic armour"), ("combatv2_necromancy_item", "Necromancy armour"), ("combatv2_generic_item", "Other armour")];
        let styles = styles.map(|(p, n)| (param(p), n));
        let stance = param("baseanimset");
        let pieces: Vec<Piece> = c
            .all_raw(Kind::Item)?
            .par_iter()
            .filter_map(|(id, d)| {
                let m = schema.decode(d).ok()?;
                let slot = num(&m, "equip_slot")? as u8;
                if !m.contains_key("male_model") && !m.contains_key("female_model") {
                    return None;
                }
                let p = m.get("params");
                let get = |k: &str| p.and_then(|p| p.get(k)).and_then(|v| v.as_u64()).map(|v| v as u32);
                let (name, internal) = (text(&m, "name").to_string(), names.get(*id).unwrap_or_default());
                Some(Piece {
                    id: *id,
                    find: format!("{} {} {id}", name, internal.replace('_', " ")).to_lowercase(),
                    name,
                    internal,
                    slot,
                    hides: ["equip_type", "unknown_27"].iter().filter_map(|k| num(&m, k)).map(|v| v as u8).collect(),
                    style: styles.iter().find(|s| get(&s.0).is_some_and(|v| v > 0)).map(|s| s.1),
                    stance: get(&stance),
                })
            })
            .collect();
        let pieces: BTreeMap<u32, Piece> = pieces.into_iter().map(|p| (p.id, p)).collect();
        let mut kits: [[Vec<u32>; 7]; 2] = Default::default();
        for (id, d) in c.entries(idx::CONFIG, KITS)?.iter() {
            if let Ok(k) = Kit::parse(d) {
                if k.chosen && k.part < 14 && !k.models.is_empty() {
                    kits[k.part as usize / 7][k.part as usize % 7].push(*id);
                }
            }
        }
        let presets = presets(c, &pieces);
        let mut colours: [Vec<Colour>; 5] = Default::default();
        for (i, (_, _, list, names, _)) in COLOURS.iter().enumerate() {
            let names = if *names > 0 { c.enum_values(*names).unwrap_or_default() } else { Default::default() };
            // Without the lists everything keeps the colour it has.
            colours[i] = c.enum_values(*list).unwrap_or_default().into_iter().filter_map(|(k, v)| {
                let n = v.as_u64()? as u32;
                let rgb = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
                Some(Colour { name: names.get(&k).and_then(|n| n.as_str()).map_or(format!("{}", k + 1), String::from), rgb, hsl: 0 })
            }).collect();
        }
        let table: Vec<[f32; 3]> = (0..=u16::MAX).map(|h| hsl_to_rgb(h).map(|v| v * 255.0)).collect();
        for l in &mut colours {
            l.par_iter_mut().for_each(|c| {
                let far = |t: &[f32; 3]| (0..3).map(|i| (t[i] - c.rgb[i] as f32).powi(2)).sum::<f32>();
                c.hsl = table.iter().enumerate().min_by(|a, b| far(a.1).total_cmp(&far(b.1))).map_or(0, |x| x.0 as u16);
            });
        }
        Ok(Self { pieces, presets, kits, colours })
    }
    /// Place of the chosen or usual colour in its list.
    pub fn colour(&self, l: &Look, i: usize) -> usize {
        let list = &self.colours[i];
        l.colours.get(&(i as u8)).map(|k| *k as usize).filter(|k| *k < list.len()).or_else(|| list.iter().position(|c| c.name == COLOURS[i].4)).unwrap_or(if i == 0 { 2 } else { 0 })
    }
    /// Puts something on. What cannot be worn with it comes off.
    pub fn wear(&self, l: &mut Look, item: u32) {
        let Some(p) = self.pieces.get(&item) else { return };
        l.worn.retain(|s, i| !p.hides.contains(s) && !self.pieces.get(i).is_some_and(|o| o.hides.contains(&p.slot)));
        l.worn.insert(p.slot, item);
    }
    pub fn put_on(&self, l: &mut Look, p: &Preset) {
        if !p.over {
            l.worn.clear();
        }
        p.items[l.woman as usize].iter().for_each(|i| self.wear(l, *i));
    }
}

fn presets(c: &Cache, pieces: &BTreeMap<u32, Piece>) -> Vec<Preset> {
    let mut out: Vec<Preset> = vec![];
    let good: Vec<&Piece> = pieces.values().filter(|p| !spare(p)).collect();
    let mut by_name: HashMap<String, &Piece> = HashMap::new();
    for p in &good {
        by_name.entry(p.name.to_lowercase()).or_insert(p);
    }
    let lists = BEST.iter().map(|x| (x, "Best in slot")).chain(CLASSIC.iter().map(|x| (x, "Classic looks")));
    for ((name, items), group) in lists {
        let items: Vec<u32> = items.iter().filter_map(|n| n.strip_prefix('#').map_or_else(|| by_name.get(&n.to_lowercase()).copied(), |i| pieces.get(&i.parse().ok()?))).map(|p| p.id).collect();
        if items.len() > 2 {
            out.push(Preset { name: name.to_string(), group, items: [items.clone(), items], over: false });
        }
    }

    // Things whose names only differ in the kind of clothes.
    struct Family<'a> {
        title: String,
        /// How usual the kind is, and the piece.
        list: Vec<(usize, &'a Piece)>,
    }
    let mut families: BTreeMap<String, Family> = BTreeMap::new();
    for p in &good {
        let (key, title, rank) = stem(&p.name, p.slot);
        if !key.is_empty() {
            let f = families.entry(key).or_insert(Family { title: title.clone(), list: vec![] });
            if p.slot == 4 {
                f.title = title;
            }
            f.list.push((rank, p));
        }
    }
    let same = |a: &str, b: &str| a.bytes().zip(b.bytes()).take_while(|(a, b)| a == b).count();
    let choose = |list: &[(usize, &Piece)], woman: bool| -> Vec<u32> {
        let sex = |p: &Piece| for_woman(&p.internal).is_some_and(|w| w != woman);
        let lead = list.iter().filter(|x| x.1.slot == 4).min_by_key(|x| (sex(x.1), x.0, x.1.id)).map(|x| x.1.internal.as_str()).unwrap_or("");
        let best = |slot: u8, no_two_hands: bool| {
            let l = list.iter().filter(|x| x.1.slot == slot && !(no_two_hands && x.1.hides.contains(&5)));
            l.min_by_key(|x| (sex(x.1), x.0, std::cmp::Reverse(same(&x.1.internal, lead)), x.1.id)).map(|x| x.1.id)
        };
        let off = best(5, false);
        SLOTS.iter().filter_map(|(s, _)| if *s == 3 { best(3, off.is_some()) } else { best(*s, false) }).collect()
    };
    let slots = |v: &[u32]| v.iter().filter_map(|i| pieces.get(i)).map(|p| p.slot).filter(|s| !matches!(s, 3 | 5)).collect::<HashSet<u8>>();
    let group = |v: &[u32], name: &str| -> &'static str {
        let list: Vec<&Piece> = v.iter().filter_map(|i| pieces.get(i)).collect();
        let most = |f: &dyn Fn(&Piece) -> bool| list.iter().filter(|p| f(p)).count() * 2 >= list.len();
        let n = name.to_lowercase();
        for e in ["Christmas", "Halloween", "Easter", "Summer and other events"] {
            if most(&|p| event(&p.internal) == Some(e)) {
                return e;
            }
        }
        if most(&|p| p.internal.starts_with("BARROWS")) {
            "Barrows"
        } else if GODS.iter().any(|g| n.contains(g)) {
            "God armour"
        } else if most(&|p| p.internal.starts_with("TRAIL")) {
            "Treasure Trails"
        } else if most(&|p| p.internal.starts_with("RAND_")) {
            "Dungeoneering"
        } else if let Some(s) = list.iter().find(|p| p.slot == 4).or(list.first()).and_then(|p| p.style) {
            s
        } else if most(&|p| p.internal.starts_with("TRH30") || SKILLS.iter().any(|s| p.internal.to_lowercase().contains(s))) {
            "Skilling outfits"
        } else {
            "Costumes"
        }
    };
    let mut used: HashSet<u32> = HashSet::new();
    let mut names: HashSet<String> = HashSet::new();
    for f in families.values() {
        let items = [choose(&f.list, false), choose(&f.list, true)];
        let s = slots(&items[0]);
        if s.len() < 3 || !(s.contains(&4) || s.contains(&7)) {
            continue;
        }
        used.extend(items.iter().flatten());
        names.insert(f.title.to_lowercase());
        out.push(Preset { group: group(&items[0], &f.title), name: f.title.clone(), items, over: false });
    }

    // Lists the game keeps itself, for outfits with different names.
    for r in c.list(Kind::Enum).iter().flat_map(|l| l.iter()) {
        let Ok(m) = c.config(Kind::Enum, r.id) else { continue };
        if num(&m, "value_type") != Some(33) && num(&m, "value_type") != Some(73 + 1000) && !text(&m, "value_type_name").contains("item") {
            continue;
        }
        let v: Vec<&Piece> = c.enum_values(r.id).unwrap_or_default().values().filter_map(|v| pieces.get(&(v.as_u64()? as u32))).filter(|p| !spare(p)).collect();
        let ids: Vec<u32> = v.iter().map(|p| p.id).collect();
        let all = slots(&ids);
        if !(3..=12).contains(&v.len()) || all.len() < 3 || !all.contains(&4) || all.iter().any(|s| v.iter().filter(|p| p.slot == *s).count() > 2) {
            continue;
        }
        if ids.iter().filter(|i| used.contains(i)).count() * 2 > ids.len() {
            continue;
        }
        let list: Vec<(usize, &Piece)> = v.iter().map(|p| (0, *p)).collect();
        let items = [choose(&list, false), choose(&list, true)];
        // Words most of the names share, or else the name of the list.
        let first = v.iter().find(|p| p.slot == 4).unwrap_or(&v[0]);
        let shared: Vec<&str> = first.name.split_whitespace().filter(|w| v.iter().filter(|p| p.name.contains(*w)).count() * 5 >= v.len() * 3).collect();
        let name = shared.join(" ");
        let name = name.trim_start_matches("of ").trim_start_matches("the ").to_string();
        if name.len() < 3 || !names.insert(name.to_lowercase()) {
            continue;
        }
        used.extend(&ids);
        out.push(Preset { group: group(&items[0], &name), name, items, over: false });
    }

    // Single things: rares, capes with their hood, and what is left of the holidays.
    let mut seen = HashSet::new();
    let mut single = |name: &str, group: &'static str, items: Vec<u32>| {
        if seen.insert(name.to_lowercase()) {
            out.push(Preset { name: name.into(), group, items: [items.clone(), items], over: true });
        }
    };
    for p in &good {
        let n = p.name.to_lowercase();
        if p.slot == 0 && ["partyhat", "party hat", "santa hat", "hallowe'en mask"].iter().any(|w| n.contains(w)) || RARES.iter().any(|r| r.to_lowercase() == n) {
            single(&p.name, "Rares", vec![p.id]);
        }
        let mut w = n.split(' ');
        let skill = w.next().unwrap_or("");
        if p.slot == 1 && n.contains(" cape") && (SKILLS.contains(&skill) && matches!(w.next(), Some("cape" | "master")) || ["quest cape", "max cape"].contains(&n.as_str()) || skill == "completionist") {
            let hood = by_name.get(&format!("{skill} hood")).filter(|h| h.slot == 0).map(|h| h.id);
            single(&p.name, "Skill capes", hood.into_iter().chain([p.id]).collect());
        }
    }
    for p in good.iter().filter(|p| !used.contains(&p.id) && !matches!(p.slot, 12 | 14)) {
        if let Some(e) = event(&p.internal) {
            single(&p.name, e, vec![p.id]);
        }
    }
    let place = |g: &str| GROUPS.iter().position(|x| *x == g);
    out.sort_by_cached_key(|p| (place(p.group), p.over && p.group != "Rares" && p.group != "Skill capes", if matches!(p.group, "Best in slot" | "Classic looks" | "Rares" | "Skill capes") { String::new() } else { p.name.to_lowercase() }));
    out
}

/// A part of the body, such as a hair style.
struct Kit {
    part: u8,
    models: Vec<u32>,
    /// Players can choose it.
    chosen: bool,
    recolour: Vec<(u16, u16)>,
    retexture: Vec<(u16, u16)>,
}
impl Kit {
    fn parse(d: &[u8]) -> Result<Self> {
        let mut r = Reader::new(d);
        let mut k = Kit { part: 255, models: vec![], chosen: true, recolour: vec![], retexture: vec![] };
        let big = |r: &mut Reader| -> Result<u32> {
            let a = r.u16()? as u32;
            Ok(if a & 0x8000 != 0 { (a & 0x7fff) << 16 | r.u16()? as u32 } else { a })
        };
        loop {
            match r.u8()? {
                0 => return Ok(k),
                1 => k.part = r.u8()?,
                2 => k.models = (0..r.u8()?).map(|_| big(&mut r)).collect::<Result<_>>()?,
                3 => k.chosen = false,
                o @ (40 | 41) => {
                    let v = (0..r.u8()?).map(|_| Ok((r.u16()?, r.u16()?))).collect::<Result<_>>()?;
                    if o == 40 { k.recolour = v } else { k.retexture = v }
                }
                44 | 45 => drop(r.u16()?),
                60..70 => drop(big(&mut r)?),
                o => bail!("unknown body part field {o}"),
            }
        }
    }
}

/// The character with everything it wears, and the names of what could not be read.
pub fn model(c: &Cache, w: &Wardrobe, l: &Look) -> Result<(Model, Vec<String>)> {
    let mut missing = vec![];
    let worn: Vec<&Piece> = l.worn.values().filter_map(|i| w.pieces.get(i)).collect();
    let covered = |s: u8| l.worn.contains_key(&s) || worn.iter().any(|p| p.hides.contains(&s));
    let mut whole = Model::default();
    let kits = c.entries(idx::CONFIG, KITS)?;
    for (i, (_, slot, usual)) in PARTS.iter().enumerate() {
        let id = l.parts[l.woman as usize].get(&(i as u8)).copied().or(usual[l.woman as usize]);
        let Some((_, d)) = id.filter(|_| !covered(*slot)).and_then(|id| kits.iter().find(|k| k.0 == id)) else { continue };
        let k = Kit::parse(d)?;
        let mut part = Model::default();
        for m in k.models {
            part.merge(c.model(m)?);
        }
        part.recolour(&k.recolour, &k.retexture);
        whole.merge(part);
    }
    // The whole body, also what is covered.
    let mut body: Option<Model> = None;
    for p in worn {
        match c.worn_model(p.id, l.woman) {
            Ok(mut m) => {
                if p.slot == AURA {
                    m.free_loose();
                } else if m.verts.iter().any(|v| v.bone == 0) {
                    if body.is_none() {
                        let mut all = Model::default();
                        for (i, (_, _, usual)) in PARTS.iter().enumerate() {
                            let id = l.parts[l.woman as usize].get(&(i as u8)).copied().or(usual[l.woman as usize]);
                            let Some((_, d)) = id.and_then(|id| kits.iter().find(|k| k.0 == id)) else { continue };
                            for m in Kit::parse(d)?.models {
                                all.merge(c.model(m)?);
                            }
                        }
                        body = Some(all);
                    }
                    if let Some(b) = &body {
                        m.join_body(b);
                    }
                }
                whole.merge(m);
            }
            Err(_) => missing.push(p.title().to_string()),
        }
    }
    if whole.triangles() == 0 {
        bail!("there is nothing to show");
    }
    // Clothes that show skin have the same colours for it.
    let list: Vec<(u16, u16)> = COLOURS.iter().enumerate().filter_map(|(i, x)| Some((x.1, w.colours[i].get(w.colour(l, i))?.hsl))).collect();
    whole.recolour(&list, &[]);
    Ok((whole, missing))
}
pub fn scene(c: &Cache, w: &Wardrobe, l: &Look, texture: usize) -> Result<(Scene, Vec<String>)> {
    let (m, missing) = model(c, w, l)?;
    let mut s = c.scene(m, texture);
    // Seen from where the person fits, so that it does not shrink when it takes a long weapon.
    let mut bare = l.clone();
    bare.worn.retain(|s, _| !matches!(s, 1 | 3 | 5 | 14 | 18));
    let bare = Scene::new(model(c, w, &bare)?.0, Default::default());
    (s.centre, s.radius) = (bare.centre, s.radius.min(bare.radius * 1.15));
    s.floor = 0.0;
    s.legs = Some(bare.model.into());
    Ok((s, missing))
}
/// Standing, walking and running with the weapon that is held.
pub fn movements(c: &Cache, w: &Wardrobe, l: &Look) -> Vec<(String, u32)> {
    let held = l.worn.get(&3).and_then(|i| w.pieces.get(i)).and_then(|p| p.stance);
    let own = held.map(|s| c.set_animations(s)).unwrap_or_default();
    if own.is_empty() { [("Stand", 808), ("Walk", 819), ("Run", 824)].map(|(n, a)| (n.to_string(), a)).to_vec() } else { own }
}
pub type Shared = Arc<Wardrobe>;

#[cfg(test)]
mod tests {
    use super::*;
    fn piece(id: u32, slot: u8, hides: &[u8]) -> (u32, Piece) {
        (id, Piece { id, name: String::new(), internal: String::new(), find: String::new(), slot, hides: hides.into(), style: None, stance: None })
    }

    #[test]
    fn names_without_clothes() {
        let s = |n, slot| {
            let (a, b, _) = stem(n, slot);
            (a, b)
        };
        assert_eq!(s("Bandos chestplate", 4), ("bandos".into(), "Bandos".into()));
        assert_eq!(s("Rune sq shield (h1)", 5), ("rune (h1)".into(), "Rune (h1)".into()));
        assert_eq!(s("Garb of subjugation", 4).1, "Subjugation");
        assert_eq!(s("Mystic robe top", 4).0, s("Mystic robe bottom", 7).0);
        assert!(stem("Rune full helm", 0).2 < stem("Rune med helm", 0).2);
    }
    #[test]
    fn two_hands() {
        let w = Wardrobe { pieces: [piece(1, 3, &[5]), piece(2, 5, &[]), piece(3, 3, &[]), piece(4, 0, &[8, 11])].into(), presets: vec![], kits: Default::default(), colours: Default::default() };
        let mut l = Look::default();
        for (item, now) in [(2, vec![2]), (3, vec![3, 2]), (1, vec![1]), (4, vec![4, 1]), (2, vec![4, 2]), (99, vec![4, 2])] {
            w.wear(&mut l, item);
            assert_eq!(l.worn.values().copied().collect::<Vec<_>>(), now, "after {item}");
        }
    }
    /// RSCT_CACHE=folder cargo test -- --ignored
    #[test]
    #[ignore]
    fn best_in_slot() {
        let c = Cache::new(crate::source::open_dir(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").as_ref()).unwrap(), None);
        let w = Wardrobe::load(&c).unwrap();
        for (name, items) in BEST {
            let p = w.presets.iter().find(|p| p.name == name && p.group == "Best in slot").unwrap_or_else(|| panic!("{name} is missing"));
            let have: Vec<&str> = p.items[0].iter().map(|i| w.pieces[i].name.as_str()).collect();
            assert_eq!(have, items, "{name}");
            let mut l = Look::default();
            w.put_on(&mut l, p);
            assert_eq!(l.worn.len(), items.len(), "{name}: not everything can be worn together");
        }
    }
    /// RSCT_CACHE=folder cargo test -- --ignored
    #[test]
    #[ignore]
    fn trails_of_auras() {
        use crate::{anim::Rest, particles::Cloud, travel::feet};
        let c = Cache::new(crate::source::open_dir(std::env::var_os("RSCT_CACHE").expect("RSCT_CACHE").as_ref()).unwrap(), None);
        let w = Wardrobe::load(&c).unwrap();
        let run = c.animation(824).unwrap();
        let mut n = 0;
        for p in w.pieces.values().filter(|p| p.slot == AURA && c.worn_model(p.id, false).is_ok_and(|m| !m.emitters.is_empty())) {
            let mut l = Look::default();
            l.worn.insert(AURA, p.id);
            let s = scene(&c, &w, &l, 16).unwrap().0;
            let rest = Rest::new(&s.model);
            let v = feet(&s, &rest, &run);
            assert!(v[0] == 0.0 && v[1] < -1600.0, "{} runs to {v:?}", p.name);
            let cloud = Cloud::new(&s, Some((&run, &rest)));
            let far = |v| cloud.at(0.3, v).iter().map(|d| d.pos[2]).fold(0.0, f32::max);
            if s.trail() > 0.0 {
                assert!(far(v) > 1000.0 && far([0.0; 2]) < 900.0, "{} leaves nothing behind: {} {}", p.name, far(v), far([0.0; 2]));
            }
            // Places on the ground stay there.
            let pose = run.pose(&s.model, &rest, 0.3);
            for i in s.model.emitters.iter().flat_map(|e| e.at).filter(|i| s.model.verts[*i as usize].bone == 0) {
                assert_eq!(pose[i as usize].0, s.model.verts[i as usize].pos, "{}", p.name);
            }
            n += 1;
        }
        assert!(n > 25, "{n}");
    }
    #[test]
    fn events_by_name() {
        assert_eq!(event("XMAS08_SANTA_SUIT_GLOVES"), Some("Christmas"));
        assert_eq!(event("HW06_SPOOKY_BODY"), Some("Halloween"));
        assert_eq!((event("MTX_EASTERN_CREW"), event("EASTER24_BUNNY_HEAD")), (None, Some("Easter")));
        assert!(GROUPS.len() == GROUPS.iter().collect::<HashSet<_>>().len());
    }
}
