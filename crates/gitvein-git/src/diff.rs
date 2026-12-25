//! Structured Diff document model, unified diff parsing, `imara-diff` computation,
//! Side-by-Side alignment, and binary / large-file guards.

use std::ops::Range;

use imara_diff::{Algorithm, Diff, InternedInput};
use serde::{Deserialize, Serialize};

pub const DEFAULT_MAX_DIFF_FILE_BYTES: usize = 2 * 1024 * 1024;
pub const DEFAULT_CONTEXT_LINES: usize = 3;
pub const MAX_INTRALINE_DIFF_BYTES: usize = 2048;
const BINARY_SNIFF_LEN: usize = 8000;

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
    /// Fine-grained changed byte ranges within `content` (always sorted, non-overlapping,
    /// non-empty, and aligned to valid UTF-8 char boundaries).
    #[serde(default)]
    pub emphasized_ranges: Vec<Range<usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffHunk {
    pub header: String,
    /// 1-based starting line number in the old file (`0` when `old_count == 0` at file start).
    #[serde(default)]
    pub old_start: u32,
    /// Number of old-file lines covered by this hunk (context + deleted).
    #[serde(default)]
    pub old_count: u32,
    /// 1-based starting line number in the new file (`0` when `new_count == 0` at file start).
    #[serde(default)]
    pub new_start: u32,
    /// Number of new-file lines covered by this hunk (context + added).
    #[serde(default)]
    pub new_count: u32,
    pub lines: Vec<DiffLine>,
    pub split_rows: Vec<SplitDiffRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffCell {
    pub kind: DiffLineKind,
    pub lineno: u32,
    pub content: String,
    /// Fine-grained changed byte ranges within `content` (always sorted, non-overlapping,
    /// non-empty, and aligned to valid UTF-8 char boundaries).
    #[serde(default)]
    pub emphasized_ranges: Vec<Range<usize>>,
}

/// Alias for [`DiffCell`] used in Side-by-Side split diff rows.
pub type SplitDiffCell = DiffCell;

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
        /// Total number of lines in the old (base) file.
        #[serde(default)]
        old_line_count: u32,
        /// Total number of lines in the new (target) file.
        #[serde(default)]
        new_line_count: u32,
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

/// Text encoding detected when decoding file bytes and preserved when saving back to disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TextEncoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Gb18030,
    Windows1252,
}

impl TextEncoding {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::Utf16Le => "UTF-16LE",
            Self::Utf16Be => "UTF-16BE",
            Self::Gb18030 => "GB18030",
            Self::Windows1252 => "WINDOWS-1252",
        }
    }
}

/// Output of [`encode_text_bytes`], indicating the actual encoding written and whether a
/// fallback to UTF-8 occurred because the text contained unmappable characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedTextBytes {
    pub bytes: Vec<u8>,
    pub encoding: TextEncoding,
    pub fell_back_to_utf8: bool,
}

/// Decodes raw file bytes into a UTF-8 `String` and returns the detected [`TextEncoding`],
/// returning `None` if the bytes appear to be binary.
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
pub fn decode_text_bytes_typed(bytes: &[u8]) -> Option<(String, TextEncoding)> {
    if bytes.starts_with(&[0xFF, 0xFE]) && bytes.len().is_multiple_of(2) {
        let (decoded, had_errors) = encoding_rs::UTF_16LE.decode_without_bom_handling(&bytes[2..]);
        if !had_errors && !decoded.contains('\0') {
            return Some((decoded.into_owned(), TextEncoding::Utf16Le));
        }
    } else if bytes.starts_with(&[0xFE, 0xFF]) && bytes.len().is_multiple_of(2) {
        let (decoded, had_errors) = encoding_rs::UTF_16BE.decode_without_bom_handling(&bytes[2..]);
        if !had_errors && !decoded.contains('\0') {
            return Some((decoded.into_owned(), TextEncoding::Utf16Be));
        }
    }

    if is_binary_bytes(bytes) {
        return None;
    }

    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        if let Ok(utf8) = std::str::from_utf8(rest) {
            return Some((utf8.to_string(), TextEncoding::Utf8Bom));
        }
    }

    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return Some((utf8.to_string(), TextEncoding::Utf8));
    }

    let (gb_decoded, gb_errors) = encoding_rs::GB18030.decode_without_bom_handling(bytes);
    if !gb_errors {
        return Some((gb_decoded.into_owned(), TextEncoding::Gb18030));
    }

    let (win_decoded, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes);
    Some((win_decoded.into_owned(), TextEncoding::Windows1252))
}

/// Decodes raw file bytes into a UTF-8 `String` and returns the detected encoding name,
/// returning `None` if the bytes appear to be binary. See [`decode_text_bytes_typed`].
pub fn decode_text_bytes_with_encoding(bytes: &[u8]) -> Option<(String, &'static str)> {
    decode_text_bytes_typed(bytes).map(|(text, enc)| (text, enc.name()))
}

