//! Document loading, encoding-preserving atomic saving, language/image detection,
//! and pure helper utilities for `DocumentView`.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::Arc;

use gitvein_config::{write_file_atomic_preserving_symlink, ConfigError};
use gitvein_git::{
    decode_text_bytes_typed, encode_text_bytes, DiscoveredRepo, GitService, RevisionFileContent,
    TextEncoding, INDEX_REVISION, WORKING_TREE_REVISION,
};
use gpui::{Image, ImageFormat};
use gpui_component::dock::{PanelInfo, PanelState};

use super::{
    DocLoadState, DocumentSource, DEFAULT_IMAGE_ZOOM_PCT, IMAGE_ZOOM_STEP_PCT,
    MAX_EDITABLE_FILE_BYTES, MAX_IMAGE_FILE_BYTES, MAX_IMAGE_ZOOM_PCT, MIN_IMAGE_ZOOM_PCT,
};

pub(super) struct LoadedDocument {
    pub text: String,
    pub encoding: TextEncoding,
    pub load_state: DocLoadState,
    pub disk_hash: u64,
}

pub(super) struct SavedDocumentOutcome {
    pub encoding: TextEncoding,
    pub fell_back_to_utf8: bool,
    pub disk_hash: u64,
}

pub fn detect_image_format(path: &Path) -> Option<(ImageFormat, &'static str)> {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => Some((ImageFormat::Png, "PNG")),
        Some("jpg" | "jpeg") => Some((ImageFormat::Jpeg, "JPEG")),
        Some("webp") => Some((ImageFormat::Webp, "WEBP")),
        Some("gif") => Some((ImageFormat::Gif, "GIF")),
        Some("bmp") => Some((ImageFormat::Bmp, "BMP")),
        Some("svg") => Some((ImageFormat::Svg, "SVG")),
        _ => None,
    }
}

pub fn is_supported_image_path(path: &Path) -> bool {
    detect_image_format(path).is_some()
}

pub fn clamp_image_zoom(zoom_pct: u16) -> u16 {
    zoom_pct.clamp(MIN_IMAGE_ZOOM_PCT, MAX_IMAGE_ZOOM_PCT)
}

pub fn step_image_zoom_in(zoom_pct: u16) -> u16 {
    clamp_image_zoom(zoom_pct.saturating_add(IMAGE_ZOOM_STEP_PCT))
}

pub fn step_image_zoom_out(zoom_pct: u16) -> u16 {
    clamp_image_zoom(zoom_pct.saturating_sub(IMAGE_ZOOM_STEP_PCT))
}

pub fn format_file_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

