//! Line-level diffs between two versions of a text.
//!
//! The file bridge imports external edits line by line: a character-level diff
//! of two rewrites of one sentence interleaves their letters, a line diff
//! keeps both sentences whole.

use serde::{Deserialize, Serialize};
use similar::{capture_diff_slices, Algorithm, DiffOp};

/// Replace `delete_lines` lines of the old text, starting at `start_line`,
/// with the `insert` lines.
///
/// Lines are counted from 0 in the **old** text. A line includes its
/// trailing `\n`, so each string in `insert` ends with `\n` except possibly
/// the last line of the text. Concatenating them gives the text to insert.
///
/// Edits come sorted by `start_line` and never overlap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineEdit {
    pub start_line: usize,
    pub delete_lines: usize,
    pub insert: Vec<String>,
}

/// The same change as a [`LineEdit`], in character offsets.
///
/// `pos` and `delete` are offsets into the **old** text, in the unit that was
/// asked for. Edits are sorted by `pos`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextEdit {
    pub pos: usize,
    pub delete: usize,
    pub insert: String,
}

/// How [`text_edits`] counts offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OffsetUnit {
    /// UTF-8 bytes, for Rust `String` indexing.
    Utf8,
    /// Unicode scalar values (Rust `char`s). Loro's Rust `LoroText::splice`
    /// and `insert`/`delete` use this unit.
    Chars,
    /// UTF-16 code units. JavaScript strings and `loro-crdt`'s JS `LoroText`
    /// use this unit.
    Utf16,
}

impl OffsetUnit {
    fn len(self, s: &str) -> usize {
        match self {
            OffsetUnit::Utf8 => s.len(),
            OffsetUnit::Chars => s.chars().count(),
            OffsetUnit::Utf16 => s.encode_utf16().count(),
        }
    }
}

/// Split text into lines, each keeping its `\n`. The last line may lack one.
pub fn split_lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// Line edits that turn `old` into `new`, using the patience diff.
///
/// To apply them to a text CRDT, go through the edits in reverse order (last
/// first), so earlier positions stay valid. For each one, find the offset of
/// `start_line` in the current text, delete the characters of `delete_lines`
/// lines, and insert the joined `insert` lines there. [`text_edits`] does the
/// offset arithmetic for you.
pub fn line_diff(old: &str, new: &str) -> Vec<LineEdit> {
    let a = split_lines(old);
    let b = split_lines(new);
    let mut edits: Vec<LineEdit> = Vec::new();
    for op in capture_diff_slices(Algorithm::Patience, &a, &b) {
        let (old_index, old_len, new_index, new_len) = match op {
            DiffOp::Equal { .. } => continue,
            DiffOp::Delete {
                old_index,
                old_len,
                new_index,
            } => (old_index, old_len, new_index, 0),
            DiffOp::Insert {
                old_index,
                new_index,
                new_len,
            } => (old_index, 0, new_index, new_len),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => (old_index, old_len, new_index, new_len),
        };
        let insert = b[new_index..new_index + new_len]
            .iter()
            .map(|s| s.to_string());
        // Merge with the previous edit when they touch (a delete followed by an insert).
        match edits.last_mut() {
            Some(last) if last.start_line + last.delete_lines == old_index => {
                last.delete_lines += old_len;
                last.insert.extend(insert);
            }
            _ => edits.push(LineEdit {
                start_line: old_index,
                delete_lines: old_len,
                insert: insert.collect(),
            }),
        }
    }
    edits
}

/// Apply edits from [`line_diff`] to `old`. Mainly for tests and for hosts
/// that want the resulting string.
///
/// Edits that point past the end of `old` are clamped.
pub fn apply_line_diff(old: &str, edits: &[LineEdit]) -> String {
    let lines = split_lines(old);
    let mut out = String::with_capacity(old.len());
    let mut next = 0;
    for edit in edits {
        let start = edit.start_line.clamp(next, lines.len());
        for line in &lines[next..start] {
            out.push_str(line);
        }
        for line in &edit.insert {
            out.push_str(line);
        }
        next = (start + edit.delete_lines).min(lines.len());
    }
    for line in &lines[next..] {
        out.push_str(line);
    }
    out
}

