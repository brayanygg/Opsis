use std::path::{Path, PathBuf};

/// Strips Windows extended-length verbatim prefixes (`\\?\` and `\\?\UNC\`)
/// so stored paths remain consistent and compatible with WebViews and UI display.
pub fn strip_windows_verbatim_prefix(path_str: &str) -> String {
    if let Some(rest) = path_str.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{}", rest);
    }
    if let Some(rest) = path_str.strip_prefix(r"\\?\") {
        return rest.to_string();
    }
    path_str.to_string()
}

/// Converts a path into a canonicalized UTF-8 string using forward slashes (`/`)
/// for consistent cross-platform storage and prefix comparison in SQLite.
///
/// On Windows, strips `\\?\` before normalizing separators.
pub fn normalize_path_str(path: &Path) -> String {
    let raw = match std::fs::canonicalize(path) {
        Ok(canon) => canon.to_string_lossy().into_owned(),
        Err(_) => path.to_string_lossy().into_owned(),
    };
    normalize_raw_str(&raw)
}

/// Pure string normalization helper (useful for cross-platform unit tests).
pub fn normalize_raw_str(raw: &str) -> String {
    let stripped = strip_windows_verbatim_prefix(raw);
    let replaced = stripped.replace('\\', "/");

    // Collapse duplicate slashes while preserving a leading `//` for UNC paths (`//server/share`).
    let mut normalized = String::with_capacity(replaced.len());
    let mut chars = replaced.chars().peekable();
    let is_unc = replaced.starts_with("//") && !replaced.starts_with("///");
    if is_unc {
        normalized.push_str("//");
        while chars.peek() == Some(&'/') {
            chars.next();
        }
    }
    let mut prev_slash = false;
    for ch in chars {
        if ch == '/' {
            if !prev_slash {
                normalized.push('/');
            }
            prev_slash = true;
        } else {
            normalized.push(ch);
            prev_slash = false;
        }
    }

    // Preserve root `/` on Unix and `C:/` on Windows while trimming trailing slashes.
    while normalized.len() > 1 && normalized.ends_with('/') {
        // Don't trim the slash right after a Windows drive letter (`C:/`).
        if normalized.len() == 3 && normalized.as_bytes()[1] == b':' {
            break;
        }
        normalized.pop();
    }

    normalized
}

/// Returns the canonical deduplication key for a normalized path string.
///
/// On Windows, paths are compared case-insensitively (`D:/Manga` == `d:/manga`).
/// On Linux/Unix, case sensitivity is preserved (`/mnt/Manga` != `/mnt/manga`).
pub fn canonical_key(normalized: &str) -> String {
    canonical_key_for_platform(normalized, cfg!(windows))
}

/// Platform-parameterized helper for unit testing Windows and Linux rules.
pub fn canonical_key_for_platform(normalized: &str, case_insensitive: bool) -> String {
    let clean = normalize_raw_str(normalized);
    if case_insensitive {
        clean.to_lowercase()
    } else {
        clean
    }
}

/// Converts a normalized path back into a native `PathBuf` for filesystem operations.
pub fn to_native_path(normalized: &str) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(normalized.replace('/', r"\"))
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(normalized)
    }
}

/// Returns the folder or file display name from a normalized path string.
pub fn display_name_from_normalized(normalized: &str) -> String {
    let trimmed = normalized.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".to_string();
    }
    trimmed
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}

/// Computes the relative parent folder context for `folder_path` inside `root_path`.
///
/// Examples (root = `/lib`):
/// - `/lib` -> `""`
/// - `/lib/Playa 1` -> `""`
/// - `/lib/Obra/Tomo 1/Cap 01` -> `"obra/tomo 1"` (lowercased for stable grouping)
pub fn compute_parent_context(root_norm: &str, folder_norm: &str) -> String {
    let rel = if folder_norm == root_norm {
        ""
    } else if let Some(rest) = folder_norm.strip_prefix(root_norm) {
        rest.strip_prefix('/').unwrap_or(rest)
    } else {
        folder_norm
    };

    match rel.rsplit_once('/') {
        Some((parent, _leaf)) => parent.to_lowercase(),
        None => String::new(),
    }
}

/// Basic lowercase key used in Phase 1 before the Phase 2 strict tokenizer.
pub fn basic_normalized_key(name: &str) -> String {
    name.trim().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_windows_verbatim_prefixes() {
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\C:\Fotos\Playa 1"),
            r"C:\Fotos\Playa 1"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\UNC\server\share\Fotos"),
            r"\\server\share\Fotos"
        );
        assert_eq!(strip_windows_verbatim_prefix("/home/user/fotos"), "/home/user/fotos");
    }

    #[test]
    fn normalizes_separators_and_trailing_slashes() {
        assert_eq!(normalize_raw_str(r"\\?\C:\Fotos\Playa 1\"), "C:/Fotos/Playa 1");
        assert_eq!(normalize_raw_str("/home/user/fotos///"), "/home/user/fotos");
        assert_eq!(normalize_raw_str("/home//user///fotos//"), "/home/user/fotos");
        assert_eq!(
            normalize_raw_str(r"\\?\UNC\server\share\\Fotos\Vol 1\"),
            "//server/share/Fotos/Vol 1"
        );
        assert_eq!(normalize_raw_str("/"), "/");
        assert_eq!(normalize_raw_str(r"C:\"), "C:/");
    }

    #[test]
    fn computes_platform_canonical_keys() {
        assert_eq!(
            canonical_key_for_platform(r"\\?\D:\Manga\\Cap 01\", true),
            "d:/manga/cap 01"
        );
        assert_eq!(
            canonical_key_for_platform("d:/manga/cap 01", true),
            "d:/manga/cap 01"
        );
        assert_eq!(
            canonical_key_for_platform("/mnt/Manga//Cap 01/", false),
            "/mnt/Manga/Cap 01"
        );
        assert_ne!(
            canonical_key_for_platform("/mnt/Manga", false),
            canonical_key_for_platform("/mnt/manga", false)
        );
    }

    #[test]
    fn computes_nested_parent_context() {
        assert_eq!(compute_parent_context("/lib", "/lib"), "");
        assert_eq!(compute_parent_context("/lib", "/lib/Playa 1"), "");
        assert_eq!(
            compute_parent_context("/lib", "/lib/Obra/Tomo 1/Cap 01"),
            "obra/tomo 1"
        );
        assert_eq!(
            compute_parent_context("C:/Lib", "C:/Lib/Obra/Tomo 2/Cap 01"),
            "obra/tomo 2"
        );
    }

    #[test]
    fn extracts_display_name() {
        assert_eq!(display_name_from_normalized("/home/user/Playa 1"), "Playa 1");
        assert_eq!(display_name_from_normalized("C:/Fotos/Vol 2/"), "Vol 2");
        assert_eq!(display_name_from_normalized("/"), "/");
    }
}