pub fn short_revision_hash(revision: &str) -> String {
    let trimmed = revision.trim();
    if trimmed == WORKING_TREE_REVISION {
        return "WORK".to_string();
    }
    if trimmed == INDEX_REVISION {
        return "INDEX".to_string();
    }
    if trimmed.len() > 7 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        trimmed[..7].to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn format_revision_tab_title(file_name: &str, short_hash: &str) -> String {
    let sh = short_hash.trim().trim_start_matches('@');
    if sh.is_empty() {
        file_name.to_string()
    } else {
        format!("{file_name} @{sh}")
    }
}

pub(super) fn is_readonly_document(source: &DocumentSource, load_state: &DocLoadState) -> bool {
    matches!(source, DocumentSource::RevisionSnapshot { .. })
        || matches!(load_state, DocLoadState::Image { .. })
}

pub(super) fn effective_is_dirty(
    source: &DocumentSource,
    load_state: &DocLoadState,
    buffer_dirty: bool,
) -> bool {
    if is_readonly_document(source, load_state) {
        false
    } else {
        buffer_dirty
    }
}

pub(super) fn can_save_document(
    source: &DocumentSource,
    load_state: &DocLoadState,
    saving: bool,
) -> bool {
    !saving
        && !is_readonly_document(source, load_state)
        && matches!(load_state, DocLoadState::Loaded)
}

pub(super) fn dump_panel_state_for_source(source: &DocumentSource) -> PanelState {
    match source {
        DocumentSource::WorkspaceFile(path) => PanelState {
            panel_name: "DocumentView".into(),
            children: vec![],
            info: PanelInfo::panel(serde_json::json!({
                "path": path.to_string_lossy()
            })),
        },
        DocumentSource::RevisionSnapshot { .. } => PanelState {
            panel_name: "RevisionSnapshot".into(),
            children: vec![],
            info: PanelInfo::panel(serde_json::json!({})),
        },
    }
}

fn parse_encoding_name(name: &str) -> TextEncoding {
    match name {
        "UTF-8 BOM" => TextEncoding::Utf8Bom,
        "UTF-16LE" => TextEncoding::Utf16Le,
        "UTF-16BE" => TextEncoding::Utf16Be,
        "GB18030" => TextEncoding::Gb18030,
        "WINDOWS-1252" => TextEncoding::Windows1252,
        _ => TextEncoding::Utf8,
    }
}

pub(super) fn load_revision_snapshot_safely(
    git_service: &GitService,
    repo: &DiscoveredRepo,
    revision: &str,
    rel_path: &str,
) -> (String, TextEncoding, DocLoadState) {
    match git_service.file_at_revision(repo, revision, rel_path) {
        Ok(content) => revision_content_to_load_state(rel_path, content),
        Err(err) => (
            String::new(),
            TextEncoding::Utf8,
            DocLoadState::Error(err.to_string()),
        ),
    }
}

pub(super) fn revision_content_to_load_state(
    rel_path: &str,
    content: RevisionFileContent,
) -> (String, TextEncoding, DocLoadState) {
    let path_for_ext = Path::new(rel_path);
    match content {
        RevisionFileContent::Text {
            content, encoding, ..
        } => {
            if let Some((format, format_label)) = detect_image_format(path_for_ext) {
                let bytes = content.into_bytes();
                let size_bytes = bytes.len() as u64;
                if size_bytes > MAX_IMAGE_FILE_BYTES {
                    return (
                        String::new(),
                        TextEncoding::Utf8,
                        DocLoadState::TooLarge {
                            size_bytes,
                            truncated_preview: None,
                        },
                    );
                }
                return (
                    String::new(),
                    TextEncoding::Utf8,
                    DocLoadState::Image {
                        size_bytes,
                        format,
                        format_label: format_label.to_string(),
                        zoom_pct: DEFAULT_IMAGE_ZOOM_PCT,
                        fit_mode: true,
                        image: Arc::new(Image::from_bytes(format, bytes)),
                    },
                );
            }
            (
                content,
                parse_encoding_name(&encoding),
                DocLoadState::Loaded,
            )
        }
        RevisionFileContent::Binary { bytes } => {
            let size_bytes = bytes.len() as u64;
            if let Some((format, format_label)) = detect_image_format(path_for_ext) {
                if size_bytes > MAX_IMAGE_FILE_BYTES {
                    return (
                        String::new(),
                        TextEncoding::Utf8,
                        DocLoadState::TooLarge {
                            size_bytes,
                            truncated_preview: None,
                        },
                    );
                }
                return (
                    String::new(),
                    TextEncoding::Utf8,
                    DocLoadState::Image {
                        size_bytes,
                        format,
                        format_label: format_label.to_string(),
                        zoom_pct: DEFAULT_IMAGE_ZOOM_PCT,
                        fit_mode: true,
                        image: Arc::new(Image::from_bytes(format, bytes)),
                    },
                );
            }
            (
                String::new(),
                TextEncoding::Utf8,
                DocLoadState::Binary { size_bytes },
            )
        }
        RevisionFileContent::TooLarge { size_bytes } => (
            String::new(),
            TextEncoding::Utf8,
            DocLoadState::TooLarge {
                size_bytes,
                truncated_preview: None,
            },
        ),
    }
}

pub(super) fn read_document_safely(path: &Path) -> LoadedDocument {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(err) => {
            return LoadedDocument {
                text: String::new(),
                encoding: TextEncoding::Utf8,
                load_state: DocLoadState::Error(err.to_string()),
                disk_hash: 0,
            }
        }
    };
    let size = meta.len();

    if let Some((format, format_label)) = detect_image_format(path) {
        if size > MAX_IMAGE_FILE_BYTES {
            return LoadedDocument {
                text: String::new(),
                encoding: TextEncoding::Utf8,
                load_state: DocLoadState::TooLarge {
                    size_bytes: size,
                    truncated_preview: None,
                },
                disk_hash: 0,
            };
        }
        let bytes = match fs::read(path) {
            Ok(b) => b,
            Err(err) => {
                return LoadedDocument {
                    text: String::new(),
                    encoding: TextEncoding::Utf8,
                    load_state: DocLoadState::Error(err.to_string()),
                    disk_hash: 0,
                }
            }
        };
        let h = hash_bytes(&bytes);
        let image = Arc::new(Image::from_bytes(format, bytes));
        return LoadedDocument {
            text: String::new(),
            encoding: TextEncoding::Utf8,
            load_state: DocLoadState::Image {
                size_bytes: size,
                format,
                format_label: format_label.to_string(),
                zoom_pct: DEFAULT_IMAGE_ZOOM_PCT,
                fit_mode: true,
                image,
            },
            disk_hash: h,
        };
    }

    if size > MAX_EDITABLE_FILE_BYTES {
        return LoadedDocument {
            text: String::new(),
            encoding: TextEncoding::Utf8,
            load_state: DocLoadState::TooLarge {
                size_bytes: size,
                truncated_preview: None,
            },
            disk_hash: 0,
        };
    }
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(err) => {
            return LoadedDocument {
                text: String::new(),
                encoding: TextEncoding::Utf8,
                load_state: DocLoadState::Error(err.to_string()),
                disk_hash: 0,
            }
        }
    };
    match decode_text_bytes_typed(&bytes) {
        Some((text, encoding)) => LoadedDocument {
            text,
            encoding,
            load_state: DocLoadState::Loaded,
            disk_hash: hash_bytes(&bytes),
        },
        None => LoadedDocument {
            text: String::new(),
            encoding: TextEncoding::Utf8,
            load_state: DocLoadState::Binary { size_bytes: size },
            disk_hash: 0,
        },
    }
}

