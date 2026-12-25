use std::path::Path;

use tauri::http::{header, Request, Response, StatusCode};

use crate::db::Database;
use crate::metadata::mime_type_for_extension;
use crate::paths::to_native_path;
use crate::thumbnails::{
    get_or_generate_thumbnail, ThumbJob, DISPLAY_MAX_WIDTH, THUMB_MAX_WIDTH,
};

/// Handles custom URI scheme requests for `img://localhost/{image_id}` and
/// `thumb://localhost/{image_id}`.
///
/// Security: resolves only numeric `image_id` entries registered in SQLite;
/// never reads arbitrary filesystem paths supplied by the WebView.
pub fn handle_media_request(
    db: &Database,
    thumb_cache_dir: &Path,
    request: Request<Vec<u8>>,
    is_thumb: bool,
) -> Response<Vec<u8>> {
    let uri_path = request.uri().path().trim_matches('/');
    let image_id = match uri_path.parse::<i64>() {
        Ok(id) if id > 0 => id,
        _ => return text_response(StatusCode::BAD_REQUEST, "ID de imagen inválido"),
    };

    let media_ref = match db.get_image_media_ref(image_id) {
        Ok(Some(row)) => row,
        Ok(None) => return text_response(StatusCode::NOT_FOUND, "Imagen no encontrada"),
        Err(err) => return text_response(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };

    let (file_path_norm, ext, thumb_cache_key, format_status, exif_orientation) = media_ref;

    // Graceful SVG fallback for unsupported/corrupt files.
    if format_status != "ok" {
        let svg = build_fallback_svg(&ext, &format_status);
        return binary_response(StatusCode::OK, "image/svg+xml", svg.into_bytes());
    }

    // For `thumb://`, serve cached JPEG thumbnail (`420px`) or display-resolution
    // JPEG (`1600px` when `?size=display` is requested for ultra-smooth Cascade scrolling).
    if is_thumb && !thumb_cache_key.is_empty() {
        let wants_display = request
            .uri()
            .query()
            .map(|q| q.split('&').any(|kv| kv == "size=display"))
            .unwrap_or(false);
        let max_width = if wants_display {
            DISPLAY_MAX_WIDTH
        } else {
            THUMB_MAX_WIDTH
        };
        let job = ThumbJob {
            file_path_norm: file_path_norm.clone(),
            extension: ext.clone(),
            cache_key: thumb_cache_key,
            exif_orientation,
        };
        match get_or_generate_thumbnail(thumb_cache_dir, &job, max_width) {
            Ok(bytes) => return binary_response(StatusCode::OK, "image/jpeg", bytes),
            Err(_) => {
                // Fall back to serving original bytes if thumbnail encoder couldn't handle it.
            }
        }
    }

    // WebKitGTK/WebView2 do not natively render TIFF in `<img>`. When `format-tiff`
    // is enabled, transcode full-size TIFF requests into EXIF-oriented JPEG.
    #[cfg(feature = "format-tiff")]
    if !is_thumb && matches!(ext.as_str(), "tif" | "tiff") {
        if let Ok(bytes) =
            crate::thumbnails::transcode_to_browser_jpeg(&file_path_norm, &ext, exif_orientation, 92)
        {
            return binary_response(StatusCode::OK, "image/jpeg", bytes);
        }
    }

    let native_path = to_native_path(&file_path_norm);
    match std::fs::read(&native_path) {
        Ok(bytes) => {
            let mime = mime_type_for_extension(&ext);
            binary_response(StatusCode::OK, mime, bytes)
        }
        Err(_) => {
            let svg = build_fallback_svg(&ext, "missing");
            binary_response(StatusCode::NOT_FOUND, "image/svg+xml", svg.into_bytes())
        }
    }
}

fn binary_response(status: StatusCode, content_type: &str, body: Vec<u8>) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "private, max-age=3600")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(body)
        .unwrap_or_else(|_| {
            Response::builder()
                .status(StatusCode::INTERNAL_SERVER_ERROR)
                .body(Vec::new())
                .expect("fallback response")
        })
}

fn text_response(status: StatusCode, msg: &str) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(msg.as_bytes().to_vec())
        .expect("text response")
}

