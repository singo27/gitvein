//! Ripgrep-powered workspace content search & replace (`Ctrl+Shift+F`)
//! and `nucleo`-powered fuzzy file quick-open (`Ctrl+P`).

use std::collections::HashSet;
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use grep_matcher::Matcher as GrepMatcher;
use grep_regex::RegexMatcherBuilder;
use grep_searcher::sinks::UTF8;
use grep_searcher::{BinaryDetection, SearcherBuilder};
use ignore::overrides::OverrideBuilder;
use ignore::{WalkBuilder, WalkState};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config as NucleoConfig, Matcher as NucleoMatcher, Utf32Str};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use gitvein_workspace::{resolve_repo_for_path, DiscoveredRepo, RepoId};

pub const DEFAULT_MAX_MATCHES: usize = 5_000;
pub const DEFAULT_MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_PREVIEW_CHARS: usize = 240;

#[derive(Debug, Error)]
pub enum SearchError {
    #[error("invalid regex pattern: {0}")]
    InvalidRegex(String),
    #[error("invalid glob filter: {0}")]
    InvalidGlob(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentSearchQuery {
    pub pattern: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub use_regex: bool,
    pub include_globs: String,
    pub exclude_globs: String,
    pub max_matches: usize,
    pub max_file_bytes: u64,
}

impl Default for ContentSearchQuery {
    fn default() -> Self {
        Self {
            pattern: String::new(),
            case_sensitive: false,
            whole_word: false,
            use_regex: false,
            include_globs: String::new(),
            exclude_globs: String::new(),
            max_matches: DEFAULT_MAX_MATCHES,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineMatch {
    /// 1-based line number.
    pub line_number: usize,
    /// Excerpted line preview (UTF-8 safe, capped around `MAX_PREVIEW_CHARS`).
    pub line_preview: String,
    /// UTF-8 byte ranges within `line_preview` to highlight.
    pub highlight_ranges: Vec<Range<usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSearchGroup {
    pub path: PathBuf,
    pub relative_path: String,
    pub file_name: String,
    pub repo_id: Option<RepoId>,
    pub matches: Vec<LineMatch>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ContentSearchResult {
    pub groups: Vec<FileSearchGroup>,
    pub total_matches: usize,
    pub truncated: bool,
    pub cancelled: bool,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplaceSummary {
    pub files_modified: usize,
    pub replacements: usize,
    pub failed_files: Vec<(PathBuf, String)>,
}

/// Runs a parallel ripgrep-based content search across `roots` with real-time `generation` cancellation.
pub fn search_workspace_content(
    roots: &[PathBuf],
    repos: &[DiscoveredRepo],
    exclude_dirs: &[String],
    query: &ContentSearchQuery,
    generation_counter: &Arc<AtomicU64>,
    my_generation: u64,
) -> Result<ContentSearchResult, SearchError> {
    let start = Instant::now();
    if query.pattern.is_empty() || roots.is_empty() {
        return Ok(ContentSearchResult::default());
    }

    let matcher = RegexMatcherBuilder::new()
        .case_insensitive(!query.case_sensitive)
        .word(query.whole_word)
        .fixed_strings(!query.use_regex)
        .build(&query.pattern)
        .map_err(|e| SearchError::InvalidRegex(e.to_string()))?;

    let exclude_set: Arc<HashSet<String>> = Arc::new(
        exclude_dirs
            .iter()
            .cloned()
            .chain(std::iter::once(".git".to_string()))
            .collect(),
    );

    let max_matches = query.max_matches.max(1);
    let max_file_bytes = query.max_file_bytes;
    let total_matches = Arc::new(AtomicUsize::new(0));
    let truncated = Arc::new(AtomicBool::new(false));
    let cancelled = Arc::new(AtomicBool::new(false));
    let groups_acc: Arc<Mutex<Vec<FileSearchGroup>>> = Arc::new(Mutex::new(Vec::new()));

    for root in roots {
        if generation_counter.load(Ordering::Relaxed) != my_generation {
            cancelled.store(true, Ordering::Relaxed);
            break;
        }
        if !root.exists() {
            continue;
        }

        let overrides = build_overrides(root, &query.include_globs, &query.exclude_globs)?;
        let mut walk_builder = WalkBuilder::new(root);
        walk_builder
            .hidden(false)
            .git_ignore(true)
            .git_global(true)
            .git_exclude(true)
            .max_filesize(Some(max_file_bytes))
            .overrides(overrides);

        let exclude_for_filter = Arc::clone(&exclude_set);
        walk_builder.filter_entry(move |entry| {
            if entry.depth() == 0 {
                return true;
            }
            let name = entry.file_name().to_string_lossy();
            if name == ".git" {
                return false;
            }
            if entry.file_type().is_some_and(|ft| ft.is_dir())
                && exclude_for_filter.contains(name.as_ref())
            {
                return false;
            }
            true
        });

        let walker = walk_builder.build_parallel();
        let root_clone = root.clone();
        let repos_arc = Arc::new(repos.to_vec());

        walker.run(|| {
            let matcher = matcher.clone();
            let mut searcher = SearcherBuilder::new()
                .binary_detection(BinaryDetection::quit(b'\x00'))
                .line_number(true)
                .build();
            let gen_counter = Arc::clone(generation_counter);
            let total_matches = Arc::clone(&total_matches);
            let truncated = Arc::clone(&truncated);
            let cancelled = Arc::clone(&cancelled);
            let groups_acc = Arc::clone(&groups_acc);
            let root_ref = root_clone.clone();
            let repos_ref = Arc::clone(&repos_arc);

            Box::new(move |entry_res| {
                if gen_counter.load(Ordering::Relaxed) != my_generation {
                    cancelled.store(true, Ordering::Relaxed);
                    return WalkState::Quit;
                }
                if total_matches.load(Ordering::Relaxed) >= max_matches {
                    truncated.store(true, Ordering::Relaxed);
                    return WalkState::Quit;
                }

                let Ok(entry) = entry_res else {
                    return WalkState::Continue;
                };
                if !entry.file_type().is_some_and(|ft| ft.is_file()) {
                    return WalkState::Continue;
                }

                let path = entry.path().to_path_buf();
                let mut file_matches: Vec<LineMatch> = Vec::new();
                let mut file_hit_count = 0usize;

                let _ = searcher.search_path(
                    &matcher,
                    &path,
                    UTF8(|lnum, line| {
                        if gen_counter.load(Ordering::Relaxed) != my_generation {
                            cancelled.store(true, Ordering::Relaxed);
                            return Ok(false);
                        }
                        let trimmed = line.trim_end_matches(['\r', '\n']);
                        let mut raw_ranges = Vec::new();
                        let _ = matcher.find_iter(trimmed.as_bytes(), |m| {
                            raw_ranges.push(m.start()..m.end());
                            raw_ranges.len() < 64
                        });
                        if raw_ranges.is_empty() {
                            return Ok(true);
                        }

                        let (preview, adj_ranges) =
                            excerpt_line_utf8_safe(trimmed, &raw_ranges, MAX_PREVIEW_CHARS);
                        file_hit_count += raw_ranges.len();
                        file_matches.push(LineMatch {
                            line_number: lnum as usize,
                            line_preview: preview,
                            highlight_ranges: adj_ranges,
                        });

                        let prev = total_matches.fetch_add(raw_ranges.len(), Ordering::Relaxed);
                        if prev + raw_ranges.len() >= max_matches {
                            truncated.store(true, Ordering::Relaxed);
                            return Ok(false);
                        }
                        Ok(true)
                    }),
                );

                if !file_matches.is_empty() && file_hit_count > 0 {
                    let relative_path = path
                        .strip_prefix(&root_ref)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    let file_name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| relative_path.clone());
                    let repo_id = resolve_repo_for_path(&repos_ref, &path);
                    groups_acc.lock().push(FileSearchGroup {
                        path,
                        relative_path,
                        file_name,
                        repo_id,
                        matches: file_matches,
                    });
                }

                WalkState::Continue
            })
        });
    }

    let mut groups = Arc::try_unwrap(groups_acc)
        .map(|m| m.into_inner())
        .unwrap_or_else(|arc| arc.lock().clone());
    groups.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));

    Ok(ContentSearchResult {
        groups,
        total_matches: total_matches.load(Ordering::Relaxed),
        truncated: truncated.load(Ordering::Relaxed),
        cancelled: cancelled.load(Ordering::Relaxed),
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

/// Performs safe regex/literal replacement across the given file paths (skipping `open_dirty_paths`,
/// which the UI updates in-memory so Undo is preserved). Resolves symlinks before writing.
pub fn replace_in_files(
    paths: &[PathBuf],
    open_dirty_paths: &HashSet<PathBuf>,
    query: &ContentSearchQuery,
    replacement: &str,
) -> Result<ReplaceSummary, SearchError> {
    if query.pattern.is_empty() {
        return Ok(ReplaceSummary::default());
    }
    let re = build_replace_regex(query)?;
    let mut summary = ReplaceSummary::default();

    for path in paths {
        let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.clone());
        if open_dirty_paths.contains(&canonical) || open_dirty_paths.contains(path) {
            continue;
        }
        let bytes = match fs::read(&canonical) {
            Ok(b) => b,
            Err(e) => {
                summary.failed_files.push((path.clone(), e.to_string()));
                continue;
            }
        };
        if bytes[..bytes.len().min(8000)].contains(&0) {
            continue;
        }
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };

        let count = re.find_iter(&text).count();
        if count == 0 {
            continue;
        }
        let replaced = if query.use_regex {
            re.replace_all(&text, replacement)
        } else {
            re.replace_all(&text, regex::NoExpand(replacement))
        };

        match write_preserving_symlink(&canonical, replaced.as_bytes()) {
            Ok(()) => {
                summary.files_modified += 1;
                summary.replacements += count;
            }
            Err(e) => {
                summary.failed_files.push((path.clone(), e.to_string()));
            }
        }
    }

    Ok(summary)
}

/// Builds a `regex::Regex` matching the exact options of `ContentSearchQuery`
/// (also useful for in-memory replacement of open dirty buffers).
pub fn build_replace_regex(query: &ContentSearchQuery) -> Result<regex::Regex, SearchError> {
    let mut pattern = if query.use_regex {
        query.pattern.clone()
    } else {
        regex::escape(&query.pattern)
    };
    if query.whole_word {
        pattern = format!(r"\b(?:{pattern})\b");
    }
    regex::RegexBuilder::new(&pattern)
        .case_insensitive(!query.case_sensitive)
        .build()
        .map_err(|e| SearchError::InvalidRegex(e.to_string()))
}

fn write_preserving_symlink(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let real_target = match fs::symlink_metadata(target) {
        Ok(meta) if meta.file_type().is_symlink() => {
            fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf())
        }
        _ => target.to_path_buf(),
    };
    fs::write(&real_target, bytes)
}

fn build_overrides(
    root: &Path,
    include_globs: &str,
    exclude_globs: &str,
) -> Result<ignore::overrides::Override, SearchError> {
    let mut builder = OverrideBuilder::new(root);
    for raw in include_globs
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let glob = normalize_user_glob(raw);
        builder
            .add(&glob)
            .map_err(|e| SearchError::InvalidGlob(e.to_string()))?;
    }
    for raw in exclude_globs
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let glob = normalize_user_glob(raw);
        builder
            .add(&format!("!{glob}"))
            .map_err(|e| SearchError::InvalidGlob(e.to_string()))?;
    }
    builder
        .build()
        .map_err(|e| SearchError::InvalidGlob(e.to_string()))
}

fn normalize_user_glob(raw: &str) -> String {
    if raw.ends_with('/') {
        format!("{raw}**")
    } else if !raw.contains('/') && !raw.contains('*') && !raw.contains('?') {
        format!("**/*{raw}*")
    } else {
        raw.to_string()
    }
}

/// Safely excerpts a potentially huge minified line around its first match, guaranteeing
/// valid UTF-8 character boundaries and accurate `highlight_ranges` within the returned string.
pub fn excerpt_line_utf8_safe(
    line: &str,
    ranges: &[Range<usize>],
    max_chars: usize,
) -> (String, Vec<Range<usize>>) {
    let trimmed_leading_bytes = line.len() - line.trim_start().len();
    let trimmed = &line[trimmed_leading_bytes..];

    let shifted: Vec<Range<usize>> = ranges
        .iter()
        .filter_map(|r| {
            let s = r.start.saturating_sub(trimmed_leading_bytes);
            let e = r.end.saturating_sub(trimmed_leading_bytes);
            (s < e && e <= trimmed.len()).then_some(s..e)
        })
        .collect();

    if trimmed.chars().count() <= max_chars {
        return (trimmed.to_string(), shifted);
    }

    let first_start = shifted.first().map_or(0, |r| r.start);
    let char_indices: Vec<(usize, char)> = trimmed.char_indices().collect();
    let first_char_pos = char_indices
        .binary_search_by_key(&first_start, |(b, _)| *b)
        .unwrap_or_else(|i| i.saturating_sub(1));

    let lead_context = max_chars / 4;
    let start_char = first_char_pos.saturating_sub(lead_context);
    let end_char = (start_char + max_chars).min(char_indices.len());

    let start_byte = char_indices
        .get(start_char)
        .map_or(0, |(b, _)| *b);
    let end_byte = char_indices
        .get(end_char)
        .map_or(trimmed.len(), |(b, _)| *b);

    let prefix = if start_char > 0 { "…" } else { "" };
    let suffix = if end_char < char_indices.len() { "…" } else { "" };
    let prefix_len = prefix.len();
    let snippet = &trimmed[start_byte..end_byte];
    let preview = format!("{prefix}{snippet}{suffix}");

    let adjusted: Vec<Range<usize>> = shifted
        .into_iter()
        .filter_map(|r| {
            if r.end <= start_byte || r.start >= end_byte {
                return None;
            }
            let s = r.start.max(start_byte) - start_byte + prefix_len;
            let e = r.end.min(end_byte) - start_byte + prefix_len;
            (s < e && preview.is_char_boundary(s) && preview.is_char_boundary(e)).then_some(s..e)
        })
        .collect();

    (preview, adjusted)
}

/* ---------- Quick Open File Index (`Ctrl+P`, nucleo-matcher) ---------- */

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedFile {
    pub path: PathBuf,
    pub rel_path: String,
    pub file_name: String,
    pub repo_id: Option<RepoId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickOpenMatch {
    pub file: IndexedFile,
    pub score: u32,
}

/// Builds the workspace file index for `Ctrl+P`, respecting `exclude_dirs` and `.gitignore`
/// while including non-Git shared workspace documentation.
pub fn build_file_index(
    roots: &[PathBuf],
    repos: &[DiscoveredRepo],
    exclude_dirs: &[String],
    max_files: usize,
) -> Vec<IndexedFile> {
    let exclude_set: HashSet<String> = exclude_dirs
        .iter()
        .cloned()
        .chain(std::iter::once(".git".to_string()))
        .collect();
    let mut files = Vec::new();
    let mut seen = HashSet::new();

    for root in roots {
        if !root.exists() {
            continue;
        }
        let mut wb = WalkBuilder::new(root);
        wb.hidden(false)
            .git_ignore(true)
            .git_global(true)
            .git_exclude(true);
        let excl = exclude_set.clone();
        wb.filter_entry(move |entry| {
            if entry.depth() == 0 {
                return true;
            }
            let name = entry.file_name().to_string_lossy();
            if name == ".git" {
                return false;
            }
            if entry.file_type().is_some_and(|ft| ft.is_dir()) && excl.contains(name.as_ref()) {
                return false;
            }
            true
        });

        for entry in wb.build().flatten() {
            if !entry.file_type().is_some_and(|ft| ft.is_file()) {
                continue;
            }
            let path = entry.path().to_path_buf();
            if !seen.insert(path.clone()) {
                continue;
            }
            let rel_path = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| rel_path.clone());
            let repo_id = resolve_repo_for_path(repos, &path);
            files.push(IndexedFile {
                path,
                rel_path,
                file_name,
                repo_id,
            });
            if files.len() >= max_files {
                break;
            }
        }
    }

    files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    files
}

/// Fuzzy-ranks `files` against `query` using `nucleo-matcher` and returns up to `limit` hits.
pub fn fuzzy_search_files(
    files: &[IndexedFile],
    query: &str,
    limit: usize,
) -> Vec<QuickOpenMatch> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return files
            .iter()
            .take(limit)
            .map(|f| QuickOpenMatch {
                file: f.clone(),
                score: 0,
            })
            .collect();
    }

    let mut matcher = NucleoMatcher::new(NucleoConfig::DEFAULT.match_paths());
    let pattern = Pattern::parse(trimmed, CaseMatching::Smart, Normalization::Smart);
    let mut buf = Vec::new();
    let mut scored: Vec<QuickOpenMatch> = Vec::new();

    for file in files {
        let haystack = Utf32Str::new(&file.rel_path, &mut buf);
        if let Some(score) = pattern.score(haystack, &mut matcher) {
            scored.push(QuickOpenMatch {
                file: file.clone(),
                score,
            });
        }
    }

    scored.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.file.rel_path.len().cmp(&b.file.rel_path.len()))
            .then_with(|| a.file.rel_path.cmp(&b.file.rel_path))
    });
    scored.truncate(limit);
    scored
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use gitvein_config::ResolvedRoot;
    use gitvein_workspace::discover_workspace_repos;

    #[test]
    fn content_search_case_word_regex_options() {
        let dir = tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        fs::write(
            root.join("sample.rs"),
            "fn batch_upsert() {}\nfn BatchUpsert() {}\nlet batch = 1;\n",
        )
        .unwrap();

        let gen = Arc::new(AtomicU64::new(1));

        // Case-insensitive literal
        let res = search_workspace_content(
            std::slice::from_ref(&root),
            &[],
            &[],
            &ContentSearchQuery {
                pattern: "batch".into(),
                ..Default::default()
            },
            &gen,
            1,
        )
        .unwrap();
        assert_eq!(res.total_matches, 3);

        // Case-sensitive
        let res = search_workspace_content(
            std::slice::from_ref(&root),
            &[],
            &[],
            &ContentSearchQuery {
                pattern: "Batch".into(),
                case_sensitive: true,
                ..Default::default()
            },
            &gen,
            1,
        )
        .unwrap();
        assert_eq!(res.total_matches, 1);

        // Whole word
        let res = search_workspace_content(
            std::slice::from_ref(&root),
            &[],
            &[],
            &ContentSearchQuery {
                pattern: "batch".into(),
                whole_word: true,
                ..Default::default()
            },
            &gen,
            1,
        )
        .unwrap();
        assert_eq!(res.total_matches, 1);
        assert_eq!(res.groups[0].matches[0].line_number, 3);

        // Regex
        let res = search_workspace_content(
            std::slice::from_ref(&root),
            &[],
            &[],
            &ContentSearchQuery {
                pattern: r"fn\s+\w+Upsert".into(),
                use_regex: true,
                case_sensitive: true,
                ..Default::default()
            },
            &gen,
            1,
        )
        .unwrap();
        assert_eq!(res.total_matches, 1);

        // Invalid regex returns SearchError::InvalidRegex
        let err = search_workspace_content(
            &[root],
            &[],
            &[],
            &ContentSearchQuery {
                pattern: "[unclosed".into(),
                use_regex: true,
                ..Default::default()
            },
            &gen,
            1,
        )
        .unwrap_err();
        assert!(matches!(err, SearchError::InvalidRegex(_)));
    }

    #[test]
    fn content_search_skips_binary_and_excluded_dirs() {
        let dir = tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(root.join("target/debug")).unwrap();
        fs::write(root.join("node_modules/pkg/a.js"), "needle here\n").unwrap();
        fs::write(root.join("target/debug/out.txt"), "needle here\n").unwrap();
        fs::write(root.join("bin.dat"), b"needle\0binary\x01data").unwrap();
        fs::write(root.join("src.rs"), "let x = \"needle\";\n").unwrap();

        let gen = Arc::new(AtomicU64::new(1));
        let res = search_workspace_content(
            &[root],
            &[],
            &["node_modules".into(), "target".into()],
            &ContentSearchQuery {
                pattern: "needle".into(),
                ..Default::default()
            },
            &gen,
            1,
        )
        .unwrap();
        assert_eq!(res.groups.len(), 1);
        assert_eq!(res.groups[0].file_name, "src.rs");
    }

    #[test]
    fn content_search_respects_include_exclude_globs_and_truncation() {
        let dir = tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        fs::write(root.join("a.rs"), "hit\nhit\nhit\nhit\n").unwrap();
        fs::write(root.join("b.md"), "hit\nhit\n").unwrap();

        let gen = Arc::new(AtomicU64::new(1));
        let res = search_workspace_content(
            std::slice::from_ref(&root),
            &[],
            &[],
            &ContentSearchQuery {
                pattern: "hit".into(),
                include_globs: "*.rs".into(),
                max_matches: 2,
                ..Default::default()
            },
            &gen,
            1,
        )
        .unwrap();
        assert_eq!(res.groups.len(), 1);
        assert_eq!(res.groups[0].file_name, "a.rs");
        assert!(res.truncated);
        assert!(res.total_matches >= 2);

        // Stale generation cancels immediately
        gen.store(2, Ordering::SeqCst);
        let cancelled = search_workspace_content(
            &[root],
            &[],
            &[],
            &ContentSearchQuery {
                pattern: "hit".into(),
                ..Default::default()
            },
            &gen,
            1,
        )
        .unwrap();
        assert!(cancelled.cancelled);
        assert_eq!(cancelled.total_matches, 0);
    }

    #[test]
    fn content_search_long_minified_line_excerpt() {
        // 50KB line with multi-byte UTF-8 characters surrounding the match
        let prefix = "中文填充".repeat(3000);
        let suffix = "结束内容".repeat(3000);
        let line = format!("{prefix}TARGET_TOKEN{suffix}");
        let start = line.find("TARGET_TOKEN").unwrap();
        let end = start + "TARGET_TOKEN".len();

        let span = start..end;
        let (preview, ranges) =
            excerpt_line_utf8_safe(&line, std::slice::from_ref(&span), MAX_PREVIEW_CHARS);
        assert!(preview.chars().count() <= MAX_PREVIEW_CHARS + 2);
        assert_eq!(ranges.len(), 1);
        assert_eq!(&preview[ranges[0].clone()], "TARGET_TOKEN");
    }

    #[test]
    fn quick_open_fuzzy_ranking() {
        let dir = tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        fs::create_dir_all(root.join("fusion-server/.git")).unwrap();
        fs::write(root.join("fusion-server/.git/HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::create_dir_all(root.join("fusion-server/src")).unwrap();
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(root.join("fusion-server/src/auth.rs"), "pub fn auth() {}").unwrap();
        fs::write(root.join("fusion-server/src/order.rs"), "pub fn order() {}").unwrap();
        fs::write(root.join("docs/architecture.md"), "# Arch").unwrap();

        let disc = discover_workspace_repos(
            &[ResolvedRoot {
                path: root.clone(),
                display_name: "fusion".into(),
            }],
            4,
            4000,
            false,
            &[],
        );
        let index = build_file_index(&[root], &disc.repos, &[], 50_000);
        assert_eq!(index.len(), 3);
        assert!(index.iter().any(|f| f.rel_path == "docs/architecture.md" && f.repo_id.is_none()));

        let hits = fuzzy_search_files(&index, "fus/auth", 10);
        assert!(!hits.is_empty());
        assert_eq!(hits[0].file.rel_path, "fusion-server/src/auth.rs");
        assert!(hits[0].file.repo_id.is_some());
    }

    #[test]
    #[ignore = "local benchmark against ~/Share/repo/e-commerce/fusion"]
    fn real_content_search_benchmark_on_fusion() {
        let home = std::env::var("HOME").unwrap();
        let fusion = PathBuf::from(home).join("Share/repo/e-commerce/fusion");
        if !fusion.exists() {
            return;
        }
        let excludes = vec![
            "node_modules".into(),
            "target".into(),
            "dist".into(),
            "build".into(),
            "dev-data".into(),
            "logs".into(),
            "temp".into(),
        ];
        let gen = Arc::new(AtomicU64::new(1));
        let res = search_workspace_content(
            std::slice::from_ref(&fusion),
            &[],
            &excludes,
            &ContentSearchQuery {
                pattern: "fusion".into(),
                ..Default::default()
            },
            &gen,
            1,
        )
        .unwrap();
        eprintln!(
            "fusion content search: {} matches in {} files, elapsed={}ms (truncated={})",
            res.total_matches,
            res.groups.len(),
            res.elapsed_ms,
            res.truncated
        );
    }
}
