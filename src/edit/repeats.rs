//! Finds the same text across pages.
use super::{
    objects::{Item, Kind, fits, items, norm, overlap},
    session::Session,
};
use crate::pdf::{PdfPage, Rect, page};
use anyhow::Result;
use indexmap::IndexMap;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Match {
    #[default]
    Smart,
    Line,
    Exact,
}
impl Match {
    pub const ALL: [Self; 3] = [Self::Smart, Self::Line, Self::Exact];
    pub fn name(self) -> &'static str {
        match self {
            Self::Smart => "Smart labels",
            Self::Line => "Whole line",
            Self::Exact => "Exact text",
        }
    }
}

/// Ignores case, accents and trailing dots or colons.
pub fn label_key(text: &str) -> String {
    let value: String = norm(text)
        .replace('đ', "d")
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .collect();
    let trimmed = value
        .trim_end_matches(|c: char| c.is_whitespace() || ":：.…_·•".contains(c))
        .trim();
    if trimmed.is_empty() {
        value
    } else {
        trimmed.to_owned()
    }
}

/// Every occurrence of `query` inside a line, with tight bounds.
pub fn exact_items(target: &mut PdfPage, number: usize, query: &str) -> Result<Vec<Item>> {
    let backgrounds = items(target, number, Kind::Fill)?;
    let needle: Vec<char> = query.nfd().collect();
    let mut out = Vec::new();
    if needle.is_empty() {
        return Ok(out);
    }
    for line in page::lines(target)? {
        let mut text = Vec::new();
        let mut positions = Vec::new();
        for (i, (glyph, _)) in line.glyphs.iter().enumerate() {
            for c in glyph.to_lowercase().nfd() {
                let c = if c.is_whitespace() { ' ' } else { c };
                if c == ' ' && text.last().is_none_or(|l| *l == ' ') {
                    continue;
                }
                text.push(c);
                positions.push(i);
            }
        }
        let mut at = 0;
        while at + needle.len() <= text.len() {
            let end = at + needle.len();
            if text[at..end] != needle[..] {
                at += 1;
                continue;
            }
            let found = &line.glyphs[positions[at]..=positions[end - 1]];
            at = end;
            // "a" must not match the first half of "á".
            if text.get(end).is_some_and(|c| is_combining_mark(*c)) {
                continue;
            }
            let Some(r) = Rect::around(found.iter().map(|g| g.1)).filter(|r| !r.is_empty()) else {
                continue;
            };
            let label = found.iter().map(|g| g.0).collect();
            let mut item = Item::new(number, Kind::Text, r, label, -(out.len() as i32) - 1);
            item.background = backgrounds
                .iter()
                .map(|b| b.bounds)
                .find(|b| fits(b, &r, 1.15, 1.65));
            out.push(item);
        }
    }
    Ok(out)
}

/// False when the item is hidden or already covered by another change.
pub fn available(s: &Session, item: &Item) -> bool {
    if s.state.hidden.contains(&(item.page, item.kind)) || s.state.changes.contains_key(&item.key())
    {
        return false;
    }
    let r = item.bounds;
    item.kind != Kind::Text
        || !s.state.changes.values().map(|c| &c.item).any(|other| {
            other.page == item.page
                && other.kind == Kind::Text
                && (other.index < 0 || item.index < 0)
                && overlap(&r, &other.bounds) > 0.55 * r.area().min(other.bounds.area())
        })
}

/// Groups of matching text. Labels on a coloured background come first, then larger groups.
pub fn scan(s: &mut Session, query: &str, mode: Match) -> Result<Vec<Vec<Item>>> {
    let query = norm(query);
    let smart = mode == Match::Smart;
    let exact = mode == Match::Exact && !query.is_empty();
    let needle = if smart {
        label_key(&query)
    } else {
        query.clone()
    };
    if !query.is_empty() && needle.is_empty() {
        return Ok(Vec::new());
    }
    let mut groups = IndexMap::<String, Vec<Item>>::new();
    for p in s.state.order.clone() {
        if s.state.hidden.contains(&(p, Kind::Text)) {
            continue;
        }
        let mut source = page::load(&s.source, p)?;
        let backgrounds = if smart {
            items(&mut source, p, Kind::Fill)?
        } else {
            Vec::new()
        };
        let found = if exact {
            exact_items(&mut source, p, &query)?
        } else {
            items(&mut source, p, Kind::Text)?
        };
        let mut visible: Option<Vec<Rect>> = None;
        for mut item in found {
            let key = if smart {
                label_key(&item.label)
            } else {
                norm(&item.label)
            };
            let noise = key.chars().count() < 2 || !key.chars().any(char::is_alphabetic);
            let mismatch = if smart {
                needle != key
            } else {
                !key.contains(&needle)
            };
            if smart && query.is_empty() && noise
                || !needle.is_empty() && mismatch
                || !available(s, &item)
            {
                continue;
            }
            // Text removed by the cleanup must not be offered again.
            let visible = match &mut visible {
                Some(v) => v,
                None => {
                    let lines = page::lines(&mut s.rendered(p)?)?;
                    visible.insert(lines.into_iter().map(|l| l.bounds).collect())
                }
            };
            let r = item.bounds;
            if !visible.iter().any(|v| overlap(v, &r) > 0.55 * r.area()) {
                continue;
            }
            if smart && item.background.is_none() {
                item.background = backgrounds
                    .iter()
                    .map(|b| b.bounds)
                    .find(|b| fits(b, &r, 1.45, 1.65));
            }
            groups.entry(key).or_default().push(item);
        }
    }
    let mut groups: Vec<_> = groups
        .into_values()
        .filter(|g| !query.is_empty() || g.len() > 1)
        .collect();
    groups.sort_by_key(|g| {
        (
            !g.iter().any(|i| i.background.is_some()),
            std::cmp::Reverse(g.len()),
        )
    });
    Ok(groups)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_ignore_accents_and_punctuation() {
        assert_eq!(label_key("  Đáp  Án : "), "dap an");
        assert_eq!(label_key("ĐÁP ÁN..."), "dap an");
        assert_eq!(label_key("..."), "...");
    }
}
