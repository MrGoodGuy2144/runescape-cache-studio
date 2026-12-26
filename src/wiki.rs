//! Links to the RuneScape Wiki. Only made here; nothing is loaded from the wiki by the program.
use crate::cache::{Cache, Kind};
use crate::gui::Page;

const SITE: &str = "https://runescape.wiki/w/Special:";
/// Tracks that share their name with something else, so that their page is called
/// "Name (music track)". From the wiki's category Music tracks, December 2026.
const SHARED: &str = include_str!("music-pages.txt");

/// What the wiki calls this kind. It has no pages for the others.
fn kind(page: Page) -> Option<&'static str> {
    Some(match page {
        Page::Data(Kind::Item) | Page::Transmogs => "item",
        Page::Data(Kind::Npc) => "npc",
        Page::Data(Kind::Object) => "object",
        Page::Data(Kind::Quest) => "quest",
        Page::Data(Kind::Achievement) => "achievement",
        Page::Music => "music",
        _ => return None,
    })
}
pub fn has(page: Page) -> bool {
    kind(page).is_some()
}

/// The page of one thing, or none when it has no name or the wiki has no such pages.
pub fn of(c: &Cache, page: Page, id: u32) -> Option<String> {
    let name = match page {
        Page::Music => c.tracks().ok()?.into_iter().find(|r| r.id == id)?.name,
        _ => {
            let l = c.list(if page == Page::Transmogs { Kind::Item } else if let Page::Data(k) = page { k } else { return None }).ok()?;
            l[l.binary_search_by_key(&id, |r| r.id).ok()?].name.clone()
        }
    };
    link(page, id, &name)
}

/// The wiki finds the exact page by number, by name when it does not know the number,
/// and searches for the name when there is no such page either.
///
/// Lists show internal names such as OAK_TREE_2 for things without a name; those are no names here.
pub fn link(page: Page, id: u32, name: &str) -> Option<String> {
    let kind = kind(page)?;
    let mut name = plain(name);
    let internal = name.contains('_') && !name.contains(|c: char| c.is_lowercase());
    if name.is_empty() || internal || name == "(no name)" || name == page.nameless(id) {
        return None;
    }
    if kind == "music" {
        // The numbers of tracks are not known there.
        if SHARED.lines().any(|l| l == name) {
            name += " (music track)";
        }
        return Some(format!("{SITE}Search?search={}&go=Go", encode(&name)));
    }
    Some(format!("{SITE}Lookup?type={kind}&id={id}&name={}", encode(&name)))
}

/// Without colours, and without what the game adds to copies of an item that share a page.
fn plain(name: &str) -> String {
    let mut out = String::new();
    let mut rest = name;
    while let Some((a, b)) = rest.split_once('<') {
        out += a;
        match b.split_once('>') {
            Some((_, b)) => rest = b,
            None => rest = b,
        }
    }
    out += rest;
    let mut s = out.trim();
    while let Some(x) = [" (noted)", " (lent)", " (bound)"].iter().find_map(|e| s.strip_suffix(e)) {
        s = x.trim_end();
    }
    s.to_string()
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { out.push(b as char) } else { out += &format!("%{b:02X}") }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_to_the_wiki() {
        let item = |n| link(Page::Data(Kind::Item), 7, n);
        let to = |n: &str| Some(format!("https://runescape.wiki/w/Special:Lookup?type=item&id=7&name={n}"));
        assert_eq!(item("Abyssal whip"), to("Abyssal%20whip"));
        assert_eq!(item("Invention potion (1) (noted)"), to("Invention%20potion%20%281%29"));
        assert_eq!(item("<col=ffff00>Frank & Co</col>"), to("Frank%20%26%20Co"));
        assert_eq!(item("Café"), to("Caf%C3%A9"));
        assert_eq!((item(""), item("<col=0>")), (None, None));
        let music = |n| link(Page::Music, 7, n).unwrap();
        assert!(music("Sea Shanty 2").ends_with("search=Sea%20Shanty%202&go=Go"));
        assert!(music("Anima").ends_with("search=Anima%20%28music%20track%29&go=Go"));
        assert_eq!((item("OAK_TREE_2"), item("(no name)"), item("Item 7")), (None, None, None));
        assert_eq!(link(Page::Models, 7, "x"), None);
    }
}