/// Losslessly encodes `text` into raw bytes using `encoding`, preserving BOM for UTF-8 BOM
/// and UTF-16LE/BE. Returns `None` if `text` contains characters that cannot be represented in
/// `encoding` (e.g., CJK or emoji characters when targeting `TextEncoding::Windows1252`).
pub fn try_encode_text_bytes(text: &str, encoding: TextEncoding) -> Option<Vec<u8>> {
    match encoding {
        TextEncoding::Utf8 => Some(text.as_bytes().to_vec()),
        TextEncoding::Utf8Bom => {
            let body = text.strip_prefix('\u{FEFF}').unwrap_or(text);
            let mut out = Vec::with_capacity(3 + body.len());
            out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            out.extend_from_slice(body.as_bytes());
            Some(out)
        }
        TextEncoding::Utf16Le => {
            let mut out = Vec::with_capacity(2 + text.len() * 2);
            out.extend_from_slice(&[0xFF, 0xFE]);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            Some(out)
        }
        TextEncoding::Utf16Be => {
            let mut out = Vec::with_capacity(2 + text.len() * 2);
            out.extend_from_slice(&[0xFE, 0xFF]);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_be_bytes());
            }
            Some(out)
        }
        TextEncoding::Gb18030 => {
            let (encoded, _, had_unmappable) = encoding_rs::GB18030.encode(text);
            if had_unmappable {
                None
            } else {
                Some(encoded.into_owned())
            }
        }
        TextEncoding::Windows1252 => {
            let (encoded, _, had_unmappable) = encoding_rs::WINDOWS_1252.encode(text);
            if had_unmappable {
                None
            } else {
                Some(encoded.into_owned())
            }
        }
    }
}

/// Encodes `text` using `encoding`, falling back cleanly to UTF-8 (without emitting HTML
/// replacement entities) if `text` contains characters unrepresentable in `encoding`.
pub fn encode_text_bytes(text: &str, encoding: TextEncoding) -> EncodedTextBytes {
    match try_encode_text_bytes(text, encoding) {
        Some(bytes) => EncodedTextBytes {
            bytes,
            encoding,
            fell_back_to_utf8: false,
        },
        None => EncodedTextBytes {
            bytes: text.as_bytes().to_vec(),
            encoding: TextEncoding::Utf8,
            fell_back_to_utf8: true,
        },
    }
}

/// Decodes raw file bytes into a UTF-8 `String`, returning `None` if the bytes appear
/// to be binary. See [`decode_text_bytes_with_encoding`] for the exact decoding order.
pub fn decode_text_bytes(bytes: &[u8]) -> Option<String> {
    decode_text_bytes_with_encoding(bytes).map(|(text, _)| text)
}

/// Computes fine-grained intraline changed byte ranges for a paired `(old_line, new_line)`
/// using `imara-diff` tokenized into ASCII alphanumeric words, whitespace runs, and
/// individual punctuation / non-ASCII UTF-8 characters (such as CJK and emoji).
///
/// Lines exceeding [`MAX_INTRALINE_DIFF_BYTES`] (or empty / identical pairs) return empty
/// range vectors to avoid quadratic overhead on minified or generated lines.
/// Every returned range is guaranteed to be non-empty, sorted, non-overlapping, within
/// bounds, and aligned to valid UTF-8 char boundaries.
pub fn compute_intraline_ranges(
    old_line: &str,
    new_line: &str,
) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    if old_line.is_empty()
        || new_line.is_empty()
        || old_line == new_line
        || old_line.len() > MAX_INTRALINE_DIFF_BYTES
        || new_line.len() > MAX_INTRALINE_DIFF_BYTES
    {
        return (Vec::new(), Vec::new());
    }

    let old_tokens = tokenize_intraline(old_line);
    let new_tokens = tokenize_intraline(new_line);
    if old_tokens.is_empty() || new_tokens.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let mut input = InternedInput::default();
    input.update_before(old_tokens.iter().map(|r| &old_line[r.clone()]));
    input.update_after(new_tokens.iter().map(|r| &new_line[r.clone()]));
    let diff = Diff::compute(Algorithm::Histogram, &input);

    let mut old_ranges: Vec<Range<usize>> = Vec::new();
    let mut new_ranges: Vec<Range<usize>> = Vec::new();

    for hunk in diff.hunks() {
        if !hunk.before.is_empty() {
            let start = old_tokens[hunk.before.start as usize].start;
            let end = old_tokens[(hunk.before.end - 1) as usize].end;
            push_merged_range(&mut old_ranges, start..end);
        }
        if !hunk.after.is_empty() {
            let start = new_tokens[hunk.after.start as usize].start;
            let end = new_tokens[(hunk.after.end - 1) as usize].end;
            push_merged_range(&mut new_ranges, start..end);
        }
    }

    (old_ranges, new_ranges)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenClass {
    AsciiWord,
    Whitespace,
    SingleChar,
}

