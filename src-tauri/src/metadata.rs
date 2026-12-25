use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

const FINGERPRINT_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub struct ImageMetadata {
    pub extension: String,
    pub size_bytes: i64,
    pub mtime_ms: i64,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub exif_orientation: i64,
    pub content_fingerprint: String,
    pub format_status: &'static str, // "ok" | "unsupported" | "corrupt"
}

/// Core formats guaranteed to be indexed and served cleanly.
pub fn is_core_image_ext(ext: &str) -> bool {
    #[cfg(feature = "format-tiff")]
    if matches!(ext, "tif" | "tiff") {
        return true;
    }
    matches!(ext, "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp")
}

/// Extended formats recognized during scan so they surface gracefully
/// with `format_status = "unsupported"` when decoding isn't available yet.
pub fn is_extended_image_ext(ext: &str) -> bool {
    matches!(ext, "tif" | "tiff" | "avif" | "heic" | "heif")
}

/// Returns true for any file extension recognized as an image candidate.
pub fn is_supported_scan_extension(ext: &str) -> bool {
    is_core_image_ext(ext) || is_extended_image_ext(ext)
}

pub fn lowercase_extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
}

pub fn mime_type_for_extension(ext: &str) -> &'static str {
    match ext {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "avif" => "image/avif",
        "heic" => "image/heic",
        "heif" => "image/heif",
        _ => "application/octet-stream",
    }
}

/// Fast content fingerprint decoupled from `file_path`:
/// `blake3(size_bytes_le || first_64KB || last_64KB)`.
///
/// Renaming or moving identical files preserves the fingerprint and therefore
/// avoids unnecessary thumbnail cache regeneration.
pub fn compute_content_fingerprint(path: &Path, size_bytes: u64) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(&size_bytes.to_le_bytes());

    let mut head = vec![0u8; FINGERPRINT_CHUNK_BYTES];
    let head_read = read_up_to(&mut file, &mut head)?;
    hasher.update(&head[..head_read]);

    if size_bytes > FINGERPRINT_CHUNK_BYTES as u64 {
        let tail_start = size_bytes.saturating_sub(FINGERPRINT_CHUNK_BYTES as u64);
        file.seek(SeekFrom::Start(tail_start))?;
        let mut tail = vec![0u8; FINGERPRINT_CHUNK_BYTES];
        let tail_read = read_up_to(&mut file, &mut tail)?;
        hasher.update(&tail[..tail_read]);
    }

    Ok(hasher.finalize().to_hex().to_string())
}

fn read_up_to(file: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut total = 0;
    while total < buf.len() {
        let n = file.read(&mut buf[total..])?;
        if n == 0 {
            break;
        }
        total += n;
    }
    Ok(total)
}

/// Reads the EXIF Orientation tag (1..=8), defaulting to `1` when missing or unsupported.
pub fn read_exif_orientation(path: &Path, ext: &str) -> i64 {
    if !matches!(ext, "jpg" | "jpeg" | "tif" | "tiff" | "webp" | "heic" | "heif" | "avif" | "png")
    {
        return 1;
    }
    let Ok(file) = File::open(path) else {
        return 1;
    };
    let mut buf_reader = BufReader::new(file);
    let Ok(exif_data) = exif::Reader::new().read_from_container(&mut buf_reader) else {
        return 1;
    };
    exif_data
        .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|field| field.value.get_uint(0))
        .map(|val| {
            if (1..=8).contains(&val) {
                val as i64
            } else {
                1
            }
        })
        .unwrap_or(1)
}

/// Swaps width and height for EXIF orientations 5, 6, 7 and 8 (90°/270° rotations)
/// so Cascade layout reservation never suffers from inverted aspect ratios.
pub fn apply_exif_orientation_to_dims(width: i64, height: i64, orientation: i64) -> (i64, i64) {
    if matches!(orientation, 5..=8) {
        (height, width)
    } else {
        (width, height)
    }
}