fn build_fallback_svg(ext: &str, status: &str) -> String {
    let label = if ext.is_empty() {
        "IMG".to_string()
    } else {
        ext.to_ascii_uppercase()
    };
    let sub = match status {
        "unsupported" => "Sin soporte",
        "corrupt" => "Corrupta",
        "missing" => "No encontrada",
        _ => "No disponible",
    };
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 320 240" width="320" height="240">
  <rect width="320" height="240" rx="12" fill="#1e222d"/>
  <rect x="20" y="20" width="280" height="200" rx="8" fill="none" stroke="#3b4254" stroke-width="2" stroke-dasharray="6 6"/>
  <text x="160" y="114" font-family="sans-serif" font-size="34" font-weight="700" fill="#9aa4bd" text-anchor="middle">{}</text>
  <text x="160" y="148" font-family="sans-serif" font-size="16" fill="#6b7489" text-anchor="middle">{}</text>
</svg>"##,
        xml_escape(&label),
        xml_escape(sub)
    )
}

fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::scan_library;
    use std::fs;
    use std::sync::atomic::AtomicBool;
    use tempfile::TempDir;

    fn tiny_png() -> Vec<u8> {
        vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ]
    }

    #[test]
    fn protocol_serves_registered_image_and_rejects_traversal() {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join("cache");
        let lib_dir = tmp.path().join("lib");
        fs::create_dir_all(&cache_dir).unwrap();
        fs::create_dir_all(&lib_dir).unwrap();
        fs::write(lib_dir.join("ok.png"), tiny_png()).unwrap();
        fs::write(lib_dir.join("raw.avif"), b"stub").unwrap();

        let db = Database::open_in_memory().unwrap();
        let cancel = AtomicBool::new(false);
        scan_library(&db, &lib_dir, &cancel, false, |_| {}).unwrap();

        let libs = db.list_libraries().unwrap();
        let series = db.list_series(libs[0].id).unwrap();
        let vols = db.list_volumes(series[0].id).unwrap();
        let imgs = db.list_images(vols[0].id).unwrap();
        let ok_img = imgs.iter().find(|i| i.file_name == "ok.png").unwrap();
        let avif_img = imgs.iter().find(|i| i.file_name == "raw.avif").unwrap();

        // Valid img:// request serves PNG bytes
        let req = Request::builder()
            .uri(format!("img://localhost/{}", ok_img.id))
            .body(Vec::new())
            .unwrap();
        let res = handle_media_request(&db, &cache_dir, req, false);
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/png"
        );
        assert_eq!(res.body(), &tiny_png());

        // Unsupported format returns graceful SVG fallback
        let req = Request::builder()
            .uri(format!("thumb://localhost/{}", avif_img.id))
            .body(Vec::new())
            .unwrap();
        let res = handle_media_request(&db, &cache_dir, req, true);
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/svg+xml"
        );
        assert!(String::from_utf8_lossy(res.body()).contains("AVIF"));

        // Path traversal attempt is rejected with 400 Bad Request
        let req = Request::builder()
            .uri("img://localhost/../../etc/passwd")
            .body(Vec::new())
            .unwrap();
        let res = handle_media_request(&db, &cache_dir, req, false);
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);

        // Non-existent ID returns 404 Not Found
        let req = Request::builder()
            .uri("img://localhost/99999")
            .body(Vec::new())
            .unwrap();
        let res = handle_media_request(&db, &cache_dir, req, false);
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }

    #[cfg(feature = "format-tiff")]
    #[test]
    fn protocol_transcodes_tiff_to_jpeg_when_feature_enabled() {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join("cache");
        let lib_dir = tmp.path().join("lib");
        fs::create_dir_all(&cache_dir).unwrap();
        fs::create_dir_all(&lib_dir).unwrap();

        let img = image::ImageBuffer::from_fn(8, 8, |x, y| {
            image::Rgb([(x * 30) as u8, (y * 30) as u8, 200])
        });
        img.save_with_format(lib_dir.join("sample.tiff"), image::ImageFormat::Tiff)
            .unwrap();

        let db = Database::open_in_memory().unwrap();
        let cancel = AtomicBool::new(false);
        scan_library(&db, &lib_dir, &cancel, false, |_| {}).unwrap();

        let libs = db.list_libraries().unwrap();
        let series = db.list_series(libs[0].id).unwrap();
        let vols = db.list_volumes(series[0].id).unwrap();
        let imgs = db.list_images(vols[0].id).unwrap();
        assert_eq!(imgs[0].format_status, "ok");

        let req = Request::builder()
            .uri(format!("img://localhost/{}", imgs[0].id))
            .body(Vec::new())
            .unwrap();
        let res = handle_media_request(&db, &cache_dir, req, false);
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/jpeg"
        );
        assert!(res.body().starts_with(&[0xFF, 0xD8]));
    }
}
