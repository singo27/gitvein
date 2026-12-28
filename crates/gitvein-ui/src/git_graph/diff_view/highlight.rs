//! Background-thread `syntect` + `two-face` syntax highlighting and diff row flattening.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use gitvein_config::DiffMode;
use gitvein_git::{DiffDocument, DiffLineKind};
use gpui::{rgb, FontStyle, HighlightStyle, Hsla, SharedString};
use gpui_component::highlighter::HighlightTheme;
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};

use crate::context_menu::strip_diff_line_prefix;
use crate::theme::GitVeinColors;

/// Shared `two-face` extended syntax set (~200 languages), initialized once lazily on first diff.
static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

/// Cap per-line length for regex highlighting so minified single-line bundles stay instant.
const MAX_HIGHLIGHT_LINE_BYTES: usize = 2048;

/// Cap total highlighted lines per diff so massive generated patches stay responsive.
const MAX_HIGHLIGHT_LINES: usize = 12_000;

/// Ordered, non-overlapping byte spans mapped to semantic capture names (e.g. `"keyword"`, `"string"`).
pub type LineHighlightSpans = Vec<(Range<usize>, &'static str)>;

/// Highlighted single cell used in Side-by-Side rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightedCell {
    pub kind: DiffLineKind,
    pub lineno: u32,
    pub content: SharedString,
    pub spans: LineHighlightSpans,
    pub emphasized_ranges: Vec<Range<usize>>,
}

/// One uniform-height row in the virtualized diff list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlatDiffRow {
    HunkHeader {
        hunk_index: usize,
        header: SharedString,
    },
    InlineLine {
        hunk_index: usize,
        kind: DiffLineKind,
        old_lineno: Option<u32>,
        new_lineno: Option<u32>,
        content: SharedString,
        spans: LineHighlightSpans,
        emphasized_ranges: Vec<Range<usize>>,
    },
    SplitLine {
        hunk_index: usize,
        left: Option<HighlightedCell>,
        right: Option<HighlightedCell>,
    },
}

/// Formats a unified diff line (`+`/`-`/` ` + `content`) and strips its single leading
/// diff marker via [`strip_diff_line_prefix`], preserving all real code indentation verbatim.
#[allow(dead_code)]
pub(super) fn extract_diff_code_line(kind: DiffLineKind, content: &str) -> String {
    let prefix = match kind {
        DiffLineKind::Context => ' ',
        DiffLineKind::Added => '+',
        DiffLineKind::Deleted => '-',
    };
    let mut raw = String::with_capacity(content.len() + 1);
    raw.push(prefix);
    raw.push_str(content);
    strip_diff_line_prefix(&raw).to_string()
}

/// Pre-computed, flattened, syntax-highlighted rows for both `Inline` and `SideBySide` views.
#[derive(Debug, Clone, Default)]
pub struct HighlightedDiff {
    pub inline_rows: Vec<FlatDiffRow>,
    pub split_rows: Vec<FlatDiffRow>,
    pub inline_hunk_rows: Vec<usize>,
    pub split_hunk_rows: Vec<usize>,
}