/// Extracts basic metadata, EXIF-adjusted dimensions and content fingerprint.
/// Never aborts on unreadable or corrupt images; sets `format_status` instead.
pub fn inspect_image_file(path: &Path, ext: &str, size_bytes: u64, mtime_ms: i64) -> ImageMetadata {
    let fingerprint = compute_content_fingerprint(path, size_bytes)
        .unwrap_or_else(|_| format!("fallback-{}-{}", size_bytes, mtime_ms));

    let orientation = read_exif_orientation(path, ext);
    let dims_result = imagesize::size(path);

    let (width, height, format_status) = match dims_result {
        Ok(size) => {
            let (eff_w, eff_h) =
                apply_exif_orientation_to_dims(size.width as i64, size.height as i64, orientation);
            let status = if is_core_image_ext(ext) {
                "ok"
            } else {
                "unsupported"
            };
            (Some(eff_w), Some(eff_h), status)
        }
        Err(_) => {
            let status = if is_core_image_ext(ext) {
                "corrupt"
            } else {
                "unsupported"
            };
            (None, None, status)
        }
    };

    ImageMetadata {
        extension: ext.to_string(),
        size_bytes: size_bytes as i64,
        mtime_ms,
        width,
        height,
        exif_orientation: orientation,
        content_fingerprint: fingerprint,
        format_status,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn swaps_dims_for_rotated_exif_orientations() {
        assert_eq!(apply_exif_orientation_to_dims(4000, 3000, 1), (4000, 3000));
        assert_eq!(apply_exif_orientation_to_dims(4000, 3000, 3), (4000, 3000));
        assert_eq!(apply_exif_orientation_to_dims(4000, 3000, 6), (3000, 4000));
        assert_eq!(apply_exif_orientation_to_dims(4000, 3000, 8), (3000, 4000));
    }

    #[test]
    fn fingerprint_is_identical_for_renamed_copies_and_differs_on_change() {
        let mut a = NamedTempFile::new().unwrap();
        let mut b = NamedTempFile::new().unwrap();
        let payload = vec![42u8; 150_000];
        a.write_all(&payload).unwrap();
        b.write_all(&payload).unwrap();
        a.flush().unwrap();
        b.flush().unwrap();

        let fp_a = compute_content_fingerprint(a.path(), payload.len() as u64).unwrap();
        let fp_b = compute_content_fingerprint(b.path(), payload.len() as u64).unwrap();
        assert_eq!(fp_a, fp_b);

        let mut modified = payload.clone();
        *modified.last_mut().unwrap() = 99;
        let mut c = NamedTempFile::new().unwrap();
        c.write_all(&modified).unwrap();
        c.flush().unwrap();
        let fp_c = compute_content_fingerprint(c.path(), modified.len() as u64).unwrap();
        assert_ne!(fp_a, fp_c);
    }

    #[test]
    fn marks_corrupt_core_image_without_failing() {
        let mut f = NamedTempFile::new().unwrap();
        f.write_all(b"not a real png").unwrap();
        f.flush().unwrap();
        let meta = inspect_image_file(f.path(), "png", 14, 1000);
        assert_eq!(meta.format_status, "corrupt");
        assert!(meta.width.is_none());
        assert!(meta.height.is_none());
    }

    #[test]
    fn reads_valid_1x1_png_dimensions() {
        // Minimal valid 1x1 RGBA PNG
        let png_bytes: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let mut f = NamedTempFile::new().unwrap();
        f.write_all(png_bytes).unwrap();
        f.flush().unwrap();
        let meta = inspect_image_file(f.path(), "png", png_bytes.len() as u64, 1234);
        assert_eq!(meta.format_status, "ok");
        assert_eq!(meta.width, Some(1));
        assert_eq!(meta.height, Some(1));
        assert_eq!(meta.exif_orientation, 1);
    }
}