fn classify_char(ch: char) -> TokenClass {
    if ch.is_ascii_alphanumeric() {
        TokenClass::AsciiWord
    } else if ch.is_whitespace() {
        TokenClass::Whitespace
    } else {
        TokenClass::SingleChar
    }
}

fn tokenize_intraline(line: &str) -> Vec<Range<usize>> {
    let mut tokens = Vec::new();
    let mut iter = line.char_indices().peekable();

    while let Some((start, ch)) = iter.next() {
        let class = classify_char(ch);
        let mut end = start + ch.len_utf8();
        if class != TokenClass::SingleChar {
            while let Some(&(next_idx, next_ch)) = iter.peek() {
                if classify_char(next_ch) == class {
                    end = next_idx + next_ch.len_utf8();
                    iter.next();
                } else {
                    break;
                }
            }
        }
        tokens.push(start..end);
    }

    tokens
}

fn push_merged_range(ranges: &mut Vec<Range<usize>>, range: Range<usize>) {
    if range.start >= range.end {
        return;
    }
    if let Some(last) = ranges.last_mut() {
        if last.end >= range.start {
            last.end = last.end.max(range.end);
            return;
        }
    }
    ranges.push(range);
}

/// Populates [`DiffLine::emphasized_ranges`] for paired deleted/added lines within every
/// contiguous change block of `lines`.
fn populate_intraline_ranges(lines: &mut [DiffLine]) {
    let mut i = 0;
    while i < lines.len() {
        if lines[i].kind == DiffLineKind::Context {
            i += 1;
            continue;
        }

        let del_start = i;
        while i < lines.len() && lines[i].kind == DiffLineKind::Deleted {
            i += 1;
        }
        let del_end = i;

        let add_start = i;
        while i < lines.len() && lines[i].kind == DiffLineKind::Added {
            i += 1;
        }
        let add_end = i;

        let paired = (del_end - del_start).min(add_end - add_start);
        for offset in 0..paired {
            let (old_ranges, new_ranges) = compute_intraline_ranges(
                &lines[del_start + offset].content,
                &lines[add_start + offset].content,
            );
            lines[del_start + offset].emphasized_ranges = old_ranges;
            lines[add_start + offset].emphasized_ranges = new_ranges;
        }
    }
}

/// Computes a structured `DiffDocument` from raw old/new file bytes with default context
/// ([`DEFAULT_CONTEXT_LINES`]), enforcing size and binary safety guards before diffing.
pub fn diff_bytes_structured(
    path: &str,
    old_bytes: Option<&[u8]>,
    new_bytes: Option<&[u8]>,
    max_bytes: usize,
) -> DiffDocument {
    diff_bytes_structured_with_context(path, old_bytes, new_bytes, max_bytes, DEFAULT_CONTEXT_LINES)
}

/// Computes a structured `DiffDocument` from raw old/new file bytes with configurable
/// `context_lines` around each change hunk, enforcing size and binary safety guards.
pub fn diff_bytes_structured_with_context(
    path: &str,
    old_bytes: Option<&[u8]>,
    new_bytes: Option<&[u8]>,
    max_bytes: usize,
    context_lines: usize,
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

    compute_text_diff_with_context(path, &old_text, &new_text, context_lines)
}

/// Computes a structured diff with unified hunks, intraline emphasis ranges, and aligned
/// split rows using `imara-diff` and [`DEFAULT_CONTEXT_LINES`].
pub fn compute_text_diff(path: &str, old_text: &str, new_text: &str) -> DiffDocument {
    compute_text_diff_with_context(path, old_text, new_text, DEFAULT_CONTEXT_LINES)
}