/// Line edits from [`line_diff`] as offset edits, in the given unit.
///
/// Positions refer to `old`. Apply them last to first, or keep a running
/// shift if you apply them first to last.
pub fn text_edits(old: &str, new: &str, unit: OffsetUnit) -> Vec<TextEdit> {
    let lines = split_lines(old);
    let mut edits = Vec::new();
    let mut line = 0;
    let mut pos = 0;
    for edit in line_diff(old, new) {
        while line < edit.start_line {
            pos += unit.len(lines[line]);
            line += 1;
        }
        let delete = lines[line..line + edit.delete_lines]
            .iter()
            .map(|l| unit.len(l))
            .sum();
        edits.push(TextEdit {
            pos,
            delete,
            insert: edit.insert.concat(),
        });
    }
    edits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply_text(old: &str, edits: &[TextEdit]) -> String {
        let mut s = old.to_string();
        for e in edits.iter().rev() {
            s.replace_range(e.pos..e.pos + e.delete, &e.insert);
        }
        s
    }

    #[test]
    fn identical_texts_give_no_edits() {
        assert!(line_diff("a\nb\n", "a\nb\n").is_empty());
        assert!(line_diff("", "").is_empty());
    }

    #[test]
    fn replace_one_line() {
        let edits = line_diff("a\nb\nc\n", "a\nB\nc\n");
        assert_eq!(
            edits,
            vec![LineEdit {
                start_line: 1,
                delete_lines: 1,
                insert: vec!["B\n".into()]
            }]
        );
        assert_eq!(apply_line_diff("a\nb\nc\n", &edits), "a\nB\nc\n");
    }

    #[test]
    fn insert_and_delete() {
        let old = "one\ntwo\nthree\n";
        let new = "zero\none\nthree\nfour\n";
        let edits = line_diff(old, new);
        assert_eq!(
            edits,
            vec![
                LineEdit {
                    start_line: 0,
                    delete_lines: 0,
                    insert: vec!["zero\n".into()]
                },
                LineEdit {
                    start_line: 1,
                    delete_lines: 1,
                    insert: vec![]
                },
                LineEdit {
                    start_line: 3,
                    delete_lines: 0,
                    insert: vec!["four\n".into()]
                },
            ]
        );
        assert_eq!(apply_line_diff(old, &edits), new);
    }

    #[test]
    fn missing_final_newline_is_a_change() {
        let edits = line_diff("a\nb", "a\nb\n");
        assert_eq!(
            edits,
            vec![LineEdit {
                start_line: 1,
                delete_lines: 1,
                insert: vec!["b\n".into()]
            }]
        );
        assert_eq!(apply_line_diff("a\nb", &edits), "a\nb\n");
    }

    #[test]
    fn from_and_to_empty() {
        assert_eq!(apply_line_diff("", &line_diff("", "x\ny")), "x\ny");
        assert_eq!(apply_line_diff("x\ny", &line_diff("x\ny", "")), "");
    }

    #[test]
    fn two_rewrites_stay_whole_lines() {
        // From the spike: a character diff produced "mid-recorcrashed while I wasng".
        let base = "## Research\n\nNotion died during filming today.\n";
        let mine = "## Research\n\nNotion went down mid-recording, twice.\n";
        let edits = line_diff(base, mine);
        assert_eq!(edits.len(), 1);
        assert_eq!(
            edits[0].insert,
            vec!["Notion went down mid-recording, twice.\n".to_string()]
        );
    }

    #[test]
    fn text_edits_in_each_unit() {
        let old = "æ😀\nb\nc\n";
        let new = "æ😀\nB\nc\nd\n";
        let utf8 = text_edits(old, new, OffsetUnit::Utf8);
        assert_eq!(
            utf8[0],
            TextEdit {
                pos: 7,
                delete: 2,
                insert: "B\n".into()
            }
        );
        assert_eq!(apply_text(old, &utf8), new);
        let chars = text_edits(old, new, OffsetUnit::Chars);
        assert_eq!(chars[0].pos, 3);
        let utf16 = text_edits(old, new, OffsetUnit::Utf16);
        assert_eq!(utf16[0].pos, 4);
        assert_eq!(
            utf16[1],
            TextEdit {
                pos: 8,
                delete: 0,
                insert: "d\n".into()
            }
        );
    }
}
