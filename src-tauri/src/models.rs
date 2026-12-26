use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum OpsisError {
    #[error("Error de base de datos: {0}")]
    Db(#[from] rusqlite::Error),

    #[error("Error de E/S: {0}")]
    Io(#[from] std::io::Error),

    #[error("Ruta inválida: {0}")]
    InvalidPath(String),

    #[error("Ya hay un escaneo en progreso")]
    ScanInProgress,

    #[error("Error interno: {0}")]
    Internal(String),
}

impl From<OpsisError> for String {
    fn from(err: OpsisError) -> Self {
        err.to_string()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryDto {
    pub id: i64,
    pub name: String,
    pub root_path: String,
    pub last_scanned_at: Option<i64>,
    pub series_count: i64,
    pub volume_count: i64,
    pub image_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryItemDto {
    pub series_id: i64,
    pub display_name: String,
    pub library_id: i64,
    pub library_name: String,
    pub parent_context: String,
    pub volume_count: i64,
    pub total_images: i64,
    pub effective_cover_image_id: Option<i64>,
    pub cover_image_id: Option<i64>,
    pub single_volume_id: Option<i64>,
    pub is_auto_grouped: bool,
    pub grouping_locked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettingsDto {
    pub startup_auto_scan_library_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesDto {
    pub id: i64,
    pub library_id: i64,
    pub display_name: String,
    pub normalized_key: String,
    pub parent_context: String,
    pub cover_image_id: Option<i64>,
    pub effective_cover_image_id: Option<i64>,
    pub is_auto_grouped: bool,
    pub grouping_locked: bool,
    pub sort_order: i64,
    pub volume_count: i64,
    pub image_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VolumeDto {
    pub id: i64,
    pub series_id: i64,
    pub folder_path: String,
    pub folder_name: String,
    pub order_index: i64,
    pub sequence_confidence: f64,
    pub file_count: i64,
    pub cover_image_id: Option<i64>,
    pub effective_cover_image_id: Option<i64>,
    pub has_custom_order: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageDto {
    pub id: i64,
    pub volume_id: i64,
    pub file_path: String,
    pub file_name: String,
    pub extension: String,
    pub size_bytes: i64,
    pub mtime_ms: i64,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub exif_orientation: i64,
    pub natural_sort_key: String,
    pub sort_index: i64,
    pub custom_order: Option<i64>,
    pub content_fingerprint: String,
    pub thumb_cache_key: String,
    pub format_status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanProgressPayload {
    pub library_id: Option<i64>,
    pub root_path: String,
    pub phase: String, // "discovering" | "indexing" | "pruning" | "completed" | "cancelled" | "error"
    pub scanned_files: usize,
    pub indexed_files: usize,
    pub added_folders: usize,
    pub added_images: usize,
    pub updated_images: usize,
    pub skipped_unchanged: usize,
    pub unsupported_or_corrupt: usize,
    pub removed_files: usize,
    pub total_discovered: usize,
    pub current_file: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanStatusDto {
    pub is_scanning: bool,
    pub last_progress: Option<ScanProgressPayload>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfoDto {
    pub db_path: String,
    pub thumb_cache_dir: String,
    pub platform: String,
    pub version: String,
}