impl HighlightedDiff {
    /// Builds flattened Inline and Side-by-Side rows with `syntect` semantic spans,
    /// intraline word-level emphasis ranges, and per-mode hunk row indices.
    /// Safe and intended to run on `cx.background_executor()`.
    pub fn from_document(doc: &DiffDocument) -> Self {
        let DiffDocument::Text { path, hunks, .. } = doc else {
            return Self::default();
        };
        if hunks.is_empty() {
            return Self::default();
        }

        let syntax = find_syntax_for_path(path);
        let mut inline_capacity = 0usize;
        let mut split_capacity = 0usize;
        for h in hunks {
            inline_capacity += 1 + h.lines.len();
            split_capacity += 1 + h.split_rows.len();
        }
        let mut inline_rows = Vec::with_capacity(inline_capacity);
        let mut split_rows = Vec::with_capacity(split_capacity);
        let mut inline_hunk_rows = Vec::with_capacity(hunks.len());
        let mut split_hunk_rows = Vec::with_capacity(hunks.len());
        let mut scope_cache = HashMap::<Scope, Option<&'static str>>::new();
        let mut highlighted_lines = 0usize;

        for (hunk_index, hunk) in hunks.iter().enumerate() {
            let header = SharedString::from(hunk.header.clone());
            inline_hunk_rows.push(inline_rows.len());
            inline_rows.push(FlatDiffRow::HunkHeader {
                hunk_index,
                header: header.clone(),
            });
            split_hunk_rows.push(split_rows.len());
            split_rows.push(FlatDiffRow::HunkHeader { hunk_index, header });

            // Maintain separate old/new parse states per hunk so multi-line constructs
            // (block comments, raw strings) track accurately on each side of the diff.
            let mut old_inline = syntax.map(LineHighlighter::new);
            let mut new_inline = syntax.map(LineHighlighter::new);

            for line in &hunk.lines {
                let spans = if highlighted_lines < MAX_HIGHLIGHT_LINES {
                    highlighted_lines += 1;
                    match line.kind {
                        DiffLineKind::Context => {
                            if let Some(hl) = old_inline.as_mut() {
                                let _ = hl.highlight_line(&line.content, &mut scope_cache);
                            }
                            new_inline
                                .as_mut()
                                .map(|hl| hl.highlight_line(&line.content, &mut scope_cache))
                                .unwrap_or_default()
                        }
                        DiffLineKind::Deleted => old_inline
                            .as_mut()
                            .map(|hl| hl.highlight_line(&line.content, &mut scope_cache))
                            .unwrap_or_default(),
                        DiffLineKind::Added => new_inline
                            .as_mut()
                            .map(|hl| hl.highlight_line(&line.content, &mut scope_cache))
                            .unwrap_or_default(),
                    }
                } else {
                    Vec::new()
                };

                inline_rows.push(FlatDiffRow::InlineLine {
                    hunk_index,
                    kind: line.kind,
                    old_lineno: line.old_lineno,
                    new_lineno: line.new_lineno,
                    content: SharedString::from(line.content.clone()),
                    spans,
                    emphasized_ranges: line.emphasized_ranges.clone(),
                });
            }

            let mut old_split = syntax.map(LineHighlighter::new);
            let mut new_split = syntax.map(LineHighlighter::new);

            for row in &hunk.split_rows {
                let left = row.left.as_ref().map(|cell| {
                    let spans = if highlighted_lines < MAX_HIGHLIGHT_LINES {
                        highlighted_lines += 1;
                        old_split
                            .as_mut()
                            .map(|hl| hl.highlight_line(&cell.content, &mut scope_cache))
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    HighlightedCell {
                        kind: cell.kind,
                        lineno: cell.lineno,
                        content: SharedString::from(cell.content.clone()),
                        spans,
                        emphasized_ranges: cell.emphasized_ranges.clone(),
                    }
                });

                let right = row.right.as_ref().map(|cell| {
                    let spans = if highlighted_lines < MAX_HIGHLIGHT_LINES {
                        highlighted_lines += 1;
                        new_split
                            .as_mut()
                            .map(|hl| hl.highlight_line(&cell.content, &mut scope_cache))
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    HighlightedCell {
                        kind: cell.kind,
                        lineno: cell.lineno,
                        content: SharedString::from(cell.content.clone()),
                        spans,
                        emphasized_ranges: cell.emphasized_ranges.clone(),
                    }
                });

                split_rows.push(FlatDiffRow::SplitLine {
                    hunk_index,
                    left,
                    right,
                });
            }
        }

        Self {
            inline_rows,
            split_rows,
            inline_hunk_rows,
            split_hunk_rows,
        }
    }

    pub fn rows(&self, mode: DiffMode) -> &[FlatDiffRow] {
        match mode {
            DiffMode::Inline => &self.inline_rows,
            DiffMode::SideBySide => &self.split_rows,
        }
    }

    pub fn hunk_row_indices(&self, mode: DiffMode) -> &[usize] {
        match mode {
            DiffMode::Inline => &self.inline_hunk_rows,
            DiffMode::SideBySide => &self.split_hunk_rows,
        }
    }
}

/// Returns `true` when `doc` is a text diff with at least one hunk and hidden lines exist
/// outside the currently visible hunks (before, between, or after hunks).
pub fn has_hidden_context(doc: &DiffDocument) -> bool {
    let DiffDocument::Text {
        hunks,
        old_line_count,
        new_line_count,
        ..
    } = doc
    else {
        return false;
    };
    if hunks.is_empty() {
        return false;
    }
    let covered_old: u32 = hunks.iter().map(|h| h.old_count).sum();
    let covered_new: u32 = hunks.iter().map(|h| h.new_count).sum();
    covered_old < *old_line_count || covered_new < *new_line_count
}

/// Theme-aware background color for intraline emphasized byte spans, tuned for legibility
/// in both dark and light presets over the base added/deleted row tint.
pub fn intraline_emphasis_bg(kind: DiffLineKind, c: GitVeinColors) -> Option<Hsla> {
    let alpha = if c.is_dark { 0.36 } else { 0.30 };
    match kind {
        DiffLineKind::Added => Some(GitVeinColors::with_alpha(c.success, alpha)),
        DiffLineKind::Deleted => Some(GitVeinColors::with_alpha(c.error, alpha)),
        DiffLineKind::Context => None,
    }
}

fn floor_char_boundary_idx(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary_idx(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

/// Sanitizes byte ranges to sorted, merged, non-empty, UTF-8 char-boundary-aligned ranges
/// within `0..content.len()`.
fn sanitize_emphasized_ranges(content: &str, ranges: &[Range<usize>]) -> Vec<Range<usize>> {
    if content.is_empty() || ranges.is_empty() {
        return Vec::new();
    }
    let len = content.len();
    let mut cleaned: Vec<Range<usize>> = ranges
        .iter()
        .filter_map(|r| {
            if r.start >= r.end || r.start >= len {
                return None;
            }
            let start = floor_char_boundary_idx(content, r.start);
            let end = ceil_char_boundary_idx(content, r.end.min(len));
            (start < end).then_some(start..end)
        })
        .collect();
    cleaned.sort_by_key(|r| (r.start, r.end));

    let mut merged: Vec<Range<usize>> = Vec::with_capacity(cleaned.len());
    for range in cleaned {
        if let Some(last) = merged.last_mut() {
            if last.end >= range.start {
                last.end = last.end.max(range.end);
                continue;
            }
        }
        merged.push(range);
    }
    merged
}

/// Combines `syntect` syntax foreground spans with intraline emphasized byte ranges into
/// sorted, non-overlapping, UTF-8 char-boundary-safe `gpui::HighlightStyle` runs.
///
/// Overlapping syntax and intraline spans are split cleanly at every boundary so syntax
/// foreground colors are preserved underneath the intraline emphasis background.
pub fn build_line_highlight_runs(
    content: &str,
    spans: &[(Range<usize>, &'static str)],
    emphasized_ranges: &[Range<usize>],
    kind: DiffLineKind,
    c: GitVeinColors,
    highlight_theme: Option<&HighlightTheme>,
) -> Vec<(Range<usize>, HighlightStyle)> {
    if content.is_empty() {
        return Vec::new();
    }
    let len = content.len();

    let mut valid_syntax: Vec<(Range<usize>, &'static str)> = spans
        .iter()
        .filter_map(|(r, name)| {
            if r.start < r.end
                && r.end <= len
                && content.is_char_boundary(r.start)
                && content.is_char_boundary(r.end)
            {
                Some((r.clone(), *name))
            } else {
                None
            }
        })
        .collect();
    valid_syntax.sort_by_key(|(r, _)| (r.start, r.end));

    let emphasis_bg = intraline_emphasis_bg(kind, c);
    let valid_emph = if emphasis_bg.is_some() {
        sanitize_emphasized_ranges(content, emphasized_ranges)
    } else {
        Vec::new()
    };

    if valid_syntax.is_empty() && valid_emph.is_empty() {
        return Vec::new();
    }

    // Fast path when there is no intraline emphasis: emit syntax spans directly.
    if valid_emph.is_empty() {
        return valid_syntax
            .into_iter()
            .map(|(range, name)| (range, resolve_highlight_style(name, c, highlight_theme)))
            .collect();
    }

    // Fast path when there are no syntax spans: emit emphasized background runs directly.
    if valid_syntax.is_empty() {
        let style = HighlightStyle {
            background_color: emphasis_bg,
            ..Default::default()
        };
        return valid_emph.into_iter().map(|r| (r, style)).collect();
    }

    let mut boundaries = Vec::with_capacity((valid_syntax.len() + valid_emph.len()) * 2);
    for (r, _) in &valid_syntax {
        boundaries.push(r.start);
        boundaries.push(r.end);
    }
    for r in &valid_emph {
        boundaries.push(r.start);
        boundaries.push(r.end);
    }
    boundaries.sort_unstable();
    boundaries.dedup();

    let mut runs: Vec<(Range<usize>, HighlightStyle)> = Vec::with_capacity(boundaries.len());
    let mut last_key: Option<(Option<&'static str>, bool)> = None;
    let mut syn_idx = 0usize;
    let mut emph_idx = 0usize;

    for pair in boundaries.windows(2) {
        let start = pair[0];
        let end = pair[1];
        if start >= end {
            continue;
        }

        while syn_idx < valid_syntax.len() && valid_syntax[syn_idx].0.end <= start {
            syn_idx += 1;
        }
        let token = valid_syntax
            .get(syn_idx)
            .filter(|(r, _)| r.start <= start && r.end >= end)
            .map(|(_, name)| *name);

        while emph_idx < valid_emph.len() && valid_emph[emph_idx].end <= start {
            emph_idx += 1;
        }
        let is_emph = valid_emph
            .get(emph_idx)
            .is_some_and(|r| r.start <= start && r.end >= end);

        if token.is_none() && !is_emph {
            last_key = None;
            continue;
        }

        let key = (token, is_emph);
        if last_key == Some(key) {
            if let Some((last_range, _)) = runs.last_mut() {
                if last_range.end == start {
                    last_range.end = end;
                    continue;
                }
            }
        }

        let mut style = match token {
            Some(name) => resolve_highlight_style(name, c, highlight_theme),
            None => HighlightStyle::default(),
        };
        if is_emph {
            style.background_color = emphasis_bg;
        }
        runs.push((start..end, style));
        last_key = Some(key);
    }

    runs
}

struct LineHighlighter {
    parser: ParseState,
    scopes: ScopeStack,
}

impl LineHighlighter {
    fn new(syntax: &'static SyntaxReference) -> Self {
        Self {
            parser: ParseState::new(syntax),
            scopes: ScopeStack::new(),
        }
    }

    fn highlight_line(
        &mut self,
        line: &str,
        scope_cache: &mut HashMap<Scope, Option<&'static str>>,
    ) -> LineHighlightSpans {
        if line.is_empty() || line.len() > MAX_HIGHLIGHT_LINE_BYTES {
            return Vec::new();
        }
        let syntaxes = &*SYNTAXES;
        // `extra_newlines()` grammars expect a trailing '\n' to terminate line-scoped constructs
        // such as `//` line comments or `#` comments cleanly.
        let mut with_nl = String::with_capacity(line.len() + 1);
        with_nl.push_str(line);
        with_nl.push('\n');

        let Ok(operations) = self.parser.parse_line(&with_nl, syntaxes) else {
            return Vec::new();
        };

        let line_len = line.len();
        let mut spans: LineHighlightSpans = Vec::new();
        let mut cursor = 0usize;

        let mut push_span = |start: usize, end: usize, scopes: &ScopeStack| {
            let start = start.min(line_len);
            let end = end.min(line_len);
            if start >= end {
                return;
            }
            let name = scopes.scopes.iter().rev().find_map(|scope| {
                *scope_cache
                    .entry(*scope)
                    .or_insert_with(|| semantic_name(*scope))
            });
            if let Some(name) = name {
                match spans.last_mut() {
                    Some((last_range, last_name))
                        if last_range.end == start && *last_name == name =>
                    {
                        last_range.end = end;
                    }
                    _ => spans.push((start..end, name)),
                }
            }
        };

        for (index, op) in operations {
            push_span(cursor, index, &self.scopes);
            let _ = self.scopes.apply(&op);
            cursor = index;
        }
        push_span(cursor, line_len, &self.scopes);
        spans
    }
}

/// Resolves a `syntect` syntax definition for a repository-relative file path.
/// Returns `None` for unknown or plain-text files.
pub fn find_syntax_for_path(path: &str) -> Option<&'static SyntaxReference> {
    let syntaxes = &*SYNTAXES;
    let p = Path::new(path);

    if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
        let lower = ext.to_lowercase();
        if matches!(lower.as_str(), "txt" | "text" | "plain" | "log") {
            return None;
        }
        let mapped = match lower.as_str() {
            "jsonc" | "json5" => "json",
            "mdx" => "md",
            "kts" | "ktm" => "kt",
            "pyi" => "py",
            "cjs" | "mjs" => "js",
            "cts" | "mts" => "ts",
            other => other,
        };
        if let Some(s) = syntaxes
            .find_syntax_by_extension(mapped)
            .or_else(|| syntaxes.find_syntax_by_token(mapped))
            .filter(|s| s.name != "Plain Text")
        {
            return Some(s);
        }
    }

    if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
        let lower = name.to_lowercase();
        let alias = match lower.as_str() {
            "makefile" | "gnumakefile" => Some("Makefile"),
            "dockerfile" | "containerfile" => Some("Dockerfile"),
            "cargo.lock" => Some("toml"),
            ".bashrc" | ".zshrc" | ".profile" | ".bash_profile" => Some("bash"),
            ".gitignore" | ".gitattributes" | ".editorconfig" => Some("ini"),
            _ => None,
        };
        if let Some(tok) = alias {
            if let Some(s) = syntaxes
                .find_syntax_by_token(tok)
                .filter(|s| s.name != "Plain Text")
            {
                return Some(s);
            }
        }
        if let Some(s) = syntaxes
            .find_syntax_by_extension(name)
            .filter(|s| s.name != "Plain Text")
        {
            return Some(s);
        }
    }

    None
}

/// Highlights a single standalone line of code for `path`, useful for testing and previews.
pub fn highlight_single_line(path: &str, line: &str) -> LineHighlightSpans {
    let Some(syntax) = find_syntax_for_path(path) else {
        return Vec::new();
    };
    let mut hl = LineHighlighter::new(syntax);
    let mut cache = HashMap::new();
    hl.highlight_line(line, &mut cache)
}

/// Maps a TextMate scope onto `gpui-component`'s semantic highlight token names.
fn semantic_name(scope: Scope) -> Option<&'static str> {
    let scope = scope.build_string();
    let is = |prefix: &str| {
        scope == prefix
            || scope
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('.'))
    };

    if is("punctuation.definition.string")
        || is("punctuation.definition.comment")
        || is("invalid")
        || is("meta")
        || is("source")
        || is("text")
    {
        return None;
    }

    let name = if is("comment.block.documentation") || is("comment.line.documentation") {
        "comment.doc"
    } else if is("comment") {
        "comment"
    } else if is("constant.character.escape") {
        "string.escape"
    } else if is("string.regexp") {
        "string.regex"
    } else if is("string") {
        "string"
    } else if is("constant.numeric") {
        "number"
    } else if is("constant.language.boolean") {
        "boolean"
    } else if is("constant") || is("support.constant") || is("entity.name.constant") {
        "constant"
    } else if is("keyword.operator") {
        "operator"
    } else if is("keyword.control.import") || is("meta.preprocessor") {
        "preproc"
    } else if is("keyword") || is("storage.modifier") {
        "keyword"
    } else if is("storage.type") {
        if [
            "class",
            "enum",
            "function",
            "impl",
            "interface",
            "module",
            "namespace",
            "struct",
            "trait",
            "type",
            "let",
            "var",
            "const",
        ]
        .iter()
        .any(|word| scope.contains(word))
        {
            "keyword"
        } else {
            "type"
        }
    } else if is("entity.name.function")
        || is("support.function")
        || is("variable.function")
        || is("meta.function-call")
    {
        "function"
    } else if is("entity.name.type")
        || is("entity.name.class")
        || is("entity.name.struct")
        || is("entity.name.enum")
        || is("entity.name.trait")
        || is("entity.name.interface")
        || is("entity.other.inherited-class")
        || is("support.type")
        || is("support.class")
    {
        "type"
    } else if is("entity.name.tag") {
        "tag"
    } else if is("entity.other.attribute-name") {
        "attribute"
    } else if is("entity.name.label") {
        "label"
    } else if is("entity.name.section") || is("markup.heading") {
        "title"
    } else if is("variable.language") {
        "variable.special"
    } else if is("variable.other.member")
        || is("variable.other.property")
        || is("support.variable.property")
        || is("meta.mapping.key")
        || is("support.type.property-name")
    {
        "property"
    } else if is("variable") {
        "variable"
    } else if is("markup.bold") {
        "emphasis.strong"
    } else if is("markup.italic") {
        "emphasis"
    } else if is("markup.underline.link") {
        "link_uri"
    } else if is("markup.raw") {
        "text.literal"
    } else if is("markup.list") {
        "punctuation.list_marker"
    } else if is("punctuation.section") || is("punctuation.definition.block") {
        "punctuation.bracket"
    } else if is("punctuation.separator") || is("punctuation.terminator") {
        "punctuation.delimiter"
    } else if is("punctuation") {
        "punctuation"
    } else {
        return None;
    };

    Some(name)
}

/// Resolves a semantic capture name to a `gpui::HighlightStyle` harmonized with the active
/// `GitVeinColors` preset (all 8 presets × dark/light) and `HighlightTheme` typography.
pub fn resolve_highlight_style(
    name: &str,
    c: GitVeinColors,
    highlight_theme: Option<&HighlightTheme>,
) -> HighlightStyle {
    let mut style = highlight_theme
        .and_then(|ht| ht.style(name))
        .unwrap_or_default();

    // `graph_colors` layout across all 8 presets:
    // [0] blue, [1] green, [2] purple, [3] amber, [4] pink, [5] cyan, [6] orange, [7] sky
    let hex = match name {
        "comment" | "comment.doc" => {
            style.font_style = Some(FontStyle::Italic);
            Some(c.muted_foreground)
        }
        "keyword" | "preproc" => Some(c.graph_colors[2]),
        "string" | "string.regex" | "text.literal" => Some(c.graph_colors[1]),
        "string.escape" => Some(c.graph_colors[5]),
        "number" | "boolean" | "constant" => Some(c.graph_colors[6]),
        "function" => Some(c.graph_colors[0]),
        "type" | "tag" => Some(c.graph_colors[3]),
        "attribute" | "label" | "title" => Some(c.graph_colors[4]),
        "property" | "variable.special" => Some(c.graph_colors[5]),
        "operator" | "link_uri" => Some(c.graph_colors[7]),
        "punctuation"
        | "punctuation.bracket"
        | "punctuation.delimiter"
        | "punctuation.list_marker" => Some(c.muted_foreground),
        "variable" => Some(c.foreground),
        _ => None,
    };

    if let Some(hex) = hex {
        style.color = Some(rgb(hex).into());
    }
    style
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{DARK_COLORS, LIGHT_COLORS};
    use gitvein_git::compute_text_diff;

    #[test]
    fn flatten_inline_and_side_by_side_rows_with_hunk_headers() {
        let old = "fn greet() {\n    let msg = \"hi\";\n    println!(\"{msg}\");\n}\n";
        let new = "fn greet() {\n    let msg = \"hello\";\n    let count = 42;\n    println!(\"{msg} {count}\");\n}\n";
        let doc = compute_text_diff("src/main.rs", old, new);

        let hl = HighlightedDiff::from_document(&doc);

        // Inline: 1 HunkHeader + context + deleted + 2 added + context lines
        assert!(matches!(
            hl.inline_rows.first(),
            Some(FlatDiffRow::HunkHeader { hunk_index: 0, .. })
        ));
        assert!(matches!(
            hl.split_rows.first(),
            Some(FlatDiffRow::HunkHeader { hunk_index: 0, .. })
        ));

        let inline_added = hl
            .inline_rows
            .iter()
            .filter(|r| {
                matches!(
                    r,
                    FlatDiffRow::InlineLine {
                        hunk_index: 0,
                        kind: DiffLineKind::Added,
                        ..
                    }
                )
            })
            .count();
        let inline_deleted = hl
            .inline_rows
            .iter()
            .filter(|r| {
                matches!(
                    r,
                    FlatDiffRow::InlineLine {
                        hunk_index: 0,
                        kind: DiffLineKind::Deleted,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(inline_deleted, 2);
        assert_eq!(inline_added, 3);

        // Side-by-Side should align deleted & added lines on the same row and pad the extra added line
        let split_lines: Vec<_> = hl
            .split_rows
            .iter()
            .filter_map(|r| match r {
                FlatDiffRow::SplitLine {
                    hunk_index: 0,
                    left,
                    right,
                } => Some((left, right)),
                _ => None,
            })
            .collect();
        assert!(!split_lines.is_empty());
        assert!(
            split_lines
                .iter()
                .any(|(l, r)| l.is_none()
                    && r.as_ref().is_some_and(|c| c.kind == DiffLineKind::Added)),
            "expected a right-only added row in SideBySide view"
        );
        // Verify syntax highlighting ran on Rust diff lines
        assert!(
            hl.inline_rows.iter().any(|r| match r {
                FlatDiffRow::InlineLine { spans, .. } =>
                    spans.iter().any(|(_, name)| *name == "keyword"),
                _ => false,
            }),
            "expected Rust keyword spans in highlighted inline diff"
        );
        assert!(
            split_lines.iter().any(|(_, right)| {
                right
                    .as_ref()
                    .is_some_and(|cell| cell.spans.iter().any(|(_, name)| *name == "number"))
            }),
            "expected Rust numeric literal span in highlighted split diff"
        );
    }

    #[test]
    fn extract_diff_code_line_preserves_indentation_across_kinds() {
        assert_eq!(
            extract_diff_code_line(DiffLineKind::Added, "    let x = 1;"),
            "    let x = 1;"
        );
        assert_eq!(
            extract_diff_code_line(DiffLineKind::Deleted, "  old_call();"),
            "  old_call();"
        );
        assert_eq!(
            extract_diff_code_line(DiffLineKind::Context, "        nested();"),
            "        nested();"
        );
        assert_eq!(
            extract_diff_code_line(DiffLineKind::Added, "+leading_plus"),
            "+leading_plus"
        );
        assert_eq!(extract_diff_code_line(DiffLineKind::Context, ""), "");
    }

    #[test]
    fn multi_hunk_diff_tracks_distinct_hunk_indices() {
        let mut old_lines: Vec<String> = (1..=30).map(|i| format!("let line_{i} = {i};")).collect();
        let mut new_lines = old_lines.clone();
        new_lines[1] = "let line_2 = 200;".to_string();
        new_lines[27] = "let line_28 = 2800;".to_string();
        old_lines.push(String::new());
        new_lines.push(String::new());

        let doc = compute_text_diff("src/multi.rs", &old_lines.join("\n"), &new_lines.join("\n"));
        let hl = HighlightedDiff::from_document(&doc);

        let inline_hunks: Vec<usize> = hl
            .inline_rows
            .iter()
            .filter_map(|r| match r {
                FlatDiffRow::HunkHeader { hunk_index, .. } => Some(*hunk_index),
                _ => None,
            })
            .collect();
        assert_eq!(inline_hunks, vec![0, 1]);

        let split_hunks: Vec<usize> = hl
            .split_rows
            .iter()
            .filter_map(|r| match r {
                FlatDiffRow::HunkHeader { hunk_index, .. } => Some(*hunk_index),
                _ => None,
            })
            .collect();
        assert_eq!(split_hunks, vec![0, 1]);

        assert!(hl.inline_rows.iter().any(|r| matches!(
            r,
            FlatDiffRow::InlineLine {
                hunk_index: 1,
                kind: DiffLineKind::Added,
                new_lineno: Some(28),
                ..
            }
        )));
    }

    #[test]
    fn non_text_and_empty_diff_documents_flatten_to_empty_rows() {
        let bin = DiffDocument::Binary {
            path: "logo.png".into(),
            size_bytes: Some(4096),
        };
        let hl_bin = HighlightedDiff::from_document(&bin);
        assert!(hl_bin.inline_rows.is_empty());
        assert!(hl_bin.split_rows.is_empty());

        let big = DiffDocument::TooLarge {
            path: "dump.sql".into(),
            size_bytes: 10_000_000,
            limit_bytes: 2_000_000,
        };
        let hl_big = HighlightedDiff::from_document(&big);
        assert!(hl_big.inline_rows.is_empty());
        assert!(hl_big.split_rows.is_empty());

        let empty = compute_text_diff("src/lib.rs", "let a = 1;\n", "let a = 1;\n");
        let hl_empty = HighlightedDiff::from_document(&empty);
        assert!(hl_empty.inline_rows.is_empty());
        assert!(hl_empty.split_rows.is_empty());
    }

    #[test]
    fn syntect_highlights_rust_json_and_skips_plain_text() {
        // Rust
        let rust_line = "pub fn answer(x: usize) -> usize { 42 } // comment";
        let rust_spans = highlight_single_line("src/lib.rs", rust_line);
        let rust_tokens: Vec<(&str, &str)> = rust_spans
            .iter()
            .map(|(r, name)| (*name, &rust_line[r.clone()]))
            .collect();
        assert!(
            rust_tokens.contains(&("keyword", "fn")),
            "expected keyword `fn` in {rust_tokens:?}"
        );
        assert!(
            rust_tokens.contains(&("number", "42")),
            "expected number `42` in {rust_tokens:?}"
        );
        assert!(
            rust_tokens
                .iter()
                .any(|(name, text)| *name == "comment" && text.contains("comment")),
            "expected comment span in {rust_tokens:?}"
        );

        // JSON
        let json_line = r#"  "enabled": true, "count": 7"#;
        let json_spans = highlight_single_line("config.json", json_line);
        let json_tokens: Vec<(&str, &str)> = json_spans
            .iter()
            .map(|(r, name)| (*name, &json_line[r.clone()]))
            .collect();
        assert!(
            json_tokens.contains(&("string", "\"enabled\"")),
            "expected JSON string key in {json_tokens:?}"
        );
        assert!(
            json_tokens
                .iter()
                .any(|(name, text)| matches!(*name, "boolean" | "constant") && *text == "true"),
            "expected JSON boolean/constant `true` span in {json_tokens:?}"
        );
        assert!(
            json_tokens.contains(&("number", "7")),
            "expected JSON number `7` span in {json_tokens:?}"
        );

        // Plain text should not produce syntax spans
        let plain_spans = highlight_single_line("notes.txt", "fn main() { let x = 42; }");
        assert!(plain_spans.is_empty());
        assert!(find_syntax_for_path("notes.txt").is_none());
    }

    #[test]
    fn resolve_highlight_style_produces_visible_colors_in_dark_and_light() {
        for colors in [DARK_COLORS, LIGHT_COLORS] {
            for token in ["keyword", "string", "number", "comment", "function", "type"] {
                let style = resolve_highlight_style(token, colors, None);
                assert!(
                    style.color.is_some(),
                    "expected resolved color for token `{token}`"
                );
            }
            let comment = resolve_highlight_style("comment", colors, None);
            assert_eq!(comment.font_style, Some(FontStyle::Italic));
        }
    }

    #[test]
    fn intraline_and_syntect_span_intersection_splits_cleanly() {
        let line = "let greeting = \"hello_world\";";
        let syntax_spans = vec![(0..3, "keyword"), (15..28, "string")];
        // Intraline emphasis covers "world" inside the string literal (22..27) and overlaps outside
        let emphasized = vec![1..2, 22..27];

        for colors in [DARK_COLORS, LIGHT_COLORS] {
            let runs = build_line_highlight_runs(
                line,
                &syntax_spans,
                &emphasized,
                DiffLineKind::Added,
                colors,
                None,
            );
            let expected_bg = intraline_emphasis_bg(DiffLineKind::Added, colors);
            assert!(expected_bg.is_some());

            // Verify sorted, non-overlapping, valid UTF-8 boundaries
            for w in runs.windows(2) {
                assert!(w[0].0.end <= w[1].0.start);
            }
            for (r, _) in &runs {
                assert!(r.start < r.end && r.end <= line.len());
                assert!(line.is_char_boundary(r.start));
                assert!(line.is_char_boundary(r.end));
            }

            // "let" split into 0..1 (keyword, no bg), 1..2 (keyword + bg), 2..3 (keyword, no bg)
            let kw_color = resolve_highlight_style("keyword", colors, None).color;
            let str_color = resolve_highlight_style("string", colors, None).color;
            assert!(runs.iter().any(|(r, st)| *r == (0..1)
                && st.color == kw_color
                && st.background_color.is_none()));
            assert!(runs.iter().any(|(r, st)| *r == (1..2)
                && st.color == kw_color
                && st.background_color == expected_bg));
            assert!(runs.iter().any(|(r, st)| *r == (2..3)
                && st.color == kw_color
                && st.background_color.is_none()));

            // String split into 15..22 (string, no bg), 22..27 (string + bg), 27..28 (string, no bg)
            assert!(runs.iter().any(|(r, st)| *r == (15..22)
                && st.color == str_color
                && st.background_color.is_none()));
            assert!(runs.iter().any(|(r, st)| *r == (22..27)
                && st.color == str_color
                && st.background_color == expected_bg));
            assert!(runs.iter().any(|(r, st)| *r == (27..28)
                && st.color == str_color
                && st.background_color.is_none()));
        }
    }

    #[test]
    fn intraline_span_merging_handles_utf8_cjk_emoji_and_bad_boundaries() {
        let line = "let msg = \"你好🚀世界\";";
        let hi_start = line.find("你好").unwrap();
        let emoji_start = line.find("🚀").unwrap();
        let world_end = line.find("世界").unwrap() + "世界".len();
        let syntax_spans = highlight_single_line("src/lib.rs", line);

        // Intentionally pass misaligned mid-character byte offsets + out-of-bounds end
        let bad_emphasized = vec![
            (hi_start + 1)..(emoji_start + 2),
            emoji_start..(world_end + 99),
        ];
        let runs = build_line_highlight_runs(
            line,
            &syntax_spans,
            &bad_emphasized,
            DiffLineKind::Deleted,
            DARK_COLORS,
            None,
        );
        assert!(!runs.is_empty());
        for (r, _) in &runs {
            assert!(r.start < r.end && r.end <= line.len());
            assert!(line.is_char_boundary(r.start));
            assert!(line.is_char_boundary(r.end));
            // Must be sliceable without panic
            let _ = &line[r.clone()];
        }
        assert!(runs.iter().any(|(_, st)| st.background_color.is_some()));

        // Context lines never receive intraline emphasis backgrounds
        let ctx_range = hi_start..world_end;
        let ctx_runs = build_line_highlight_runs(
            line,
            &[],
            std::slice::from_ref(&ctx_range),
            DiffLineKind::Context,
            DARK_COLORS,
            None,
        );
        assert!(ctx_runs.is_empty());
    }

    #[test]
    fn highlighted_diff_propagates_emphasized_ranges_and_maps_hunk_row_indices() {
        use gitvein_git::compute_text_diff_with_context;

        let mut old_lines: Vec<String> = (1..=30).map(|i| format!("let val_{i} = {i};")).collect();
        let mut new_lines = old_lines.clone();
        new_lines[2] = "let val_3 = 300;".to_string();
        new_lines[26] = "let val_27 = 2700;".to_string();
        old_lines.push(String::new());
        new_lines.push(String::new());

        let doc = compute_text_diff("src/calc.rs", &old_lines.join("\n"), &new_lines.join("\n"));
        assert!(has_hidden_context(&doc));

        let hl = HighlightedDiff::from_document(&doc);

        // Verify hunk_row_indices point directly to HunkHeader rows in both Inline and SideBySide
        for mode in [DiffMode::Inline, DiffMode::SideBySide] {
            let indices = hl.hunk_row_indices(mode);
            let rows = hl.rows(mode);
            assert_eq!(indices.len(), 2);
            for (expected_hunk, &row_idx) in indices.iter().enumerate() {
                assert!(
                    matches!(
                        rows.get(row_idx),
                        Some(FlatDiffRow::HunkHeader { hunk_index, .. }) if *hunk_index == expected_hunk
                    ),
                    "mode {mode:?}: expected HunkHeader({expected_hunk}) at row {row_idx}"
                );
            }
        }
        // Inline and SideBySide have different row offsets for hunk 1 because deleted+added pair on one split row
        assert_ne!(
            hl.hunk_row_indices(DiffMode::Inline)[1],
            hl.hunk_row_indices(DiffMode::SideBySide)[1]
        );

        // Intraline emphasized_ranges propagated into both InlineLine and SplitLine cells
        assert!(hl.inline_rows.iter().any(|r| matches!(
            r,
            FlatDiffRow::InlineLine {
                kind: DiffLineKind::Added,
                emphasized_ranges,
                ..
            } if !emphasized_ranges.is_empty()
        )));
        assert!(hl.split_rows.iter().any(|r| matches!(
            r,
            FlatDiffRow::SplitLine {
                left: Some(left),
                right: Some(right),
                ..
            } if !left.emphasized_ranges.is_empty() && !right.emphasized_ranges.is_empty()
        )));

        // Full context expansion removes hidden context
        let expanded = compute_text_diff_with_context(
            "src/calc.rs",
            &old_lines.join("\n"),
            &new_lines.join("\n"),
            usize::MAX,
        );
        assert!(!has_hidden_context(&expanded));
    }
}
