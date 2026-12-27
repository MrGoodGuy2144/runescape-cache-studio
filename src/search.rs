//! Searching everything at once.
use crate::cache::{Cache, Kind, Row};
use anyhow::Result;
use rayon::prelude::*;
use serde_json::{Map, Value};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// What someone typed: words that must all occur, or a number.
pub struct Query {
    pub text: String,
    words: Vec<String>,
    number: Option<u32>,
    later: String,
}
impl Query {
    pub fn new(text: &str) -> Self {
        let text = text.trim().to_lowercase();
        let words = text.split_whitespace().map(String::from).collect();
        Self { words, number: text.parse().ok(), later: format!(" {text}"), text }
    }
    pub fn fits(&self, r: &Row) -> bool {
        self.number == Some(r.id) || self.words.iter().all(|w| r.find.contains(w))
    }
    /// How good a row that fits is; lower is better.
    pub fn rank(&self, r: &Row) -> u8 {
        let t = r.find.trim_start();
        if self.number == Some(r.id) {
            0
        } else if t.starts_with(&self.text) {
            if r.title().len() == self.text.len() { 1 } else { 2 }
        } else if r.find.contains(&self.later) {
            3
        } else {
            4
        }
    }
    /// Positions of the best rows, the rank of the first one, and how many fit in all.
    pub fn best(&self, rows: &[Row], most: usize) -> (Vec<u32>, u8, usize) {
        if self.text.is_empty() {
            return (vec![], u8::MAX, 0);
        }
        // Among equals: what is on this computer, then short names, then low numbers.
        let key = |i: u32, r: &Row| (self.rank(r), r.note == "not downloaded", r.title().len(), r.id, i);
        let mut hits: Vec<_> = rows.par_iter().enumerate().filter(|(_, r)| self.fits(r)).map(|(i, r)| key(i as u32, r)).collect();
        let all = hits.len();
        if all > most {
            hits.select_nth_unstable(most);
            hits.truncate(most);
        }
        hits.sort_unstable();
        (hits.iter().map(|h| h.4).collect(), hits.first().map_or(u8::MAX, |h| h.0), all)
    }
    /// Positions of the newest rows, also without a text, and how many there are in all. Files have a
    /// date. Game data has none, but there new things get the next free number.
    pub fn newest(&self, rows: &[Row], most: usize) -> (Vec<u32>, usize) {
        // Without a text, things without any name say nothing, unless the whole list is like that.
        let named = |r: &Row| !r.name.is_empty() || !r.internal.is_empty();
        let all = !self.text.is_empty() || !rows.iter().any(named);
        let mut v: Vec<_> = rows.iter().enumerate().filter(|(_, r)| (all || named(r)) && self.fits(r)).map(|(i, r)| (r.date.map(|d| d / 86400), r.id, i as u32)).collect();
        v.sort_unstable_by(|a, b| b.cmp(a));
        (v.iter().take(most).map(|x| x.2).collect(), v.len())
    }
    fn in_text(&self, s: &str) -> bool {
        let s = s.to_lowercase();
        self.words.iter().all(|w| s.contains(w))
    }
    /// The first text in here with all the words, and the property it belongs to.
    fn find_in(&self, key: &str, v: &Value) -> Option<(String, String)> {
        match v {
            Value::String(s) if self.in_text(s) => Some((key.into(), s.clone())),
            Value::Array(a) => a.iter().find_map(|v| self.find_in(key, v)),
            Value::Object(m) => m.iter().find_map(|(k, v)| self.find_in(k, v)),
            _ => None,
        }
    }
}

/// One thing with the text in its properties, and where.
pub struct Inside {
    pub id: u32,
    pub title: String,
    pub place: String,
}
/// Things with the words in the text of a property though not in their name: the first or newest ones
/// and the number of all.
pub fn inside(c: &Cache, kind: Kind, q: &Query, newest: bool, most: usize, stop: &AtomicBool) -> Result<(Vec<Inside>, usize)> {
    if q.text.is_empty() {
        return Ok((vec![], 0));
    }
    let rows = c.list(kind)?;
    let raw = c.all_raw(kind)?;
    let schema = kind.schema();
    let mut hits: Vec<(u32, Map<String, Value>)> = raw
        .par_iter()
        .filter(|_| !stop.load(Relaxed))
        .filter_map(|(id, d)| {
            let m = schema.decode(d).ok()?;
            m.iter().find_map(|(k, v)| q.find_in(k, v))?;
            let known = rows.binary_search_by_key(id, |r| r.id).is_ok_and(|i| q.fits(&rows[i]));
            (!known).then_some((*id, m))
        })
        .collect();
    hits.sort_by_key(|h| h.0);
    if newest {
        hits.reverse();
    }
    let all = hits.len();
    let show = |(id, m): (u32, Map<String, Value>)| {
        // The readable form has names in place of parameter numbers.
        let (key, text) = c.readable(kind, m).iter().find_map(|(k, v)| q.find_in(k, v)).unwrap_or_default();
        let title = rows.binary_search_by_key(&id, |r| r.id).ok().map(|i| &rows[i]);
        let title = title.filter(|r| !r.name.is_empty() || !r.internal.is_empty()).map_or(String::new(), |r| r.title().into());
        Inside { id, title, place: format!("{}: {}", key.replace('_', " "), excerpt(&text, &q.words[0])) }
    };
    Ok((hits.into_iter().take(most).map(show).collect(), all))
}

