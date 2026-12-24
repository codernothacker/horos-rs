//! Finds the fields in the paragraphs of a document.

use std::ops::Range;

use crate::xml::{Name, Piece, TEXT};

/// Longer ones are quotations and no fields.
const MAX_FIELD: usize = 200;

/// A field, with the text around its name.
#[derive(Debug, PartialEq)]
pub(crate) struct Found {
    /// Between `«` and `»`.
    pub name: String,
    /// The bytes of it in each piece, in order.
    pub parts: Vec<(usize, Range<usize>)>,
    /// The paragraph: the pieces from its start to after its end.
    pub paragraph: Range<usize>,
}

struct Paragraph {
    start: usize,
    /// How many elements are open in it.
    open: usize,
    text: Vec<(char, usize, Range<usize>)>,
}

fn is_paragraph(name: &Name) -> bool {
    name.is(TEXT, "p") || name.is(TEXT, "h")
}

/// All fields. An editor may have cut one into several pieces, with elements between them.
/// Those in a paragraph within a paragraph, such as in a text box, come before the others.
pub(crate) fn find(pieces: &[Piece]) -> Vec<Found> {
    let mut out = Vec::new();
    let mut stack: Vec<Paragraph> = Vec::new();
    for (i, piece) in pieces.iter().enumerate() {
        match piece {
            Piece::Open { name, .. } if is_paragraph(name) => stack.push(Paragraph {
                start: i,
                open: 1,
                text: Vec::new(),
            }),
            Piece::Open { name, .. } => {
                let Some(paragraph) = stack.last_mut() else {
                    continue;
                };
                paragraph.open += 1;
                if name.is(TEXT, "s") {
                    paragraph.text.push((' ', i, 0..0));
                } else if name.is(TEXT, "tab") || name.is(TEXT, "line-break") {
                    paragraph.text.push(('\n', i, 0..0));
                }
            }
            Piece::Close { .. } => {
                let Some(paragraph) = stack.last_mut() else {
                    continue;
                };
                paragraph.open -= 1;
                if paragraph.open == 0
                    && let Some(done) = stack.pop()
                {
                    in_paragraph(&done, i + 1, &mut out);
                }
            }
            Piece::Text(text) => {
                if let Some(paragraph) = stack.last_mut() {
                    let chars = text.char_indices();
                    let chars = chars.map(|(at, c)| (c, i, at..at + c.len_utf8()));
                    paragraph.text.extend(chars);
                }
            }
            Piece::Made(_) => {}
        }
    }
    out
}

fn in_paragraph(paragraph: &Paragraph, end: usize, out: &mut Vec<Found>) {
    let text = &paragraph.text;
    let mut start = None;
    for (at, (c, _, _)) in text.iter().enumerate() {
        match c {
            '«' => start = Some(at),
            // A field is in one line, but the source of the file may be wrapped.
            '\n' if text[at].2.is_empty() => start = None,
            '»' => {
                let Some(start) = start.take().filter(|s| at - s <= MAX_FIELD) else {
                    continue;
                };
                let name: String = text[start + 1..at].iter().map(|c| c.0).collect();
                let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
                if name.is_empty() {
                    continue;
                }
                let mut parts: Vec<(usize, Range<usize>)> = Vec::new();
                for (_, piece, bytes) in &text[start..=at] {
                    match parts.last_mut() {
                        Some((last, range)) if last == piece => range.end = bytes.end,
                        _ => parts.push((*piece, bytes.clone())),
                    }
                }
                out.push(Found {
                    name,
                    parts,
                    paragraph: paragraph.start..end,
                });
            }
            _ => {}
        }
    }
}