/// Computes a structured diff with configurable `context_lines` around each change block,
/// intraline emphasis ranges, exact hunk boundaries, and total old/new line counts.
pub fn compute_text_diff_with_context(
    path: &str,
    old_text: &str,
    new_text: &str,
    context_lines: usize,
) -> DiffDocument {
    let input = InternedInput::new(old_text, new_text);
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_lines(&input);

    let old_lines: Vec<&str> = old_text.lines().collect();
    let new_lines: Vec<&str> = new_text.lines().collect();
    let old_line_count = old_lines.len() as u32;
    let new_line_count = new_lines.len() as u32;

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
            old_line_count,
            new_line_count,
        };
    }

    // Group nearby change blocks within 2 * context_lines into unified hunks.
    let merge_gap = context_lines.saturating_mul(2);
    let ctx_u32 = u32::try_from(context_lines).unwrap_or(u32::MAX);

    let mut grouped: Vec<Vec<(Range<u32>, Range<u32>)>> = Vec::new();
    for block in change_blocks {
        if let Some(last_group) = grouped.last_mut() {
            let prev = last_group.last().unwrap();
            let gap_before = block.0.start.saturating_sub(prev.0.end) as usize;
            let gap_after = block.1.start.saturating_sub(prev.1.end) as usize;
            if gap_before <= merge_gap && gap_after <= merge_gap {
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

        let old_start_idx = first.0.start.saturating_sub(ctx_u32);
        let old_end_idx = last.0.end.saturating_add(ctx_u32).min(old_line_count);
        let new_start_idx = first.1.start.saturating_sub(ctx_u32);
        let new_end_idx = last.1.end.saturating_add(ctx_u32).min(new_line_count);

        let old_count = old_end_idx.saturating_sub(old_start_idx);
        let new_count = new_end_idx.saturating_sub(new_start_idx);
        let hunk_old_start = if old_count == 0 {
            old_start_idx
        } else {
            old_start_idx + 1
        };
        let hunk_new_start = if new_count == 0 {
            new_start_idx
        } else {
            new_start_idx + 1
        };
        let header = format!(
            "@@ -{},{} +{},{} @@",
            hunk_old_start, old_count, hunk_new_start, new_count
        );

        let mut lines = Vec::new();
        let mut cur_old = old_start_idx;
        let mut cur_new = new_start_idx;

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
                    emphasized_ranges: Vec::new(),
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
                    emphasized_ranges: Vec::new(),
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
                    emphasized_ranges: Vec::new(),
                });
                total_additions += 1;
            }
            cur_new = after.end;
        }

        while cur_old < old_end_idx && cur_new < new_end_idx {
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
                emphasized_ranges: Vec::new(),
            });
            cur_old += 1;
            cur_new += 1;
        }

        populate_intraline_ranges(&mut lines);
        let split_rows = build_split_rows(&lines);
        hunks.push(DiffHunk {
            header,
            old_start: hunk_old_start,
            old_count,
            new_start: hunk_new_start,
            new_count,
            lines,
            split_rows,
        });
    }

    DiffDocument::Text {
        path: path.to_string(),
        hunks,
        total_additions,
        total_deletions,
        old_line_count,
        new_line_count,
    }
}

/// Extracts up to `count` unchanged context [`DiffLine`]s starting at 1-based line numbers
/// `old_start_line` and `new_start_line`, clamping cleanly to the available file lines.
///
/// Intended for expanding collapsed context gaps before, between, or after diff hunks.
pub fn extract_context_lines(
    old_text: &str,
    new_text: &str,
    old_start_line: u32,
    new_start_line: u32,
    count: u32,
) -> Vec<DiffLine> {
    if count == 0 || old_start_line == 0 || new_start_line == 0 {
        return Vec::new();
    }

    let old_lines: Vec<&str> = old_text.lines().collect();
    let new_lines: Vec<&str> = new_text.lines().collect();
    let old_idx = (old_start_line - 1) as usize;
    let new_idx = (new_start_line - 1) as usize;
    if old_idx >= old_lines.len() || new_idx >= new_lines.len() {
        return Vec::new();
    }

    let available = (old_lines.len() - old_idx)
        .min(new_lines.len() - new_idx)
        .min(count as usize);

    let mut out = Vec::with_capacity(available);
    for offset in 0..available {
        let old_ln = old_start_line.saturating_add(offset as u32);
        let new_ln = new_start_line.saturating_add(offset as u32);
        out.push(DiffLine {
            kind: DiffLineKind::Context,
            old_lineno: Some(old_ln),
            new_lineno: Some(new_ln),
            content: new_lines[new_idx + offset].to_string(),
            emphasized_ranges: Vec::new(),
        });
    }
    out
}

/// Parses a standard unified diff string (e.g. from `git_graph_core::Engine::file_diff`)
/// into a structured `DiffDocument` with intraline ranges and pre-aligned Side-by-Side rows.
pub fn parse_unified_diff(path: &str, unified: &str) -> DiffDocument {
    if unified.starts_with("Binary files ") || unified.contains("\nBinary files ") {
        return DiffDocument::Binary {
            path: path.to_string(),
            size_bytes: None,
        };
    }

    let mut hunks = Vec::new();
    let mut current_header: Option<(String, u32, u32, u32, u32)> = None;
    let mut current_lines: Vec<DiffLine> = Vec::new();
    let mut old_ln: u32 = 0;
    let mut new_ln: u32 = 0;
    let mut total_additions = 0usize;
    let mut total_deletions = 0usize;
    let mut max_old_line = 0u32;
    let mut max_new_line = 0u32;

    let flush = |header: &mut Option<(String, u32, u32, u32, u32)>,
                 lines: &mut Vec<DiffLine>,
                 out: &mut Vec<DiffHunk>| {
        if let Some((h, old_start, old_count, new_start, new_count)) = header.take() {
            let mut taken = std::mem::take(lines);
            populate_intraline_ranges(&mut taken);
            let split_rows = build_split_rows(&taken);
            out.push(DiffHunk {
                header: h,
                old_start,
                old_count,
                new_start,
                new_count,
                lines: taken,
                split_rows,
            });
        }
    };

    for line in unified.lines() {
        if line.starts_with("@@ ") {
            flush(&mut current_header, &mut current_lines, &mut hunks);
            let (os, oc, ns, nc) = parse_hunk_header(line).unwrap_or((0, 0, 0, 0));
            old_ln = os;
            new_ln = ns;
            current_header = Some((line.to_string(), os, oc, ns, nc));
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
                emphasized_ranges: Vec::new(),
            });
            max_new_line = max_new_line.max(new_ln);
            new_ln += 1;
            total_additions += 1;
        } else if let Some(rest) = line.strip_prefix('-') {
            current_lines.push(DiffLine {
                kind: DiffLineKind::Deleted,
                old_lineno: Some(old_ln),
                new_lineno: None,
                content: rest.to_string(),
                emphasized_ranges: Vec::new(),
            });
            max_old_line = max_old_line.max(old_ln);
            old_ln += 1;
            total_deletions += 1;
        } else if let Some(rest) = line.strip_prefix(' ') {
            current_lines.push(DiffLine {
                kind: DiffLineKind::Context,
                old_lineno: Some(old_ln),
                new_lineno: Some(new_ln),
                content: rest.to_string(),
                emphasized_ranges: Vec::new(),
            });
            max_old_line = max_old_line.max(old_ln);
            max_new_line = max_new_line.max(new_ln);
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
        old_line_count: max_old_line,
        new_line_count: max_new_line,
    }
}

