//! Structured Diff document model, unified diff parsing, `imara-diff` computation,
//! Side-by-Side alignment, and binary / large-file guards.

use std::ops::Range;

use imara_diff::{Algorithm, Diff, InternedInput};
use serde::{Deserialize, Serialize};

pub const DEFAULT_MAX_DIFF_FILE_BYTES: usize = 2 * 1024 * 1024;
const BINARY_SNIFF_LEN: usize = 8000;
const CONTEXT_LINES: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffTarget {
    Commit(String),
    Uncommitted,
    Compare { from: String, to: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffLineKind {
    Context,
    Added,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub old_lineno: Option<u32>,
    pub new_lineno: Option<u32>,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffHunk {
    pub header: String,
    pub lines: Vec<DiffLine>,
    pub split_rows: Vec<SplitDiffRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffCell {
    pub kind: DiffLineKind,
    pub lineno: u32,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SplitDiffRow {
    pub left: Option<DiffCell>,
    pub right: Option<DiffCell>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffDocument {
    Text {
        path: String,
        hunks: Vec<DiffHunk>,
        total_additions: usize,
        total_deletions: usize,
    },
    Binary {
        path: String,
        size_bytes: Option<u64>,
    },
    TooLarge {
        path: String,
        size_bytes: u64,
        limit_bytes: usize,
    },
}

pub fn is_binary_bytes(bytes: &[u8]) -> bool {
    let check_len = bytes.len().min(BINARY_SNIFF_LEN);
    bytes[..check_len].contains(&0)
}

/// Decodes raw file bytes into a UTF-8 `String`, returning `None` if the bytes appear
/// to be binary.
///
/// Decoding order:
/// 1. **UTF-16LE (`FF FE`) / UTF-16BE (`FE FF`) BOM** — checked before NUL-byte sniffing
///    because UTF-16 text legitimately contains NUL bytes. Requires even byte length,
///    error-free decoding via `encoding_rs`, and no embedded NUL code points (which also
///    rejects UTF-32LE `FF FE 00 00` and corrupt binary data).
/// 2. **Binary guard** — returns `None` if a NUL byte occurs within the first 8,000 bytes
///    ([`is_binary_bytes`]).
/// 3. **UTF-8 fast path** — returns immediately when `bytes` is valid UTF-8.
/// 4. **Legacy text fallback** — when invalid UTF-8 with no NUL bytes:
///    - Tries `GB18030` (strict superset of GBK/GB2312) and uses it if error-free.
///    - Otherwise decodes losslessly via `WINDOWS_1252` (Latin-1 / Western European).
pub fn decode_text_bytes(bytes: &[u8]) -> Option<String> {
    if bytes.starts_with(&[0xFF, 0xFE]) && bytes.len().is_multiple_of(2) {
        let (decoded, had_errors) =
            encoding_rs::UTF_16LE.decode_without_bom_handling(&bytes[2..]);
        if !had_errors && !decoded.contains('\0') {
            return Some(decoded.into_owned());
        }
    } else if bytes.starts_with(&[0xFE, 0xFF]) && bytes.len().is_multiple_of(2) {
        let (decoded, had_errors) =
            encoding_rs::UTF_16BE.decode_without_bom_handling(&bytes[2..]);
        if !had_errors && !decoded.contains('\0') {
            return Some(decoded.into_owned());
        }
    }

    if is_binary_bytes(bytes) {
        return None;
    }

    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return Some(utf8.to_string());
    }

    let (gb_decoded, gb_errors) = encoding_rs::GB18030.decode_without_bom_handling(bytes);
    if !gb_errors {
        return Some(gb_decoded.into_owned());
    }

    let (win_decoded, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes);
    Some(win_decoded.into_owned())
}

/// Computes a structured `DiffDocument` from raw old/new file bytes, enforcing
/// size and binary safety guards before diffing.
pub fn diff_bytes_structured(
    path: &str,
    old_bytes: Option<&[u8]>,
    new_bytes: Option<&[u8]>,
    max_bytes: usize,
) -> DiffDocument {
    let old_len = old_bytes.map_or(0, <[u8]>::len);
    let new_len = new_bytes.map_or(0, <[u8]>::len);
    let largest = old_len.max(new_len);
    if largest > max_bytes {
        return DiffDocument::TooLarge {
            path: path.to_string(),
            size_bytes: largest as u64,
            limit_bytes: max_bytes,
        };
    }

    let old_text = match old_bytes {
        Some(b) => match decode_text_bytes(b) {
            Some(s) => s,
            None => {
                return DiffDocument::Binary {
                    path: path.to_string(),
                    size_bytes: Some(largest as u64),
                };
            }
        },
        None => String::new(),
    };
    let new_text = match new_bytes {
        Some(b) => match decode_text_bytes(b) {
            Some(s) => s,
            None => {
                return DiffDocument::Binary {
                    path: path.to_string(),
                    size_bytes: Some(largest as u64),
                };
            }
        },
        None => String::new(),
    };

    compute_text_diff(path, &old_text, &new_text)
}

/// Computes a structured diff with unified hunks and aligned split rows using `imara-diff`.
pub fn compute_text_diff(path: &str, old_text: &str, new_text: &str) -> DiffDocument {
    let input = InternedInput::new(old_text, new_text);
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_lines(&input);

    let old_lines: Vec<&str> = old_text.lines().collect();
    let new_lines: Vec<&str> = new_text.lines().collect();

    let mut change_blocks: Vec<(Range<u32>, Range<u32>)> = Vec::new();
    for hunk in diff.hunks() {
        change_blocks.push((hunk.before.clone(), hunk.after.clone()));
    }

    if change_blocks.is_empty() {
        return DiffDocument::Text {
            path: path.to_string(),
            hunks: Vec::new(),
            total_additions: 0,
            total_deletions: 0,
        };
    }

    // Group nearby change blocks within 2 * CONTEXT_LINES into unified hunks.
    let mut grouped: Vec<Vec<(Range<u32>, Range<u32>)>> = Vec::new();
    for block in change_blocks {
        if let Some(last_group) = grouped.last_mut() {
            let prev = last_group.last().unwrap();
            let gap_before = block.0.start.saturating_sub(prev.0.end) as usize;
            let gap_after = block.1.start.saturating_sub(prev.1.end) as usize;
            if gap_before <= CONTEXT_LINES * 2 && gap_after <= CONTEXT_LINES * 2 {
                last_group.push(block);
                continue;
            }
        }
        grouped.push(vec![block]);
    }

    let mut hunks = Vec::with_capacity(grouped.len());
    let mut total_additions = 0usize;
    let mut total_deletions = 0usize;

    for group in grouped {
        let first = group.first().unwrap();
        let last = group.last().unwrap();

        let old_start = first.0.start.saturating_sub(CONTEXT_LINES as u32);
        let old_end = (last.0.end + CONTEXT_LINES as u32).min(old_lines.len() as u32);
        let new_start = first.1.start.saturating_sub(CONTEXT_LINES as u32);
        let new_end = (last.1.end + CONTEXT_LINES as u32).min(new_lines.len() as u32);

        let old_count = old_end.saturating_sub(old_start);
        let new_count = new_end.saturating_sub(new_start);
        let header = format!(
            "@@ -{},{} +{},{} @@",
            if old_count == 0 { old_start } else { old_start + 1 },
            old_count,
            if new_count == 0 { new_start } else { new_start + 1 },
            new_count
        );

        let mut lines = Vec::new();
        let mut cur_old = old_start;
        let mut cur_new = new_start;

        for (before, after) in group {
            while cur_old < before.start && cur_new < after.start {
                let text = old_lines
                    .get(cur_old as usize)
                    .copied()
                    .unwrap_or_default()
                    .to_string();
                lines.push(DiffLine {
                    kind: DiffLineKind::Context,
                    old_lineno: Some(cur_old + 1),
                    new_lineno: Some(cur_new + 1),
                    content: text,
                });
                cur_old += 1;
                cur_new += 1;
            }

            for idx in before.start..before.end {
                let text = old_lines
                    .get(idx as usize)
                    .copied()
                    .unwrap_or_default()
                    .to_string();
                lines.push(DiffLine {
                    kind: DiffLineKind::Deleted,
                    old_lineno: Some(idx + 1),
                    new_lineno: None,
                    content: text,
                });
                total_deletions += 1;
            }
            cur_old = before.end;

            for idx in after.start..after.end {
                let text = new_lines
                    .get(idx as usize)
                    .copied()
                    .unwrap_or_default()
                    .to_string();
                lines.push(DiffLine {
                    kind: DiffLineKind::Added,
                    old_lineno: None,
                    new_lineno: Some(idx + 1),
                    content: text,
                });
                total_additions += 1;
            }
            cur_new = after.end;
        }

        while cur_old < old_end && cur_new < new_end {
            let text = old_lines
                .get(cur_old as usize)
                .copied()
                .unwrap_or_default()
                .to_string();
            lines.push(DiffLine {
                kind: DiffLineKind::Context,
                old_lineno: Some(cur_old + 1),
                new_lineno: Some(cur_new + 1),
                content: text,
            });
            cur_old += 1;
            cur_new += 1;
        }

        let split_rows = build_split_rows(&lines);
        hunks.push(DiffHunk {
            header,
            lines,
            split_rows,
        });
    }

    DiffDocument::Text {
        path: path.to_string(),
        hunks,
        total_additions,
        total_deletions,
    }
}

/// Parses a standard unified diff string (e.g. from `git_graph_core::Engine::file_diff`)
/// into a structured `DiffDocument` with pre-aligned Side-by-Side rows.
pub fn parse_unified_diff(path: &str, unified: &str) -> DiffDocument {
    if unified.starts_with("Binary files ") || unified.contains("\nBinary files ") {
        return DiffDocument::Binary {
            path: path.to_string(),
            size_bytes: None,
        };
    }

    let mut hunks = Vec::new();
    let mut current_header: Option<String> = None;
    let mut current_lines: Vec<DiffLine> = Vec::new();
    let mut old_ln: u32 = 0;
    let mut new_ln: u32 = 0;
    let mut total_additions = 0usize;
    let mut total_deletions = 0usize;

    let flush = |header: &mut Option<String>,
                 lines: &mut Vec<DiffLine>,
                 out: &mut Vec<DiffHunk>| {
        if let Some(h) = header.take() {
            let taken = std::mem::take(lines);
            let split_rows = build_split_rows(&taken);
            out.push(DiffHunk {
                header: h,
                lines: taken,
                split_rows,
            });
        }
    };

    for line in unified.lines() {
        if line.starts_with("@@ ") {
            flush(&mut current_header, &mut current_lines, &mut hunks);
            if let Some((o, n)) = parse_hunk_header_starts(line) {
                old_ln = o;
                new_ln = n;
            }
            current_header = Some(line.to_string());
            continue;
        }

        if current_header.is_none() {
            continue;
        }

        if let Some(rest) = line.strip_prefix('+') {
            current_lines.push(DiffLine {
                kind: DiffLineKind::Added,
                old_lineno: None,
                new_lineno: Some(new_ln),
                content: rest.to_string(),
            });
            new_ln += 1;
            total_additions += 1;
        } else if let Some(rest) = line.strip_prefix('-') {
            current_lines.push(DiffLine {
                kind: DiffLineKind::Deleted,
                old_lineno: Some(old_ln),
                new_lineno: None,
                content: rest.to_string(),
            });
            old_ln += 1;
            total_deletions += 1;
        } else if let Some(rest) = line.strip_prefix(' ') {
            current_lines.push(DiffLine {
                kind: DiffLineKind::Context,
                old_lineno: Some(old_ln),
                new_lineno: Some(new_ln),
                content: rest.to_string(),
            });
            old_ln += 1;
            new_ln += 1;
        } else if line.starts_with("\\ No newline") {
            // Skip metadata marker
        }
    }

    flush(&mut current_header, &mut current_lines, &mut hunks);

    DiffDocument::Text {
        path: path.to_string(),
        hunks,
        total_additions,
        total_deletions,
    }
}

fn parse_hunk_header_starts(header: &str) -> Option<(u32, u32)> {
    // Format: "@@ -old_start[,old_len] +new_start[,new_len] @@..."
    let mut parts = header.split_whitespace();
    let _at = parts.next()?;
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let old_start: u32 = old_part.split(',').next()?.parse().ok()?;
    let new_start: u32 = new_part.split(',').next()?.parse().ok()?;
    Some((old_start, new_start))
}

/// Aligns consecutive `Deleted` and `Added` runs into paired Side-by-Side rows,
/// padding the shorter side with `None`.
pub fn build_split_rows(lines: &[DiffLine]) -> Vec<SplitDiffRow> {
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0;

    while i < lines.len() {
        match lines[i].kind {
            DiffLineKind::Context => {
                let l = &lines[i];
                out.push(SplitDiffRow {
                    left: Some(DiffCell {
                        kind: DiffLineKind::Context,
                        lineno: l.old_lineno.unwrap_or(0),
                        content: l.content.clone(),
                    }),
                    right: Some(DiffCell {
                        kind: DiffLineKind::Context,
                        lineno: l.new_lineno.unwrap_or(0),
                        content: l.content.clone(),
                    }),
                });
                i += 1;
            }
            DiffLineKind::Deleted | DiffLineKind::Added => {
                let mut dels = Vec::new();
                while i < lines.len() && lines[i].kind == DiffLineKind::Deleted {
                    dels.push(&lines[i]);
                    i += 1;
                }
                let mut adds = Vec::new();
                while i < lines.len() && lines[i].kind == DiffLineKind::Added {
                    adds.push(&lines[i]);
                    i += 1;
                }
                let pairs = dels.len().max(adds.len());
                for idx in 0..pairs {
                    let left = dels.get(idx).map(|d| DiffCell {
                        kind: DiffLineKind::Deleted,
                        lineno: d.old_lineno.unwrap_or(0),
                        content: d.content.clone(),
                    });
                    let right = adds.get(idx).map(|a| DiffCell {
                        kind: DiffLineKind::Added,
                        lineno: a.new_lineno.unwrap_or(0),
                        content: a.content.clone(),
                    });
                    out.push(SplitDiffRow { left, right });
                }
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_diff_alignment_and_binary_guard() {
        let old = "line1\nold_a\nold_b\nline4\n";
        let new = "line1\nnew_a\nnew_b\nnew_c\nline4\n";

        let doc = compute_text_diff("src/auth.rs", old, new);
        match doc {
            DiffDocument::Text {
                hunks,
                total_additions,
                total_deletions,
                ..
            } => {
                assert_eq!(total_deletions, 2);
                assert_eq!(total_additions, 3);
                assert_eq!(hunks.len(), 1);
                let split = &hunks[0].split_rows;
                // Context(1), Del+Add(1), Del+Add(2), None+Add(3), Context(4)
                assert_eq!(split.len(), 5);
                assert!(split[0].left.is_some() && split[0].right.is_some());
                assert_eq!(split[1].left.as_ref().unwrap().content, "old_a");
                assert_eq!(split[1].right.as_ref().unwrap().content, "new_a");
                assert_eq!(split[2].left.as_ref().unwrap().content, "old_b");
                assert_eq!(split[2].right.as_ref().unwrap().content, "new_b");
                assert!(split[3].left.is_none());
                assert_eq!(split[3].right.as_ref().unwrap().content, "new_c");
                assert_eq!(split[4].left.as_ref().unwrap().content, "line4");
            }
            other => panic!("expected text diff, got {other:?}"),
        }

        // Binary guard (contains NUL byte)
        let bin = diff_bytes_structured("image.png", Some(b"\x89PNG\0\x01"), Some(b"\x89PNG\0\x02"), 1024);
        assert!(matches!(bin, DiffDocument::Binary { .. }));

        // Large file guard (> limit)
        let huge = vec![b'a'; 1025];
        let large = diff_bytes_structured("huge.log", Some(&[]), Some(&huge), 1024);
        assert!(matches!(
            large,
            DiffDocument::TooLarge {
                size_bytes: 1025,
                limit_bytes: 1024,
                ..
            }
        ));
    }

    #[test]
    fn unified_diff_parser_preserves_line_numbers() {
        let patch = "\
--- a/foo.rs
+++ b/foo.rs
@@ -10,4 +10,5 @@ fn demo() {
 let a = 1;
-let b = 2;
+let b = 20;
+let c = 30;
 return a + b;
";
        let doc = parse_unified_diff("foo.rs", patch);
        match doc {
            DiffDocument::Text {
                hunks,
                total_additions,
                total_deletions,
                ..
            } => {
                assert_eq!(total_additions, 2);
                assert_eq!(total_deletions, 1);
                assert_eq!(hunks.len(), 1);
                assert_eq!(hunks[0].lines[0].old_lineno, Some(10));
                assert_eq!(hunks[0].lines[1].old_lineno, Some(11));
                assert_eq!(hunks[0].lines[2].new_lineno, Some(11));
                assert_eq!(hunks[0].lines[3].new_lineno, Some(12));
                assert_eq!(hunks[0].split_rows.len(), 4);
                assert!(hunks[0].split_rows[2].left.is_none());
                assert_eq!(hunks[0].split_rows[2].right.as_ref().unwrap().lineno, 12);
            }
            other => panic!("expected text diff, got {other:?}"),
        }
    }

    #[test]
    fn decode_text_bytes_handles_utf8_gbk_windows1252_utf16_and_binary() {
        // UTF-8 fast path
        assert_eq!(decode_text_bytes("hello 世界\n".as_bytes()).as_deref(), Some("hello 世界\n"));

        // GBK / GB18030 text
        let (gbk_old, _, _) = encoding_rs::GB18030.encode("第一行\n你好世界\n");
        let (gbk_new, _, _) = encoding_rs::GB18030.encode("第一行\n你好中国\n");
        assert_eq!(decode_text_bytes(&gbk_old).as_deref(), Some("第一行\n你好世界\n"));
        let gbk_diff = diff_bytes_structured("legacy_gbk.txt", Some(&gbk_old), Some(&gbk_new), 4096);
        match gbk_diff {
            DiffDocument::Text {
                hunks,
                total_additions,
                total_deletions,
                ..
            } => {
                assert_eq!(total_additions, 1);
                assert_eq!(total_deletions, 1);
                assert!(hunks[0].lines.iter().any(|l| l.content == "你好中国"));
            }
            other => panic!("expected text diff for GBK, got {other:?}"),
        }

        // Windows-1252 / Latin-1 fallback (0xE9 followed by '\n' is invalid in UTF-8 & GB18030)
        assert_eq!(decode_text_bytes(b"caf\xe9\n").as_deref(), Some("café\n"));

        // UTF-16LE with BOM (contains NUL bytes, must still decode as text!)
        let mut utf16le_old = vec![0xFF, 0xFE];
        for unit in "line1\nhello\n".encode_utf16() {
            utf16le_old.extend_from_slice(&unit.to_le_bytes());
        }
        let mut utf16le_new = vec![0xFF, 0xFE];
        for unit in "line1\nworld\n".encode_utf16() {
            utf16le_new.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(decode_text_bytes(&utf16le_old).as_deref(), Some("line1\nhello\n"));
        let u16_diff =
            diff_bytes_structured("win_utf16.txt", Some(&utf16le_old), Some(&utf16le_new), 4096);
        match u16_diff {
            DiffDocument::Text {
                total_additions,
                total_deletions,
                ..
            } => {
                assert_eq!(total_additions, 1);
                assert_eq!(total_deletions, 1);
            }
            other => panic!("expected text diff for UTF-16LE, got {other:?}"),
        }

        // UTF-16BE with BOM
        let mut utf16be = vec![0xFE, 0xFF];
        for unit in "你好\n".encode_utf16() {
            utf16be.extend_from_slice(&unit.to_be_bytes());
        }
        assert_eq!(decode_text_bytes(&utf16be).as_deref(), Some("你好\n"));

        // UTF-32LE BOM / binary with NULs must still be rejected as binary
        assert!(decode_text_bytes(&[0xFF, 0xFE, 0x00, 0x00, 0x41, 0x00, 0x00, 0x00]).is_none());
        assert!(decode_text_bytes(b"\x89PNG\r\n\x1a\n\x00\x00\x00").is_none());
    }
}
