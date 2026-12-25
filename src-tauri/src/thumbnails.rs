use std::collections::{HashSet, VecDeque};
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use fast_image_resize::{images::Image as FirImage, FilterType, ResizeAlg, ResizeOptions, Resizer};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, GenericImageView, ImageFormat};
use serde::{Deserialize, Serialize};

use crate::models::VisorError;
use crate::paths::to_native_path;

pub const THUMB_MAX_WIDTH: u32 = 420;
pub const THUMB_JPEG_QUALITY: u8 = 82;
pub const DISPLAY_MAX_WIDTH: u32 = 1600;
pub const DISPLAY_JPEG_QUALITY: u8 = 86;
pub const DEFAULT_CACHE_MAX_BYTES: u64 = 256 * 1024 * 1024; // 256 MiB

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheStatsDto {
    pub file_count: usize,
    pub total_bytes: u64,
    pub max_bytes: u64,
    pub cache_dir: String,
}

#[derive(Debug, Clone)]
pub struct ThumbJob {
    pub file_path_norm: String,
    pub extension: String,
    pub cache_key: String,
    pub exif_orientation: i64,
}

/// Applies EXIF Orientation tag (1..=8) to a decoded `DynamicImage`.
pub fn apply_exif_orientation(img: DynamicImage, orientation: i64) -> DynamicImage {
    match orientation {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        7 => img.rotate270().fliph(),
        8 => img.rotate270(),
        _ => img,
    }
}

/// Computes the target thumbnail dimensions preserving aspect ratio without upscaling.
pub fn compute_thumb_dims(src_w: u32, src_h: u32, max_width: u32) -> (u32, u32) {
    if src_w == 0 || src_h == 0 {
        return (1, 1);
    }
    if src_w <= max_width {
        return (src_w, src_h);
    }
    let dst_w = max_width;
    let dst_h = ((src_h as f64) * (max_width as f64 / src_w as f64))
        .round()
        .max(1.0) as u32;
    (dst_w, dst_h)
}

pub fn thumb_file_path(cache_dir: &Path, cache_key: &str) -> PathBuf {
    cache_dir.join(format!("{}.jpg", cache_key))
}

pub fn cached_variant_path(cache_dir: &Path, cache_key: &str, max_width: u32) -> PathBuf {
    if max_width == THUMB_MAX_WIDTH {
        thumb_file_path(cache_dir, cache_key)
    } else {
        cache_dir.join(format!("{}_{}.jpg", cache_key, max_width))
    }
}

fn image_format_from_ext(ext: &str) -> Option<ImageFormat> {
    match ext {
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "png" => Some(ImageFormat::Png),
        "webp" => Some(ImageFormat::WebP),
        "gif" => Some(ImageFormat::Gif),
        "bmp" => Some(ImageFormat::Bmp),
        #[cfg(feature = "format-tiff")]
        "tif" | "tiff" => Some(ImageFormat::Tiff),
        _ => None,
    }
}