fn parse_hunk_header(header: &str) -> Option<(u32, u32, u32, u32)> {
    // Format: "@@ -old_start[,old_len] +new_start[,new_len] @@..."
    let mut parts = header.split_whitespace();
    let _at = parts.next()?;
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let (old_start, old_count) = parse_range_spec(old_part)?;
    let (new_start, new_count) = parse_range_spec(new_part)?;
    Some((old_start, old_count, new_start, new_count))
}

fn parse_range_spec(spec: &str) -> Option<(u32, u32)> {
    match spec.split_once(',') {
        Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
        None => {
            let start: u32 = spec.parse().ok()?;
            Some((start, if start == 0 { 0 } else { 1 }))
        }
    }
}

/// Aligns consecutive `Deleted` and `Added` runs into paired Side-by-Side rows,
/// padding the shorter side with `None` and preserving (or computing when absent)
/// intraline [`DiffCell::emphasized_ranges`].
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
                        emphasized_ranges: Vec::new(),
                    }),
                    right: Some(DiffCell {
                        kind: DiffLineKind::Context,
                        lineno: l.new_lineno.unwrap_or(0),
                        content: l.content.clone(),
                        emphasized_ranges: Vec::new(),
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
                    let (left_ranges, right_ranges) = match (dels.get(idx), adds.get(idx)) {
                        (Some(d), Some(a))
                            if d.emphasized_ranges.is_empty() && a.emphasized_ranges.is_empty() =>
                        {
                            compute_intraline_ranges(&d.content, &a.content)
                        }
                        (d, a) => (
                            d.map(|l| l.emphasized_ranges.clone()).unwrap_or_default(),
                            a.map(|l| l.emphasized_ranges.clone()).unwrap_or_default(),
                        ),
                    };

                    let left = dels.get(idx).map(|d| DiffCell {
                        kind: DiffLineKind::Deleted,
                        lineno: d.old_lineno.unwrap_or(0),
                        content: d.content.clone(),
                        emphasized_ranges: left_ranges,
                    });
                    let right = adds.get(idx).map(|a| DiffCell {
                        kind: DiffLineKind::Added,
                        lineno: a.new_lineno.unwrap_or(0),
                        content: a.content.clone(),
                        emphasized_ranges: right_ranges,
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
        let bin = diff_bytes_structured(
            "image.png",
            Some(b"\x89PNG\0\x01"),
            Some(b"\x89PNG\0\x02"),
            1024,
        );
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
        assert_eq!(
            decode_text_bytes("hello 世界\n".as_bytes()).as_deref(),
            Some("hello 世界\n")
        );

        // GBK / GB18030 text
        let (gbk_old, _, _) = encoding_rs::GB18030.encode("第一行\n你好世界\n");
        let (gbk_new, _, _) = encoding_rs::GB18030.encode("第一行\n你好中国\n");
        assert_eq!(
            decode_text_bytes(&gbk_old).as_deref(),
            Some("第一行\n你好世界\n")
        );
        let gbk_diff =
            diff_bytes_structured("legacy_gbk.txt", Some(&gbk_old), Some(&gbk_new), 4096);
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
        assert_eq!(
            decode_text_bytes(&utf16le_old).as_deref(),
            Some("line1\nhello\n")
        );
        let u16_diff = diff_bytes_structured(
            "win_utf16.txt",
            Some(&utf16le_old),
            Some(&utf16le_new),
            4096,
        );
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

        // Encoding detection helper returns accurate encoding labels
        assert_eq!(
            decode_text_bytes_with_encoding("hello\n".as_bytes()),
            Some(("hello\n".to_string(), "UTF-8"))
        );
        assert_eq!(
            decode_text_bytes_with_encoding(&gbk_old),
            Some(("第一行\n你好世界\n".to_string(), "GB18030"))
        );
        assert_eq!(
            decode_text_bytes_with_encoding(b"caf\xe9\n"),
            Some(("café\n".to_string(), "WINDOWS-1252"))
        );
        assert_eq!(
            decode_text_bytes_with_encoding(&utf16le_old),
            Some(("line1\nhello\n".to_string(), "UTF-16LE"))
        );
        assert_eq!(
            decode_text_bytes_with_encoding(&utf16be),
            Some(("你好\n".to_string(), "UTF-16BE"))
        );
    }

    fn assert_valid_utf8_ranges(text: &str, ranges: &[Range<usize>]) {
        let mut prev_end = 0usize;
        for r in ranges {
            assert!(r.start < r.end, "range {r:?} must be non-empty");
            assert!(
                r.end <= text.len(),
                "range {r:?} out of bounds for len {}",
                text.len()
            );
            assert!(
                text.is_char_boundary(r.start) && text.is_char_boundary(r.end),
                "range {r:?} not on UTF-8 char boundaries in {text:?}"
            );
            assert!(
                r.start >= prev_end,
                "ranges must be sorted and non-overlapping: prev_end={prev_end}, next={r:?}"
            );
            prev_end = r.end;
        }
    }

    #[test]
    fn intraline_ranges_handle_ascii_utf8_cjk_emoji_and_long_line_guard() {
        // 1. ASCII code tokens
        let old = "fn old_name(val: i32) -> bool {";
        let new = "fn new_name(val: u64) -> bool {";
        let (old_r, new_r) = compute_intraline_ranges(old, new);
        assert_valid_utf8_ranges(old, &old_r);
        assert_valid_utf8_ranges(new, &new_r);
        let old_parts: Vec<&str> = old_r.iter().map(|r| &old[r.clone()]).collect();
        let new_parts: Vec<&str> = new_r.iter().map(|r| &new[r.clone()]).collect();
        assert_eq!(old_parts, vec!["old", "i32"]);
        assert_eq!(new_parts, vec!["new", "u64"]);

        // 2. CJK + emoji UTF-8 char boundaries
        let cjk_old = "状态: 你好世界 🚀 完成";
        let cjk_new = "状态: 你好中国 🎉 完成";
        let (cjk_old_r, cjk_new_r) = compute_intraline_ranges(cjk_old, cjk_new);
        assert_valid_utf8_ranges(cjk_old, &cjk_old_r);
        assert_valid_utf8_ranges(cjk_new, &cjk_new_r);
        let cjk_old_parts: Vec<&str> = cjk_old_r.iter().map(|r| &cjk_old[r.clone()]).collect();
        let cjk_new_parts: Vec<&str> = cjk_new_r.iter().map(|r| &cjk_new[r.clone()]).collect();
        assert_eq!(cjk_old_parts, vec!["世界", "🚀"]);
        assert_eq!(cjk_new_parts, vec!["中国", "🎉"]);

        // 3. Long line guard (> MAX_INTRALINE_DIFF_BYTES)
        let long_old = format!("{}a", "x".repeat(MAX_INTRALINE_DIFF_BYTES));
        let long_new = format!("{}b", "x".repeat(MAX_INTRALINE_DIFF_BYTES));
        assert_eq!(
            compute_intraline_ranges(&long_old, &long_new),
            (vec![], vec![])
        );

        // 4. Empty & identical guards
        assert_eq!(compute_intraline_ranges("", "abc"), (vec![], vec![]));
        assert_eq!(compute_intraline_ranges("same", "same"), (vec![], vec![]));

        // 5. Propagates identically to both DiffLine and SplitDiffRow cells
        let doc = compute_text_diff(
            "demo.txt",
            "keep\n你好世界\nold_only\nend\n",
            "keep\n你好中国\nend\n",
        );
        match doc {
            DiffDocument::Text { hunks, .. } => {
                assert_eq!(hunks.len(), 1);
                let h = &hunks[0];
                let del_cjk = &h.lines[1];
                let del_unpaired = &h.lines[2];
                let add_cjk = &h.lines[3];
                assert_valid_utf8_ranges(&del_cjk.content, &del_cjk.emphasized_ranges);
                assert_valid_utf8_ranges(&add_cjk.content, &add_cjk.emphasized_ranges);
                assert_eq!(
                    &del_cjk.content[del_cjk.emphasized_ranges[0].clone()],
                    "世界"
                );
                assert_eq!(
                    &add_cjk.content[add_cjk.emphasized_ranges[0].clone()],
                    "中国"
                );
                assert!(del_unpaired.emphasized_ranges.is_empty());

                // Split row 1 pairs the CJK edit; row 2 has unpaired deletion
                let left_cell = h.split_rows[1].left.as_ref().unwrap();
                let right_cell = h.split_rows[1].right.as_ref().unwrap();
                assert_eq!(left_cell.emphasized_ranges, del_cjk.emphasized_ranges);
                assert_eq!(right_cell.emphasized_ranges, add_cjk.emphasized_ranges);
                assert!(h.split_rows[2]
                    .left
                    .as_ref()
                    .unwrap()
                    .emphasized_ranges
                    .is_empty());
                assert!(h.split_rows[2].right.is_none());
            }
            other => panic!("expected text diff, got {other:?}"),
        }
    }

    #[test]
    fn hunk_boundaries_line_counts_and_context_expansion() {
        let mut old_lines: Vec<String> = (1..=30).map(|i| format!("line_{i}")).collect();
        let mut new_lines = old_lines.clone();
        new_lines[4] = "line_5_edited".to_string(); // 1-based line 5
        new_lines[24] = "line_25_edited".to_string(); // 1-based line 25
        let old_text = format!("{}\n", old_lines.join("\n"));
        let new_text = format!("{}\n", new_lines.join("\n"));

        // Default context (3): 2 hunks with hidden lines before (1), between (9..21), after (29..30)
        let doc = compute_text_diff("sample.rs", &old_text, &new_text);
        match doc {
            DiffDocument::Text {
                hunks,
                old_line_count,
                new_line_count,
                total_additions,
                total_deletions,
                ..
            } => {
                assert_eq!(old_line_count, 30);
                assert_eq!(new_line_count, 30);
                assert_eq!(total_additions, 2);
                assert_eq!(total_deletions, 2);
                assert_eq!(hunks.len(), 2);

                // Hunk 0 covers lines 2..=8 (old_start=2, old_count=7)
                assert_eq!(hunks[0].old_start, 2);
                assert_eq!(hunks[0].old_count, 7);
                assert_eq!(hunks[0].new_start, 2);
                assert_eq!(hunks[0].new_count, 7);

                // Hunk 1 covers lines 22..=28 (old_start=22, old_count=7)
                assert_eq!(hunks[1].old_start, 22);
                assert_eq!(hunks[1].old_count, 7);
                assert_eq!(hunks[1].new_start, 22);
                assert_eq!(hunks[1].new_count, 7);
            }
            other => panic!("expected text diff, got {other:?}"),
        }

        // Expanding with usize::MAX must not overflow and merges into a single full-file hunk
        let full = compute_text_diff_with_context("sample.rs", &old_text, &new_text, usize::MAX);
        match full {
            DiffDocument::Text {
                hunks,
                old_line_count,
                new_line_count,
                ..
            } => {
                assert_eq!(old_line_count, 30);
                assert_eq!(new_line_count, 30);
                assert_eq!(hunks.len(), 1);
                assert_eq!(hunks[0].old_start, 1);
                assert_eq!(hunks[0].old_count, 30);
                assert_eq!(hunks[0].new_start, 1);
                assert_eq!(hunks[0].new_count, 30);
            }
            other => panic!("expected text diff, got {other:?}"),
        }

        // Zero context yields exact changed lines only
        let zero = compute_text_diff_with_context("sample.rs", &old_text, &new_text, 0);
        match zero {
            DiffDocument::Text { hunks, .. } => {
                assert_eq!(hunks.len(), 2);
                assert_eq!(hunks[0].old_start, 5);
                assert_eq!(hunks[0].old_count, 1);
                assert_eq!(hunks[1].old_start, 25);
                assert_eq!(hunks[1].old_count, 1);
            }
            other => panic!("expected text diff, got {other:?}"),
        }

        // extract_context_lines extracts gaps accurately and clamps at EOF
        let gap = extract_context_lines(&old_text, &new_text, 9, 9, 5);
        assert_eq!(gap.len(), 5);
        assert_eq!(gap[0].old_lineno, Some(9));
        assert_eq!(gap[0].new_lineno, Some(9));
        assert_eq!(gap[0].content, "line_9");
        assert_eq!(gap[4].content, "line_13");

        let tail = extract_context_lines(&old_text, &new_text, 29, 29, 10);
        assert_eq!(tail.len(), 2);
        assert_eq!(tail[0].content, "line_29");
        assert_eq!(tail[1].content, "line_30");

        assert!(extract_context_lines(&old_text, &new_text, 0, 1, 5).is_empty());
        assert!(extract_context_lines(&old_text, &new_text, 1, 1, 0).is_empty());

        // Ensure old_lines unused warning isn't triggered if mutated
        old_lines.clear();
        assert!(old_lines.is_empty());
    }

    #[test]
    fn parse_unified_diff_populates_hunk_ranges_and_intraline() {
        let patch = "\
--- a/single.rs
+++ b/single.rs
@@ -5 +5 @@
-let foo = 1;
+let bar = 1;
";
        let doc = parse_unified_diff("single.rs", patch);
        match doc {
            DiffDocument::Text {
                hunks,
                old_line_count,
                new_line_count,
                ..
            } => {
                assert_eq!(old_line_count, 5);
                assert_eq!(new_line_count, 5);
                assert_eq!(hunks.len(), 1);
                let h = &hunks[0];
                assert_eq!(
                    (h.old_start, h.old_count, h.new_start, h.new_count),
                    (5, 1, 5, 1)
                );
                assert_eq!(
                    &h.lines[0].content[h.lines[0].emphasized_ranges[0].clone()],
                    "foo"
                );
                assert_eq!(
                    &h.lines[1].content[h.lines[1].emphasized_ranges[0].clone()],
                    "bar"
                );
            }
            other => panic!("expected text diff, got {other:?}"),
        }
    }

    #[test]
    fn encode_and_decode_roundtrip_preserves_non_utf8_encodings() {
        // 1. UTF-8
        let utf8 = encode_text_bytes("hello 世界 🚀\n", TextEncoding::Utf8);
        assert_eq!(utf8.encoding, TextEncoding::Utf8);
        assert!(!utf8.fell_back_to_utf8);
        assert_eq!(
            decode_text_bytes_typed(&utf8.bytes),
            Some(("hello 世界 🚀\n".to_string(), TextEncoding::Utf8))
        );

        // 1b. UTF-8 with BOM (strips U+FEFF for clean editing, restores EF BB BF on save)
        let utf8_bom = encode_text_bytes("hello 世界\n", TextEncoding::Utf8Bom);
        assert_eq!(utf8_bom.encoding, TextEncoding::Utf8Bom);
        assert!(!utf8_bom.fell_back_to_utf8);
        assert!(utf8_bom.bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        assert_eq!(
            decode_text_bytes_typed(&utf8_bom.bytes),
            Some(("hello 世界\n".to_string(), TextEncoding::Utf8Bom))
        );
        // Does not double-emit BOM if caller text already starts with U+FEFF
        let utf8_bom_dedup = encode_text_bytes("\u{FEFF}hello\n", TextEncoding::Utf8Bom);
        assert_eq!(utf8_bom_dedup.bytes, b"\xEF\xBB\xBFhello\n");

        // 2. UTF-16LE with BOM (including CJK + supplementary emoji)
        let utf16le = encode_text_bytes("UTF-16LE 你好 🚀\n", TextEncoding::Utf16Le);
        assert_eq!(utf16le.encoding, TextEncoding::Utf16Le);
        assert!(!utf16le.fell_back_to_utf8);
        assert!(utf16le.bytes.starts_with(&[0xFF, 0xFE]));
        assert_eq!(
            decode_text_bytes_typed(&utf16le.bytes),
            Some(("UTF-16LE 你好 🚀\n".to_string(), TextEncoding::Utf16Le))
        );

        // 3. UTF-16BE with BOM
        let utf16be = encode_text_bytes("UTF-16BE 你好 🎉\n", TextEncoding::Utf16Be);
        assert_eq!(utf16be.encoding, TextEncoding::Utf16Be);
        assert!(!utf16be.fell_back_to_utf8);
        assert!(utf16be.bytes.starts_with(&[0xFE, 0xFF]));
        assert_eq!(
            decode_text_bytes_typed(&utf16be.bytes),
            Some(("UTF-16BE 你好 🎉\n".to_string(), TextEncoding::Utf16Be))
        );

        // 4. GB18030 (including CJK + supplementary emoji)
        let gb = encode_text_bytes("中文内容 🚀\n", TextEncoding::Gb18030);
        assert_eq!(gb.encoding, TextEncoding::Gb18030);
        assert!(!gb.fell_back_to_utf8);
        assert!(std::str::from_utf8(&gb.bytes).is_err());
        assert_eq!(
            decode_text_bytes_typed(&gb.bytes),
            Some(("中文内容 🚀\n".to_string(), TextEncoding::Gb18030))
        );

        // 5. WINDOWS-1252 representable characters round-trip losslessly
        let win_ok = encode_text_bytes("café résumé\n", TextEncoding::Windows1252);
        assert_eq!(win_ok.encoding, TextEncoding::Windows1252);
        assert!(!win_ok.fell_back_to_utf8);
        assert_eq!(win_ok.bytes, b"caf\xe9 r\xe9sum\xe9\n".to_vec());
        assert_eq!(
            decode_text_bytes_typed(&win_ok.bytes),
            Some(("café résumé\n".to_string(), TextEncoding::Windows1252))
        );

        // 6. WINDOWS-1252 with unmappable CJK falls back cleanly to UTF-8 (no HTML entities!)
        assert!(try_encode_text_bytes("café 你好\n", TextEncoding::Windows1252).is_none());
        let win_fb = encode_text_bytes("café 你好\n", TextEncoding::Windows1252);
        assert_eq!(win_fb.encoding, TextEncoding::Utf8);
        assert!(win_fb.fell_back_to_utf8);
        assert_eq!(win_fb.bytes, "café 你好\n".as_bytes());
    }
}