/// A short piece of a long text around a word.
fn excerpt(text: &str, word: &str) -> String {
    let text = text.replace("<br>", " ");
    let text: Vec<char> = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
    let low: Vec<char> = text.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
    let word: Vec<char> = word.chars().collect();
    let at = low.windows(word.len().max(1)).position(|w| w == word).unwrap_or(0);
    // Start at a word a little before it.
    let mut from = if text.len() <= 90 { 0 } else { at.saturating_sub(15) };
    while from > 0 && text[from - 1] != ' ' {
        from -= 1;
    }
    let to = (from + 90).min(text.len());
    let cut: String = text[from..to].iter().collect();
    format!("{}{cut}{}", if from > 0 { "..." } else { "" }, if to < text.len() { "..." } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn best_first() {
        let row = |id, name: &str, internal: &str, note: &str| Row::new(id, name.into(), internal.into(), note.into());
        let rows = [row(1, "Old whip", "", ""), row(2, "Whiplash", "", ""), row(3, "Bucket", "BIG_WHIP", ""), row(4, "Whip", "", ""), row(5, "", "WHIP", "not downloaded"), row(6, "Bowwhip", "", ""), row(77, "Rope", "", "")];
        let ids = |t: &str, n| {
            let (v, rank, all) = Query::new(t).best(&rows, n);
            (v.iter().map(|i| rows[*i as usize].id).collect::<Vec<_>>(), rank, all)
        };
        assert_eq!(ids(" WHIP ", 10), (vec![4, 5, 2, 3, 1, 6], 1, 6));
        assert_eq!(ids("whip", 2), (vec![4, 5], 1, 6));
        assert_eq!(ids("77", 9), (vec![77], 0, 1));
        assert_eq!(ids("whip old", 9), (vec![1], 4, 1));
        assert_eq!(ids("", 9), (vec![], u8::MAX, 0));
    }

    #[test]
    fn newest_first() {
        let row = |id, name: &str, date| Row { date, ..Row::new(id, name.into(), String::new(), String::new()) };
        let ids = |rows: &[Row], t: &str, n| {
            let (v, all) = Query::new(t).newest(rows, n);
            (v.iter().map(|i| rows[*i as usize].id).collect::<Vec<_>>(), all)
        };
        let files = [row(1, "Old", None), row(2, "Filled gap", Some(900_000)), row(3, "Older", Some(500_002)), row(4, "", Some(900_000)), row(5, "Gap", Some(500_001))];
        assert_eq!(ids(&files, "", 3), (vec![2, 5, 3], 4));
        assert_eq!(ids(&files, "gap", 9), (vec![2, 5], 2));
        assert_eq!(ids(&files, "4", 9), (vec![4], 1));
        let nameless = [row(1, "", None), row(2, "", None)];
        assert_eq!(ids(&nameless, "", 9), (vec![2, 1], 2));
        for (s, d) in [(0, "1 Jan 1970"), (951_782_400, "29 Feb 2000"), (1_796_902_852, "10 Dec 2026"), (1_798_761_599, "31 Dec 2026"), (1_798_761_600, "1 Jan 2027")] {
            assert_eq!(crate::core::day(s), d);
        }
    }

    #[test]
    fn excerpts() {
        assert_eq!(excerpt("Talk<br>to Effigy", "effigy"), "Talk to Effigy");
        let e = excerpt(&format!("{} İ Needle here {}", "word ".repeat(40), "tail ".repeat(40)), "needle");
        assert!(e.starts_with("...") && e.ends_with("...") && e.contains("Needle here") && e.chars().count() < 100, "{e}");
        let v = serde_json::json!({"a": [1, {"b": "Beer (or 2 coins)"}]});
        assert_eq!(Query::new("coins beer").find_in("x", &v), Some(("b".into(), "Beer (or 2 coins)".into())));
    }
}