/// Generates a JPEG thumbnail respecting EXIF orientation using `fast_image_resize`,
/// writing atomically via a temp file rename inside `cache_dir`.
///
/// Returns the raw JPEG bytes (or existing cached bytes on cache hit).
pub fn get_or_generate_thumbnail(
    cache_dir: &Path,
    job: &ThumbJob,
    max_width: u32,
) -> Result<Vec<u8>, VisorError> {
    fs::create_dir_all(cache_dir)?;
    let target_path = cached_variant_path(cache_dir, &job.cache_key, max_width);
    let quality = if max_width > THUMB_MAX_WIDTH {
        DISPLAY_JPEG_QUALITY
    } else {
        THUMB_JPEG_QUALITY
    };

    if target_path.is_file() {
        if let Ok(bytes) = fs::read(&target_path) {
            touch_cache_mtime(&target_path);
            return Ok(bytes);
        }
    }

    let source_path = to_native_path(&job.file_path_norm);
    let format = image_format_from_ext(&job.extension).ok_or_else(|| {
        VisorError::InvalidPath(format!("Formato no soportado para miniatura: {}", job.extension))
    })?;

    let mut reader = image::ImageReader::open(&source_path)?;
    reader.set_format(format);
    let decoded = reader
        .decode()
        .map_err(|e| VisorError::Internal(format!("Error decodificando imagen: {}", e)))?;

    let oriented = apply_exif_orientation(decoded, job.exif_orientation);
    let (src_w, src_h) = oriented.dimensions();
    let (dst_w, dst_h) = compute_thumb_dims(src_w, src_h, max_width);

    let rgb_src = oriented.to_rgb8();
    let rgb_out = if dst_w == src_w && dst_h == src_h {
        rgb_src
    } else {
        let src_fir = FirImage::from_vec_u8(
            src_w,
            src_h,
            rgb_src.into_raw(),
            fast_image_resize::PixelType::U8x3,
        )
        .map_err(|e| VisorError::Internal(format!("Error preparando resize: {}", e)))?;

        let mut dst_fir = FirImage::new(dst_w, dst_h, fast_image_resize::PixelType::U8x3);
        let mut resizer = Resizer::new();
        let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom));
        resizer
            .resize(&src_fir, &mut dst_fir, &options)
            .map_err(|e| VisorError::Internal(format!("Error redimensionando imagen: {}", e)))?;

        image::RgbImage::from_raw(dst_w, dst_h, dst_fir.into_vec())
            .ok_or_else(|| VisorError::Internal("Error reconstruyendo buffer RGB".into()))?
    };

    let mut jpeg_bytes = Vec::with_capacity(32 * 1024);
    {
        let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, quality);
        encoder
            .encode(
                rgb_out.as_raw(),
                rgb_out.width(),
                rgb_out.height(),
                image::ExtendedColorType::Rgb8,
            )
            .map_err(|e| VisorError::Internal(format!("Error codificando JPEG: {}", e)))?;
    }

    // Atomic write so concurrent readers never observe partial JPEGs.
    let tmp_id = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = cache_dir.join(format!(
        "{}.{}-{}.tmp",
        job.cache_key,
        std::process::id(),
        tmp_id
    ));
    {
        let tmp_file = File::create(&tmp_path)?;
        let mut writer = BufWriter::new(tmp_file);
        std::io::Write::write_all(&mut writer, &jpeg_bytes)?;
        std::io::Write::flush(&mut writer)?;
    }
    let _ = fs::rename(&tmp_path, &target_path).map_err(|_| {
        let _ = fs::remove_file(&tmp_path);
    });

    Ok(jpeg_bytes)
}

/// Updates a cached thumbnail's modification time on cache hit so `prune_lru_cache`
/// acts as true LRU rather than FIFO. Throttled to 60s to avoid excess metadata writes.
fn touch_cache_mtime(path: &Path) {
    const TOUCH_THROTTLE_SECS: u64 = 60;
    let now = SystemTime::now();
    let should_touch = fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|mtime| now.duration_since(mtime).ok())
        .map(|age| age.as_secs() >= TOUCH_THROTTLE_SECS)
        .unwrap_or(true);
    if should_touch {
        if let Ok(file) = File::options().write(true).open(path) {
            let _ = file.set_modified(now);
        }
    }
}

/// Transcodes a full-resolution image (e.g. TIFF when `format-tiff` is enabled)
/// into an EXIF-oriented JPEG so WebKitGTK/WebView2 can render it in `<img>`.
#[cfg(feature = "format-tiff")]
pub fn transcode_to_browser_jpeg(
    file_path_norm: &str,
    extension: &str,
    exif_orientation: i64,
    quality: u8,
) -> Result<Vec<u8>, VisorError> {
    let source_path = to_native_path(file_path_norm);
    let format = image_format_from_ext(extension).ok_or_else(|| {
        VisorError::InvalidPath(format!("Formato no soportado para transcodificación: {}", extension))
    })?;

    let mut reader = image::ImageReader::open(&source_path)?;
    reader.set_format(format);
    let decoded = reader
        .decode()
        .map_err(|e| VisorError::Internal(format!("Error decodificando imagen: {}", e)))?;

    let oriented = apply_exif_orientation(decoded, exif_orientation);
    let rgb = oriented.to_rgb8();

    let mut jpeg_bytes = Vec::with_capacity(64 * 1024);
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, quality);
    encoder
        .encode(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|e| VisorError::Internal(format!("Error codificando JPEG: {}", e)))?;
    Ok(jpeg_bytes)
}

/// Scans the thumbnail cache directory and returns file count and total size in bytes.
pub fn compute_cache_stats(cache_dir: &Path, max_bytes: u64) -> CacheStatsDto {
    let mut file_count = 0usize;
    let mut total_bytes = 0u64;

    if let Ok(entries) = fs::read_dir(cache_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jpg") {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    file_count += 1;
                    total_bytes += meta.len();
                }
            }
        }
    }

    CacheStatsDto {
        file_count,
        total_bytes,
        max_bytes,
        cache_dir: cache_dir.to_string_lossy().into_owned(),
    }
}

