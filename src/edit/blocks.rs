//! Joins neighbouring lines into paragraphs that can be edited together.
use super::{
    objects::{Change, Item, Key, Kind, Replacement},
    session::State,
    text::TextBox,
};
use crate::pdf::Rect;
use std::collections::HashSet;

/// Labels such as "Câu 12", "a) " or a bullet always begin a new block.
fn starts_block(label: &str) -> bool {
    let label = label.to_lowercase();
    if label.starts_with(['•', '▪', '–']) {
        return true;
    }
    let mut words = label.split_whitespace();
    let (Some(first), second) = (words.next(), words.next().unwrap_or("")) else {
        return false;
    };
    let ends = |rest: &str| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_');
    if matches!(
        first,
        "câu" | "question" | "bài" | "phần" | "chapter" | "section"
    ) {
        let rest = second.trim_start_matches(|c: char| c.is_numeric() || "ivxlcdm".contains(c));
        return rest.len() < second.len() && ends(rest);
    }
    if first == "đáp" && second.strip_prefix("số").is_some_and(ends) || label.starts_with("đápsố")
    {
        return true;
    }
    let mark = first.strip_suffix(['.', ')']).unwrap_or("");
    (1..=3).contains(&mark.len())
        && mark
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_numeric())
        && !second.is_empty()
}

fn continues(first: &Item, last: &Item, line: &Item) -> bool {
    if last.background.is_some() || line.background.is_some() || starts_block(&line.label) {
        return false;
    }
    let (a, b) = (last.bounds, line.bounds);
    let h = a.height().max(b.height());
    let step = b.y0 - a.y0;
    if h == 0. || a.height().min(b.height()) < 0.72 * h || !(0.75 * h..=1.65 * h).contains(&step) {
        return false;
    }
    let shared = a.x1.min(b.x1) - a.x0.max(b.x0);
    if (first.bounds.x0 - b.x0).abs() > 1.9 * h
        || shared < h.min(a.width() * 0.65).min(b.width() * 0.65)
        || a.width() < 3. * h
    {
        return false;
    }
    let upper = |s: &str| s.chars().any(char::is_uppercase) && !s.chars().any(char::is_lowercase);
    if upper(&last.label) && !upper(&line.label) {
        return false;
    }
    last.block == line.block
        || a.width() >= (6. * h).max(0.78 * b.width())
            && !last.label.ends_with(['.', ':', '!', '?'])
}

fn paragraph(mut lines: Vec<Item>) -> Item {
    if lines.len() == 1 {
        return lines.remove(0);
    }
    let mut joined = lines[0].clone();
    joined.runs.clear();
    for line in &lines {
        joined.bounds = joined.bounds.union(&line.bounds);
        for (i, (style, text)) in line.runs.iter().enumerate() {
            let mut text = text.as_str();
            if i == 0 {
                text = text.trim_start();
            }
            if i + 1 == line.runs.len() {
                text = text.trim_end();
            }
            let mut text = text.to_owned();
            if i == 0
                && joined
                    .runs
                    .last()
                    .is_some_and(|r| !r.1.ends_with(['-', ' ']))
            {
                text.insert(0, ' ');
            }
            match joined.runs.last_mut() {
                Some((last, value)) if last == style => value.push_str(&text),
                _ if !text.is_empty() => joined.runs.push((*style, text)),
                _ => {}
            }
        }
    }
    let labels: Vec<_> = lines.iter().map(|l| l.label.as_str()).collect();
    joined.label = labels.join(" ");
    joined.members = lines;
    joined
}

/// Lines in `locked` stay on their own.
pub fn join(lines: Vec<Item>, locked: &HashSet<Key>) -> Vec<Item> {
    let mut out = Vec::new();
    let mut group: Vec<Item> = Vec::new();
    for line in lines {
        let alone = locked.contains(&line.key());
        if let (Some(first), Some(last)) = (group.first(), group.last())
            && (alone || !continues(first, last, &line))
        {
            out.push(paragraph(std::mem::take(&mut group)));
        }
        if alone {
            out.push(line);
        } else {
            group.push(line);
        }
    }
    if !group.is_empty() {
        out.push(paragraph(group));
    }
    out
}

/// Replaces an item, or removes it when `text` is `None`. A paragraph becomes one box.
pub fn write(state: &mut State, item: &Item, mut text: Option<TextBox>) {
    let parts = if item.members.is_empty() {
        std::slice::from_ref(item)
    } else {
        &item.members
    };
    for part in parts {
        let replacement = text.take().map(Replacement::Text);
        state
            .changes
            .insert(part.key(), Change::new(part.clone(), replacement));
    }
}

/// Areas on the page already changed through an exact text match.
pub fn partly_changed(state: &State, page: usize) -> Vec<Rect> {
    state
        .changes
        .values()
        .map(|c| &c.item)
        .filter(|i| i.page == page && i.kind == Kind::Text && i.index < 0)
        .map(|i| i.bounds)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::text::Style;

    fn line(index: i32, y: f32, width: f32, text: &str) -> Item {
        let r = Rect::new(50., y, 50. + width, y + 12.);
        let mut item = Item::new(0, Kind::Text, r, text.into(), index);
        item.runs = vec![(Style::default(), format!("{text} "))];
        item
    }

    #[test]
    fn labels() {
        for s in [
            "Câu 1: x",
            "a) đúng",
            "12. abc",
            "• ý",
            "Đáp số: 5",
            "Phần IV",
        ] {
            assert!(starts_block(s), "{s}");
        }
        for s in ["Câu hỏi", "abcd. x", "a)", "Bài làm", "nước"] {
            assert!(!starts_block(s), "{s}");
        }
    }

    #[test]
    fn joins_wrapped_lines_only() {
        let lines = vec![
            line(0, 100., 400., "Cho một dòng dài"),
            line(1, 115., 380., "tiếp tục ở đây."),
            line(2, 130., 300., "Câu 2: khác"),
        ];
        let joined = join(lines.clone(), &HashSet::new());
        assert_eq!(joined.len(), 2);
        assert_eq!(joined[0].label, "Cho một dòng dài tiếp tục ở đây.");
        assert_eq!(joined[0].runs[0].1, "Cho một dòng dài tiếp tục ở đây.");
        let locked = HashSet::from([lines[1].key()]);
        assert_eq!(join(lines, &locked).len(), 3);
    }
}
