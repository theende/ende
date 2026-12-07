// Copyright 2018-2026 the Deno authors. MIT license.

use deno_error::JsErrorBox;
use ende_core::error::AnyError;
use imara_diff::Algorithm;
use imara_diff::Diff;
use imara_diff::InternedInput;
use text_size::TextRange;
use text_size::TextSize;
use tower_lsp::jsonrpc;
use tower_lsp::lsp_types as lsp;
use tower_lsp::lsp_types::TextEdit;

use crate::util::text_encoding::Utf16Map;

#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub struct LineIndex {
  inner: Utf16Map,
}

impl LineIndex {
  pub fn new(text: &str) -> LineIndex {
    LineIndex {
      inner: Utf16Map::new(text),
    }
  }

  /// Convert a u16 based range to a u8 TextRange over `text`, which must be
  /// the text this index was built from.
  ///
  /// Per the LSP spec, a line past the end of the document and a character
  /// past the end of a line are clamped to the document end and the line end
  /// respectively. A character inside a surrogate pair is moved back to the
  /// start of the pair. A range whose end is before its start is an error.
  pub fn get_text_range(
    &self,
    text: &str,
    range: lsp::Range,
  ) -> Result<TextRange, AnyError> {
    let start = self.clamped_offset(text, range.start);
    let end = self.clamped_offset(text, range.end);
    if end < start {
      return Err(
        JsErrorBox::new(
          "InvalidData",
          format!(
            "The range {}:{}-{}:{} ends before it starts.",
            range.start.line,
            range.start.character,
            range.end.line,
            range.end.character
          ),
        )
        .into(),
      );
    }
    Ok(TextRange::new(
      TextSize::from(start as u32),
      TextSize::from(end as u32),
    ))
  }

  /// Returns a u8 offset into `text` for `position` that is always on a char
  /// boundary and never past the end of the position's line.
  fn clamped_offset(&self, text: &str, position: lsp::Position) -> usize {
    if position.line as usize >= self.lines_count() {
      return text.len();
    }
    let line_start = match self.offset(lsp::Position::new(position.line, 0)) {
      Ok(offset) => usize::from(offset).min(text.len()),
      Err(_) => return text.len(),
    };
    let line_end = match text[line_start..].find('\n') {
      Some(i) => {
        let end = line_start + i;
        if text[..end].ends_with('\r') {
          end - 1
        } else {
          end
        }
      }
      None => text.len(),
    };
    // Past the end of the line; also avoids overflow for huge columns.
    let mut offset = if position.character
      >= u32::from(self.line_length_utf16(position.line))
    {
      line_end
    } else {
      match self.offset(position) {
        Ok(offset) => usize::from(offset).min(line_end),
        Err(_) => line_end,
      }
    };
    while !text.is_char_boundary(offset) {
      offset -= 1;
    }
    offset
  }

  /// The number of lines, counting the empty one after a trailing newline.
  pub fn lines_count(&self) -> usize {
    self.inner.utf8_offsets_len() - 1
  }

  /// Return a u8 offset based on a u16 position.
  pub fn offset(&self, position: lsp::Position) -> Result<TextSize, AnyError> {
    self.inner.offset(position.line, position.character)
  }

  /// Convert an lsp Position into a tsc/TypeScript "position", which is really
  /// an u16 byte offset from the start of the string represented as an u32.
  pub fn offset_tsc(&self, position: lsp::Position) -> jsonrpc::Result<u32> {
    self
      .inner
      .offset_utf16(position.line, position.character)
      .map(|ts| ts.into())
      .map_err(|err| jsonrpc::Error::invalid_params(err.to_string()))
  }

  /// Returns a u16 position based on a u16 offset, which TypeScript offsets are
  /// returned as u16.
  pub fn position_utf16(&self, offset: TextSize) -> lsp::Position {
    let lc = self.inner.position_utf16(offset);
    lsp::Position {
      line: lc.line_index as u32,
      character: lc.column_index as u32,
    }
  }

  pub fn line_length_utf16(&self, line: u32) -> TextSize {
    self.inner.line_length_utf16(line)
  }

  pub fn text_content_length_utf16(&self) -> TextSize {
    self.inner.text_content_length_utf16()
  }
}

