//! Minimal content-stream reader used to recolour one filled rectangle in place.
use super::geom::{Rect, concat};
use mupdf::Matrix;
use std::ops::Range;

/// A `x y w h re` immediately painted by a fill operator.
pub struct FilledRect {
    pub span: Range<usize>,
    pub paint: Vec<u8>,
    pub rect: Rect,
    /// User space to default PDF space at that point in the stream.
    pub ctm: Matrix,
}

fn is_space(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}
fn is_delimiter(b: u8) -> bool {
    matches!(
        b,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

/// Next token range. Strings, comments and dictionaries are skipped as opaque tokens.
fn token(data: &[u8], mut i: usize) -> Option<Range<usize>> {
    loop {
        while i < data.len() && is_space(data[i]) {
            i += 1;
        }
        if data.get(i) != Some(&b'%') {
            break;
        }
        while i < data.len() && !matches!(data[i], b'\n' | b'\r') {
            i += 1;
        }
    }
    let start = i;
    match *data.get(i)? {
        b'(' => {
            let mut depth = 0;
            while i < data.len() {
                match data[i] {
                    b'\\' => i += 1,
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(start..i + 1);
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            Some(start..data.len())
        }
        b'<' if data.get(i + 1) != Some(&b'<') => {
            while i < data.len() && data[i] != b'>' {
                i += 1;
            }
            Some(start..(i + 1).min(data.len()))
        }
        b'/' => {
            i += 1;
            while i < data.len() && !is_space(data[i]) && !is_delimiter(data[i]) {
                i += 1;
            }
            Some(start..i)
        }
        b if is_delimiter(b) => Some(start..i + 1),
        _ => {
            while i < data.len() && !is_space(data[i]) && !is_delimiter(data[i]) {
                i += 1;
            }
            Some(start..i)
        }
    }
}

/// End of an inline image: `EI` surrounded by whitespace after the `ID` operator.
fn skip_inline_image(data: &[u8], from: usize) -> usize {
    let mut i = from;
    while i + 2 < data.len() {
        if is_space(data[i])
            && &data[i + 1..i + 3] == b"EI"
            && data.get(i + 3).is_none_or(|b| is_space(*b))
        {
            return i + 3;
        }
        i += 1;
    }
    data.len()
}

pub fn filled_rects(data: &[u8]) -> Vec<FilledRect> {
    let identity = Matrix::new(1., 0., 0., 1., 0., 0.);
    let (mut ctm, mut stack) = (identity, Vec::new());
    let mut numbers: Vec<(f32, usize)> = Vec::new();
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(range) = token(data, at) {
        at = range.end;
        let word = &data[range.clone()];
        if let Some(n) = std::str::from_utf8(word).ok().and_then(|s| {
            s.bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'.' | b'-' | b'+'))
                .then(|| s.parse::<f32>().ok())?
        }) {
            numbers.push((n, range.start));
            continue;
        }
        let args = |n: usize| -> Option<&[(f32, usize)]> {
            numbers.len().checked_sub(n).map(|from| &numbers[from..])
        };
        match word {
            b"q" => stack.push(ctm.clone()),
            b"Q" => ctm = stack.pop().unwrap_or(ctm),
            b"cm" => {
                if let Some([a, b, c, d, e, f]) = args(6) {
                    ctm = concat(&Matrix::new(a.0, b.0, c.0, d.0, e.0, f.0), &ctm);
                }
            }
            b"ID" => at = skip_inline_image(data, at),
            b"re" => {
                if let (Some([x, y, w, h]), Some(next)) = (args(4), token(data, at)) {
                    let paint = &data[next.clone()];
                    if matches!(paint, b"f" | b"F" | b"f*" | b"B" | b"B*") {
                        found.push(FilledRect {
                            span: x.1..next.end,
                            paint: paint.to_vec(),
                            rect: Rect::new(
                                x.0.min(x.0 + w.0),
                                y.0.min(y.0 + h.0),
                                x.0.max(x.0 + w.0),
                                y.0.max(y.0 + h.0),
                            ),
                            ctm: ctm.clone(),
                        });
                    }
                }
            }
            _ => {}
        }
        numbers.clear();
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_only_directly_painted_rectangles() {
        let data = b"q 2 0 0 2 10 10 cm 1 0 0 rg 5 6 -3 4 re f Q \
            (1 2 3 4 re f) Tj % 1 2 3 4 re f\n1 1 2 2 re W n BI /W 1 ID 9 9 9 9 re f EI 0 0 1 1 re B*";
        let found = filled_rects(data);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].rect, Rect::new(2., 6., 5., 10.));
        assert_eq!(
            found[0].rect.transform(&found[0].ctm),
            Rect::new(14., 22., 20., 30.)
        );
        assert_eq!(&data[found[0].span.clone()], b"5 6 -3 4 re f");
        assert_eq!(found[1].paint, b"B*");
    }
}