/// Encodes `content` preserving `encoding` (with safe UTF-8 fallback when characters are
/// unrepresentable in legacy single-byte encodings) and writes atomically while preserving
/// symlinks and Unix permissions.
pub(super) fn save_document_bytes_preserving_encoding(
    path: &Path,
    content: &str,
    encoding: TextEncoding,
) -> Result<SavedDocumentOutcome, ConfigError> {
    let encoded = encode_text_bytes(content, encoding);
    let disk_hash = hash_bytes(&encoded.bytes);
    write_file_atomic_preserving_symlink(path, &encoded.bytes)?;
    Ok(SavedDocumentOutcome {
        encoding: encoded.encoding,
        fell_back_to_utf8: encoded.fell_back_to_utf8,
        disk_hash,
    })
}

pub(super) fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

pub fn detect_language(path: &Path) -> String {
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        let lower = name.to_lowercase();
        match lower.as_str() {
            "makefile" | "gnumakefile" => return "makefile".to_string(),
            "dockerfile" => return "dockerfile".to_string(),
            "cargo.lock" => return "toml".to_string(),
            _ => {}
        }
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .as_deref()
    {
        Some("rs") => "rust",
        Some("md" | "markdown") => "markdown",
        Some("ts" | "mts" | "cts") => "typescript",
        Some("tsx") => "tsx",
        Some("js" | "mjs" | "cjs") => "javascript",
        Some("jsx") => "jsx",
        Some("py") => "python",
        Some("go") => "go",
        Some("toml") => "toml",
        Some("json" | "code-workspace") => "json",
        Some("yaml" | "yml") => "yaml",
        Some("sh" | "bash" | "zsh") => "bash",
        Some("html" | "htm") => "html",
        Some("css") => "css",
        Some("scss") => "scss",
        Some("sql") => "sql",
        Some("c" | "h") => "c",
        Some("cc" | "cpp" | "cxx" | "hpp") => "cpp",
        Some("java") => "java",
        Some("kt" | "kts") => "kotlin",
        Some("xml" | "svg") => "xml",
        Some("ini" | "cfg" | "conf") => "ini",
        Some("diff" | "patch") => "diff",
        _ => "plaintext",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitvein_workspace::RepoId;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "gitvein-editor-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn read_document_safely_handles_utf8_gb18030_utf16_binary_and_too_large() {
        let dir = unique_temp_dir("encodings");

        // 1. UTF-8
        let utf8_path = dir.join("utf8.txt");
        fs::write(&utf8_path, "Hello, GitVein!\n中文 UTF-8\n").unwrap();
        let loaded = read_document_safely(&utf8_path);
        assert!(matches!(loaded.load_state, DocLoadState::Loaded));
        assert_eq!(loaded.encoding, TextEncoding::Utf8);
        assert_eq!(loaded.text, "Hello, GitVein!\n中文 UTF-8\n");
        assert_ne!(loaded.disk_hash, 0);

        // 2. GB18030 ("中文测试")
        let gb_path = dir.join("gb18030.txt");
        let gb_bytes: &[u8] = &[0xD6, 0xD0, 0xCE, 0xC4, 0xB2, 0xE2, 0xCA, 0xD4];
        fs::write(&gb_path, gb_bytes).unwrap();
        let loaded = read_document_safely(&gb_path);
        assert!(matches!(loaded.load_state, DocLoadState::Loaded));
        assert_eq!(loaded.encoding, TextEncoding::Gb18030);
        assert_eq!(loaded.text, "中文测试");
        assert_ne!(loaded.disk_hash, 0);

        // 3. UTF-16LE BOM ("Hi\n")
        let utf16le_path = dir.join("utf16le.txt");
        let utf16le_bytes: &[u8] = &[0xFF, 0xFE, b'H', 0x00, b'i', 0x00, b'\n', 0x00];
        fs::write(&utf16le_path, utf16le_bytes).unwrap();
        let loaded = read_document_safely(&utf16le_path);
        assert!(matches!(loaded.load_state, DocLoadState::Loaded));
        assert_eq!(loaded.encoding, TextEncoding::Utf16Le);
        assert_eq!(loaded.text, "Hi\n");

        // 4. UTF-16BE BOM ("OK")
        let utf16be_path = dir.join("utf16be.txt");
        let utf16be_bytes: &[u8] = &[0xFE, 0xFF, 0x00, b'O', 0x00, b'K'];
        fs::write(&utf16be_path, utf16be_bytes).unwrap();
        let loaded = read_document_safely(&utf16be_path);
        assert!(matches!(loaded.load_state, DocLoadState::Loaded));
        assert_eq!(loaded.encoding, TextEncoding::Utf16Be);
        assert_eq!(loaded.text, "OK");

        // 5. Image file (.png) enters read-only image preview state
        let png_path = dir.join("image.png");
        let png_bytes: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
        fs::write(&png_path, png_bytes).unwrap();
        let loaded = read_document_safely(&png_path);
        assert!(loaded.text.is_empty());
        assert_ne!(loaded.disk_hash, 0);
        assert!(matches!(
            loaded.load_state,
            DocLoadState::Image {
                size_bytes,
                format: ImageFormat::Png,
                ref format_label,
                zoom_pct: DEFAULT_IMAGE_ZOOM_PCT,
                fit_mode: true,
                ..
            } if size_bytes == png_bytes.len() as u64 && format_label == "PNG"
        ));

        // 5b. Non-image NUL binary file enters Binary state
        let bin_path = dir.join("payload.bin");
        let bin_bytes: &[u8] = b"\x7fELF\x02\x01\x01\x00\x00\x00\x00";
        fs::write(&bin_path, bin_bytes).unwrap();
        let loaded = read_document_safely(&bin_path);
        assert!(loaded.text.is_empty());
        assert_eq!(loaded.disk_hash, 0);
        assert!(matches!(
            loaded.load_state,
            DocLoadState::Binary { size_bytes } if size_bytes == bin_bytes.len() as u64
        ));

        // 5c. Oversized image file (>20 MiB) enters TooLarge guard
        let huge_img_path = dir.join("giant.webp");
        let huge_img_size = MAX_IMAGE_FILE_BYTES + 1;
        let file = fs::File::create(&huge_img_path).unwrap();
        file.set_len(huge_img_size).unwrap();
        drop(file);
        let loaded = read_document_safely(&huge_img_path);
        assert!(loaded.text.is_empty());
        assert_eq!(loaded.disk_hash, 0);
        assert!(matches!(
            loaded.load_state,
            DocLoadState::TooLarge {
                size_bytes,
                truncated_preview: None
            } if size_bytes == huge_img_size
        ));

        // 6. >5 MiB TooLarge guard for text files
        let large_path = dir.join("huge.log");
        let large_size = MAX_EDITABLE_FILE_BYTES + 1;
        let file = fs::File::create(&large_path).unwrap();
        file.set_len(large_size).unwrap();
        drop(file);
        let loaded = read_document_safely(&large_path);
        assert!(loaded.text.is_empty());
        assert_eq!(loaded.disk_hash, 0);
        assert!(matches!(
            loaded.load_state,
            DocLoadState::TooLarge {
                size_bytes,
                truncated_preview: None
            } if size_bytes == large_size
        ));

        // 7. Missing file returns Error
        let missing_path = dir.join("does-not-exist.rs");
        let loaded = read_document_safely(&missing_path);
        assert!(matches!(loaded.load_state, DocLoadState::Error(_)));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_document_preserves_gb18030_utf16_and_windows1252_encodings() {
        let dir = unique_temp_dir("save-encodings");

        // 1. GB18030 edit round-trip stays GB18030 (not silently transcoded to UTF-8)
        let gb_path = dir.join("legacy_gb.txt");
        fs::write(&gb_path, [0xD6, 0xD0, 0xCE, 0xC4]).unwrap(); // "中文"
        let loaded = read_document_safely(&gb_path);
        assert_eq!(loaded.encoding, TextEncoding::Gb18030);

        let saved =
            save_document_bytes_preserving_encoding(&gb_path, "中文已修改\n", loaded.encoding)
                .unwrap();
        assert_eq!(saved.encoding, TextEncoding::Gb18030);
        assert!(!saved.fell_back_to_utf8);
        let raw_gb = fs::read(&gb_path).unwrap();
        assert!(std::str::from_utf8(&raw_gb).is_err());
        let reloaded = read_document_safely(&gb_path);
        assert_eq!(reloaded.encoding, TextEncoding::Gb18030);
        assert_eq!(reloaded.text, "中文已修改\n");
        assert_eq!(reloaded.disk_hash, saved.disk_hash);

        // 2. UTF-16LE edit round-trip keeps FF FE BOM and UTF-16LE bytes
        let u16le_path = dir.join("u16le.txt");
        fs::write(&u16le_path, [0xFF, 0xFE, b'A', 0x00]).unwrap();
        let loaded = read_document_safely(&u16le_path);
        assert_eq!(loaded.encoding, TextEncoding::Utf16Le);

        let saved =
            save_document_bytes_preserving_encoding(&u16le_path, "Hello 你好\n", loaded.encoding)
                .unwrap();
        assert_eq!(saved.encoding, TextEncoding::Utf16Le);
        assert!(!saved.fell_back_to_utf8);
        let raw_u16le = fs::read(&u16le_path).unwrap();
        assert!(raw_u16le.starts_with(&[0xFF, 0xFE]));
        let reloaded = read_document_safely(&u16le_path);
        assert_eq!(reloaded.encoding, TextEncoding::Utf16Le);
        assert_eq!(reloaded.text, "Hello 你好\n");
        assert_eq!(reloaded.disk_hash, saved.disk_hash);

        // 3. UTF-16BE edit round-trip keeps FE FF BOM and UTF-16BE bytes
        let u16be_path = dir.join("u16be.txt");
        fs::write(&u16be_path, [0xFE, 0xFF, 0x00, b'B']).unwrap();
        let loaded = read_document_safely(&u16be_path);
        assert_eq!(loaded.encoding, TextEncoding::Utf16Be);

        let saved =
            save_document_bytes_preserving_encoding(&u16be_path, "Big Endian\n", loaded.encoding)
                .unwrap();
        assert_eq!(saved.encoding, TextEncoding::Utf16Be);
        assert!(!saved.fell_back_to_utf8);
        assert!(fs::read(&u16be_path).unwrap().starts_with(&[0xFE, 0xFF]));
        let reloaded = read_document_safely(&u16be_path);
        assert_eq!(reloaded.encoding, TextEncoding::Utf16Be);
        assert_eq!(reloaded.text, "Big Endian\n");

        // 4. WINDOWS-1252 stays WINDOWS-1252 for Latin-1 edits, falls back cleanly to UTF-8 on CJK
        let win_path = dir.join("latin1.txt");
        fs::write(&win_path, b"caf\xe9\n").unwrap();
        let loaded = read_document_safely(&win_path);
        assert_eq!(loaded.encoding, TextEncoding::Windows1252);

        let saved =
            save_document_bytes_preserving_encoding(&win_path, "café résumé\n", loaded.encoding)
                .unwrap();
        assert_eq!(saved.encoding, TextEncoding::Windows1252);
        assert!(!saved.fell_back_to_utf8);
        assert_eq!(fs::read(&win_path).unwrap(), b"caf\xe9 r\xe9sum\xe9\n");

        let fallback =
            save_document_bytes_preserving_encoding(&win_path, "café 中文\n", saved.encoding)
                .unwrap();
        assert_eq!(fallback.encoding, TextEncoding::Utf8);
        assert!(fallback.fell_back_to_utf8);
        assert_eq!(fs::read_to_string(&win_path).unwrap(), "café 中文\n");

        // 5. UTF-8 with BOM keeps EF BB BF even when entire content is replaced
        let bom_path = dir.join("utf8_bom.txt");
        fs::write(&bom_path, b"\xEF\xBB\xBFfirst line\n").unwrap();
        let loaded = read_document_safely(&bom_path);
        assert_eq!(loaded.encoding, TextEncoding::Utf8Bom);
        assert_eq!(loaded.text, "first line\n");

        let saved = save_document_bytes_preserving_encoding(
            &bom_path,
            "completely replaced\n",
            loaded.encoding,
        )
        .unwrap();
        assert_eq!(saved.encoding, TextEncoding::Utf8Bom);
        assert!(!saved.fell_back_to_utf8);
        assert_eq!(
            fs::read(&bom_path).unwrap(),
            b"\xEF\xBB\xBFcompletely replaced\n"
        );
        let reloaded = read_document_safely(&bom_path);
        assert_eq!(reloaded.encoding, TextEncoding::Utf8Bom);
        assert_eq!(reloaded.text, "completely replaced\n");
        assert_eq!(reloaded.disk_hash, saved.disk_hash);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detect_language_recognizes_filenames_and_extensions() {
        assert_eq!(detect_language(Path::new("Makefile")), "makefile");
        assert_eq!(detect_language(Path::new("/tmp/GNUmakefile")), "makefile");
        assert_eq!(detect_language(Path::new("Dockerfile")), "dockerfile");
        assert_eq!(detect_language(Path::new("Cargo.lock")), "toml");
        assert_eq!(detect_language(Path::new("src/main.rs")), "rust");
        assert_eq!(detect_language(Path::new("README.MD")), "markdown");
        assert_eq!(detect_language(Path::new("index.tsx")), "tsx");
        assert_eq!(detect_language(Path::new("script.py")), "python");
        assert_eq!(detect_language(Path::new("app.code-workspace")), "json");
        assert_eq!(detect_language(Path::new("patch.diff")), "diff");
        assert_eq!(detect_language(Path::new("notes.unknownext")), "plaintext");
    }

    #[test]
    fn revision_snapshot_tab_title_and_short_hash_formatting() {
        assert_eq!(
            short_revision_hash("abcdef1234567890abcdef1234567890abcdef12"),
            "abcdef1"
        );
        assert_eq!(short_revision_hash("HEAD"), "HEAD");
        assert_eq!(short_revision_hash(WORKING_TREE_REVISION), "WORK");
        assert_eq!(short_revision_hash(INDEX_REVISION), "INDEX");

        assert_eq!(
            format_revision_tab_title("mod.rs", "abcdef1"),
            "mod.rs @abcdef1"
        );
        assert_eq!(
            format_revision_tab_title("README.md", "@1a2b3c4"),
            "README.md @1a2b3c4"
        );
        assert_eq!(format_revision_tab_title("lib.rs", ""), "lib.rs");
    }

    #[test]
    fn readonly_dirty_save_guards_and_panel_dump() {
        let ws_source = DocumentSource::WorkspaceFile(PathBuf::from("/repo/src/lib.rs"));
        let snap_source = DocumentSource::RevisionSnapshot {
            repo: DiscoveredRepo {
                id: RepoId("repo-1".to_string()),
                name: "demo".to_string(),
                root_path: PathBuf::from("/repo"),
                git_dir: PathBuf::from("/repo/.git"),
                kind: gitvein_workspace::RepoKind::Normal,
                parent_repo: None,
            },
            revision: "0123456789abcdef".to_string(),
            rel_path: "src/lib.rs".to_string(),
            short_hash: "0123456".to_string(),
        };
        let img_state = DocLoadState::Image {
            size_bytes: 16,
            format: ImageFormat::Png,
            format_label: "PNG".to_string(),
            zoom_pct: DEFAULT_IMAGE_ZOOM_PCT,
            fit_mode: true,
            image: Arc::new(Image::from_bytes(ImageFormat::Png, vec![1, 2, 3])),
        };

        // Editable workspace text file
        assert!(!is_readonly_document(&ws_source, &DocLoadState::Loaded));
        assert!(effective_is_dirty(&ws_source, &DocLoadState::Loaded, true));
        assert!(can_save_document(&ws_source, &DocLoadState::Loaded, false));
        assert!(!can_save_document(&ws_source, &DocLoadState::Loaded, true));

        // Image file is strictly read-only, never dirty, never saveable
        assert!(is_readonly_document(&ws_source, &img_state));
        assert!(!effective_is_dirty(&ws_source, &img_state, true));
        assert!(!can_save_document(&ws_source, &img_state, false));

        // Revision snapshot is strictly read-only, never dirty, never saveable
        assert!(is_readonly_document(&snap_source, &DocLoadState::Loaded));
        assert!(!effective_is_dirty(
            &snap_source,
            &DocLoadState::Loaded,
            true
        ));
        assert!(!can_save_document(
            &snap_source,
            &DocLoadState::Loaded,
            false
        ));

        // PanelState dump: workspace file persists path; revision snapshot is ephemeral
        let ws_dump = dump_panel_state_for_source(&ws_source);
        assert_eq!(ws_dump.panel_name, "DocumentView");
        assert!(matches!(ws_dump.info, PanelInfo::Panel(ref v) if v.get("path").is_some()));

        let snap_dump = dump_panel_state_for_source(&snap_source);
        assert_eq!(snap_dump.panel_name, "RevisionSnapshot");
        assert!(matches!(snap_dump.info, PanelInfo::Panel(ref v) if v.get("path").is_none()));
    }

    #[test]
    fn revision_content_maps_text_image_binary_and_too_large() {
        let (text, enc, state) = revision_content_to_load_state(
            "src/main.rs",
            RevisionFileContent::Text {
                content: "fn main() {}".to_string(),
                encoding: "UTF-8".to_string(),
                line_count: 1,
            },
        );
        assert_eq!(text, "fn main() {}");
        assert_eq!(enc, TextEncoding::Utf8);
        assert!(matches!(state, DocLoadState::Loaded));

        // SVG returned as Text still enters Image preview state
        let (text, _, state) = revision_content_to_load_state(
            "assets/logo.svg",
            RevisionFileContent::Text {
                content: "<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_string(),
                encoding: "UTF-8".to_string(),
                line_count: 1,
            },
        );
        assert!(text.is_empty());
        assert!(matches!(
            state,
            DocLoadState::Image {
                format: ImageFormat::Svg,
                ref format_label,
                fit_mode: true,
                zoom_pct: DEFAULT_IMAGE_ZOOM_PCT,
                ..
            } if format_label == "SVG"
        ));

        // Binary PNG enters Image preview state
        let (text, _, state) = revision_content_to_load_state(
            "assets/screenshot.PNG",
            RevisionFileContent::Binary {
                bytes: b"\x89PNG\r\n\x1a\n".to_vec(),
            },
        );
        assert!(text.is_empty());
        assert!(matches!(
            state,
            DocLoadState::Image {
                format: ImageFormat::Png,
                ref format_label,
                size_bytes: 8,
                ..
            } if format_label == "PNG"
        ));

        // Non-image Binary stays Binary
        let (text, _, state) = revision_content_to_load_state(
            "bin/tool.dat",
            RevisionFileContent::Binary {
                bytes: vec![0, 1, 2, 3],
            },
        );
        assert!(text.is_empty());
        assert!(matches!(state, DocLoadState::Binary { size_bytes: 4 }));

        // TooLarge stays TooLarge
        let (text, _, state) = revision_content_to_load_state(
            "big.log",
            RevisionFileContent::TooLarge {
                size_bytes: 9_999_999,
            },
        );
        assert!(text.is_empty());
        assert!(matches!(
            state,
            DocLoadState::TooLarge {
                size_bytes: 9_999_999,
                truncated_preview: None
            }
        ));
    }
}