/// Compare two strings and return a vector of text edit records which are
/// supported by the Language Server Protocol.
pub fn get_edits(a: &str, b: &str, line_index: &LineIndex) -> Vec<TextEdit> {
  if a == b {
    return vec![];
  }
  // Heuristic to detect things like large JSON or minified files. Diffing is
  // expensive on very large inputs.
  let b_lines = b.chars().filter(|c| *c == '\n').count();
  if b_lines > 10000 || b_lines > line_index.inner.utf8_offsets_len() * 3 {
    return vec![TextEdit {
      range: lsp::Range {
        start: lsp::Position::new(0, 0),
        end: line_index.position_utf16(TextSize::from(a.len() as u32)),
      },
      new_text: b.to_string(),
    }];
  }

  let input = InternedInput::new(a, b);
  let mut diff = Diff::compute(Algorithm::Histogram, &input);
  diff.postprocess_lines(&input);

  // Build a mapping from line index to utf16 offset for the original text.
  // Line i starts at a_line_offsets[i] (in utf16 units).
  let a_line_offsets: Vec<u32> = {
    let mut offsets = vec![0u32];
    let mut pos = 0u32;
    for line_token in input.before.iter() {
      let line_str = input.interner[*line_token];
      pos += line_str.encode_utf16().count() as u32;
      offsets.push(pos);
    }
    offsets
  };

  let mut text_edits = Vec::<TextEdit>::new();

  for hunk in diff.hunks() {
    let del_start_line = hunk.before.start as usize;
    let del_end_line = hunk.before.end as usize;

    // Range in the original document being replaced
    let start_offset = TextSize::from(a_line_offsets[del_start_line]);
    let end_offset = TextSize::from(a_line_offsets[del_end_line]);
    let start = line_index.position_utf16(start_offset);
    let end = line_index.position_utf16(end_offset);
    let range = lsp::Range { start, end };

    // Build the replacement text from the "after" lines
    let mut new_text = String::new();
    for ins_idx in hunk.after.start..hunk.after.end {
      new_text.push_str(input.interner[input.after[ins_idx as usize]]);
    }

    text_edits.push(TextEdit { range, new_text });
  }

  text_edits
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn test_get_edits() {
    let a = "abcdefg";
    let b = "a\nb\nchije\nfg\n";
    let actual = get_edits(a, b, &LineIndex::new(a));
    // Line-level diff replaces the entire single-line input
    assert_eq!(
      actual,
      vec![TextEdit {
        range: lsp::Range {
          start: lsp::Position {
            line: 0,
            character: 0
          },
          end: lsp::Position {
            line: 0,
            character: 7
          }
        },
        new_text: "a\nb\nchije\nfg\n".to_string()
      }]
    );
  }

  #[test]
  fn test_get_edits_mbc() {
    let a = "const bar = \"👍🇺🇸😃\";\nconsole.log('hello deno')\n";
    let b = "const bar = \"👍🇺🇸😃\";\nconsole.log(\"hello deno\");\n";
    let actual = get_edits(a, b, &LineIndex::new(a));
    // Line-level diff replaces only the changed line
    assert_eq!(
      actual,
      vec![TextEdit {
        range: lsp::Range {
          start: lsp::Position {
            line: 1,
            character: 0
          },
          end: lsp::Position {
            line: 2,
            character: 0
          }
        },
        new_text: "console.log(\"hello deno\");\n".to_string()
      }]
    )
  }

  #[test]
  fn test_get_edits_no_changes() {
    let a = "hello world\n";
    let actual = get_edits(a, a, &LineIndex::new(a));
    assert_eq!(actual, vec![]);
  }

  #[test]
  fn test_get_edits_insert_line() {
    let a = "line1\nline3\n";
    let b = "line1\nline2\nline3\n";
    let actual = get_edits(a, b, &LineIndex::new(a));
    assert_eq!(
      actual,
      vec![TextEdit {
        range: lsp::Range {
          start: lsp::Position {
            line: 1,
            character: 0
          },
          end: lsp::Position {
            line: 1,
            character: 0
          }
        },
        new_text: "line2\n".to_string()
      }]
    );
  }

  fn range(sl: u32, sc: u32, el: u32, ec: u32) -> lsp::Range {
    lsp::Range::new(lsp::Position::new(sl, sc), lsp::Position::new(el, ec))
  }

  fn byte_range(text: &str, r: lsp::Range) -> Option<(usize, usize)> {
    let r = LineIndex::new(text).get_text_range(text, r).ok()?;
    Some((usize::from(r.start()), usize::from(r.end())))
  }

  #[test]
  fn test_get_text_range_end_before_start_is_error() {
    assert!(byte_range("abc\ndef\n", range(1, 2, 0, 1)).is_none());
    assert!(byte_range("abc\ndef\n", range(0, 2, 0, 1)).is_none());
  }

  #[test]
  fn test_get_text_range_clamps_column_to_line_end() {
    assert_eq!(byte_range("abc\ndef\n", range(0, 1, 0, 99)), Some((1, 3)));
    assert_eq!(byte_range("abc\r\ndef\n", range(0, 1, 0, 99)), Some((1, 3)));
    // a start column past the line end must not run into the next line
    assert_eq!(byte_range("abc\ndef", range(0, 99, 1, 1)), Some((3, 5)));
  }

  #[test]
  fn test_get_text_range_clamps_line_to_document_end() {
    assert_eq!(byte_range("abc\ndef", range(0, 1, 50, 0)), Some((1, 7)));
  }

  #[test]
  fn test_get_text_range_surrogate_pair_midpoint() {
    // U+1F600 is two UTF-16 units and four UTF-8 bytes.
    assert_eq!(byte_range("a\u{1F600}b", range(0, 2, 0, 2)), Some((1, 1)));
    assert_eq!(byte_range("a\u{1F600}b", range(0, 1, 0, 3)), Some((1, 5)));
  }

  #[test]
  fn test_get_text_range_huge_columns_do_not_overflow() {
    let text = "abc\ndef";
    assert_eq!(
      byte_range(text, range(0, u32::MAX, 1, u32::MAX)),
      Some((3, 7))
    );
    assert_eq!(
      byte_range("a\u{1F600}b", range(0, 1, 0, u32::MAX - 1)),
      Some((1, 6))
    );
    assert_eq!(
      byte_range(text, range(u32::MAX, 0, u32::MAX, 0)),
      Some((7, 7))
    );
  }

  #[test]
  fn test_offset_tsc_huge_column_is_error() {
    let index = LineIndex::new("abc\ndef");
    assert!(index.offset_tsc(lsp::Position::new(1, u32::MAX)).is_err());
    assert!(index.offset(lsp::Position::new(1, u32::MAX)).is_err());
  }
}