/// Evicts the least-recently-modified `.jpg` thumbnails until total size <= `max_bytes`.
/// Returns `(evicted_count, remaining_bytes)`.
pub fn prune_lru_cache(cache_dir: &Path, max_bytes: u64) -> (usize, u64) {
    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total_bytes = 0u64;

    if let Ok(entries) = fs::read_dir(cache_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jpg") {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    let size = meta.len();
                    let modified = meta.modified().unwrap_or(UNIX_EPOCH);
                    total_bytes += size;
                    files.push((path, size, modified));
                }
            }
        }
    }

    if total_bytes <= max_bytes {
        return (0, total_bytes);
    }

    // Oldest modified first (LRU eviction).
    files.sort_by_key(|(_, _, modified)| *modified);

    let mut evicted = 0usize;
    for (path, size, _) in files {
        if total_bytes <= max_bytes {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total_bytes = total_bytes.saturating_sub(size);
            evicted += 1;
        }
    }

    (evicted, total_bytes)
}

/// Removes all cached `.jpg` thumbnails (and leftover `.tmp` files).
pub fn clear_cache(cache_dir: &Path) -> usize {
    let mut removed = 0usize;
    if let Ok(entries) = fs::read_dir(cache_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let ext = path.extension().and_then(|e| e.to_str());
            if matches!(ext, Some("jpg") | Some("tmp")) && fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

struct QueueState {
    jobs: VecDeque<ThumbJob>,
    in_flight_or_queued: HashSet<String>,
    shutdown: bool,
}

/// Bounded background worker pool for prefetching and generating JPEG thumbnails
/// without blocking the UI thread or saturating CPU/RAM.
#[derive(Clone)]
pub struct ThumbnailQueue {
    state: Arc<(Mutex<QueueState>, Condvar)>,
    cache_dir: PathBuf,
}

impl ThumbnailQueue {
    pub fn new(cache_dir: PathBuf, max_bytes: u64) -> Self {
        let _ = fs::create_dir_all(&cache_dir);
        let state = Arc::new((
            Mutex::new(QueueState {
                jobs: VecDeque::new(),
                in_flight_or_queued: HashSet::new(),
                shutdown: false,
            }),
            Condvar::new(),
        ));

        let worker_count = thread::available_parallelism()
            .map(|n| n.get().clamp(2, 4))
            .unwrap_or(2);

        for idx in 0..worker_count {
            let state_clone = Arc::clone(&state);
            let cache_clone = cache_dir.clone();
            let _ = thread::Builder::new()
                .name(format!("thumb-worker-{}", idx))
                .spawn(move || loop {
                    let job = {
                        let (lock, cvar) = &*state_clone;
                        let mut guard = match lock.lock() {
                            Ok(g) => g,
                            Err(_) => return,
                        };
                        while guard.jobs.is_empty() && !guard.shutdown {
                            guard = match cvar.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        if guard.shutdown {
                            return;
                        }
                        guard.jobs.pop_front()
                    };

                    if let Some(job) = job {
                        let _ = get_or_generate_thumbnail(&cache_clone, &job, THUMB_MAX_WIDTH);
                        let (lock, _) = &*state_clone;
                        if let Ok(mut guard) = lock.lock() {
                            guard.in_flight_or_queued.remove(&job.cache_key);
                        }
                    }
                });
        }

        // Run a best-effort LRU prune at startup in the background.
        let prune_dir = cache_dir.clone();
        let _ = thread::spawn(move || {
            let _ = prune_lru_cache(&prune_dir, max_bytes);
        });

        Self { state, cache_dir }
    }

    /// Enqueues thumbnail jobs at the front of the queue (for visible viewport items),
    /// skipping entries that are already cached or already queued/in-flight.
    pub fn enqueue_priority(&self, jobs: Vec<ThumbJob>) {
        let (lock, cvar) = &*self.state;
        let Ok(mut guard) = lock.lock() else {
            return;
        };
        let mut added = false;
        for job in jobs.into_iter().rev() {
            if job.cache_key.is_empty() {
                continue;
            }
            if thumb_file_path(&self.cache_dir, &job.cache_key).is_file() {
                continue;
            }
            if guard.in_flight_or_queued.insert(job.cache_key.clone()) {
                guard.jobs.push_front(job);
                added = true;
            }
        }
        if added {
            cvar.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};
    use std::thread::sleep;
    use std::time::Duration;
    use tempfile::TempDir;

    #[test]
    fn generates_exif_oriented_jpeg_thumbnail_and_reuses_cache_by_fingerprint() {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join("cache");
        let src_path = tmp.path().join("wide.png");

        // Build a 600x300 RGB PNG image.
        let img = ImageBuffer::from_fn(600, 300, |x, y| {
            Rgb([(x % 256) as u8, (y % 256) as u8, 128])
        });
        img.save_with_format(&src_path, ImageFormat::Png).unwrap();

        let job = ThumbJob {
            file_path_norm: src_path.to_string_lossy().into_owned(),
            extension: "png".to_string(),
            cache_key: "fp_test_abc123".to_string(),
            exif_orientation: 6, // 90° clockwise -> becomes 300x600 before resize!
        };

        let bytes = get_or_generate_thumbnail(&cache_dir, &job, 200).unwrap();
        assert!(bytes.starts_with(&[0xFF, 0xD8])); // JPEG SOI marker

        let decoded = image::load_from_memory(&bytes).unwrap();
        // After orientation 6 (300x600) and max_width 200 -> 200x400!
        assert_eq!(decoded.dimensions(), (200, 400));

        // Even if the source file disappears or is renamed, cache hit serves the same JPEG.
        fs::remove_file(&src_path).unwrap();
        let renamed_job = ThumbJob {
            file_path_norm: tmp.path().join("missing_renamed.png").to_string_lossy().into_owned(),
            ..job
        };
        let cached = get_or_generate_thumbnail(&cache_dir, &renamed_job, 200).unwrap();
        assert_eq!(cached, bytes);
    }

    #[test]
    fn prunes_oldest_thumbnails_in_lru_order() {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join("cache");
        fs::create_dir_all(&cache_dir).unwrap();

        let f_old = cache_dir.join("old.jpg");
        let f_mid = cache_dir.join("mid.jpg");
        let f_new = cache_dir.join("new.jpg");

        fs::write(&f_old, vec![1u8; 1000]).unwrap();
        sleep(Duration::from_millis(25));
        fs::write(&f_mid, vec![2u8; 1000]).unwrap();
        sleep(Duration::from_millis(25));
        fs::write(&f_new, vec![3u8; 1000]).unwrap();

        let (evicted, remaining) = prune_lru_cache(&cache_dir, 2100);
        assert_eq!(evicted, 1);
        assert_eq!(remaining, 2000);
        assert!(!f_old.exists());
        assert!(f_mid.exists());
        assert!(f_new.exists());
    }

    #[test]
    fn cache_hit_refreshes_mtime_for_true_lru_eviction() {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join("cache");
        fs::create_dir_all(&cache_dir).unwrap();

        let f_old = cache_dir.join("key_old.jpg");
        let f_mid = cache_dir.join("key_mid.jpg");
        let f_new = cache_dir.join("key_new.jpg");

        let base = SystemTime::now() - Duration::from_secs(300);
        for (path, offset_secs) in [(&f_old, 0u64), (&f_mid, 60u64), (&f_new, 120u64)] {
            fs::write(path, vec![1u8; 1000]).unwrap();
            let f = File::options().write(true).open(path).unwrap();
            f.set_modified(base + Duration::from_secs(offset_secs))
                .unwrap();
        }

        // Access `key_old` via cache hit so its mtime jumps to now (> 60s throttle).
        let job = ThumbJob {
            file_path_norm: String::new(),
            extension: "jpg".to_string(),
            cache_key: "key_old".to_string(),
            exif_orientation: 1,
        };
        let bytes = get_or_generate_thumbnail(&cache_dir, &job, THUMB_MAX_WIDTH).unwrap();
        assert_eq!(bytes.len(), 1000);

        let (evicted, remaining) = prune_lru_cache(&cache_dir, 2100);
        assert_eq!(evicted, 1);
        assert_eq!(remaining, 2000);
        assert!(f_old.exists(), "recently hit thumbnail should be kept");
        assert!(!f_mid.exists(), "true LRU item should be evicted");
        assert!(f_new.exists());
    }

    #[test]
    fn computes_aspect_ratio_without_upscaling() {
        assert_eq!(compute_thumb_dims(200, 100, 420), (200, 100));
        assert_eq!(compute_thumb_dims(840, 420, 420), (420, 210));
        assert_eq!(compute_thumb_dims(400, 1200, 420), (400, 1200));
    }
}
