pub mod db;
pub mod file_ops;
pub mod metadata;
pub mod models;
pub mod paths;
pub mod protocol;
pub mod scanner;
pub mod sequence;
pub mod thumbnails;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Emitter, Manager, State};

use crate::db::Database;
use crate::file_ops::{
    build_plan, delete_images_permanently as delete_images_permanently_impl, execute_plan,
    list_batches, revert_batch, BatchExecutionResultDto, BatchSummaryDto, DeleteResultDto,
    FileOpPlanDto, FileOpPlanRequest,
};
use crate::models::{
    AppInfoDto, AppSettingsDto, ImageDto, LibraryDto, LibraryItemDto, ScanProgressPayload,
    ScanStatusDto, SeriesDto, VolumeDto,
};
use crate::paths::to_native_path;
use crate::thumbnails::{
    clear_cache, compute_cache_stats, prune_lru_cache, CacheStatsDto, ThumbnailQueue,
    DEFAULT_CACHE_MAX_BYTES,
};

pub struct AppState {
    pub db: Database,
    pub db_path: PathBuf,
    pub thumb_cache_dir: PathBuf,
    pub thumb_queue: ThumbnailQueue,
    pub is_scanning: Arc<AtomicBool>,
    pub cancel_scan: Arc<AtomicBool>,
    pub last_progress: Arc<Mutex<Option<ScanProgressPayload>>>,
}

#[tauri::command]
fn get_app_info(state: State<'_, AppState>) -> AppInfoDto {
    AppInfoDto {
        db_path: state.db_path.to_string_lossy().into_owned(),
        thumb_cache_dir: state.thumb_cache_dir.to_string_lossy().into_owned(),
        platform: std::env::consts::OS.to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    }
}

#[tauri::command]
fn list_libraries(state: State<'_, AppState>) -> Result<Vec<LibraryDto>, String> {
    state.db.list_libraries().map_err(Into::into)
}

#[tauri::command]
fn list_library_items(state: State<'_, AppState>) -> Result<Vec<LibraryItemDto>, String> {
    state.db.list_library_items().map_err(Into::into)
}

#[tauri::command]
fn get_app_settings(state: State<'_, AppState>) -> Result<AppSettingsDto, String> {
    state.db.get_app_settings().map_err(Into::into)
}

#[tauri::command]
fn set_startup_auto_scan_root(
    state: State<'_, AppState>,
    library_id: Option<i64>,
) -> Result<(), String> {
    state
        .db
        .set_startup_auto_scan_root(library_id)
        .map_err(Into::into)
}

#[tauri::command]
fn remove_library(state: State<'_, AppState>, library_id: i64) -> Result<(), String> {
    state.db.remove_library(library_id).map_err(Into::into)
}

#[tauri::command]
fn reorder_series(state: State<'_, AppState>, ordered_series_ids: Vec<i64>) -> Result<(), String> {
    state
        .db
        .reorder_series(&ordered_series_ids)
        .map_err(Into::into)
}

#[tauri::command]
fn rename_series(
    state: State<'_, AppState>,
    series_id: i64,
    new_name: String,
) -> Result<String, String> {
    state
        .db
        .rename_series(series_id, &new_name)
        .map_err(Into::into)
}

#[tauri::command]
fn rename_volume(
    state: State<'_, AppState>,
    volume_id: i64,
    new_name: String,
) -> Result<String, String> {
    state
        .db
        .rename_volume(volume_id, &new_name)
        .map_err(Into::into)
}

#[tauri::command]
fn reorder_volumes(
    state: State<'_, AppState>,
    series_id: i64,
    ordered_volume_ids: Vec<i64>,
) -> Result<(), String> {
    state
        .db
        .reorder_volumes(series_id, &ordered_volume_ids)
        .map_err(Into::into)
}

#[tauri::command]
fn delete_images_permanently(
    state: State<'_, AppState>,
    image_ids: Vec<i64>,
) -> Result<DeleteResultDto, String> {
    delete_images_permanently_impl(&state.db, &image_ids).map_err(Into::into)
}

#[tauri::command]
fn list_series(state: State<'_, AppState>, library_id: i64) -> Result<Vec<SeriesDto>, String> {
    state.db.list_series(library_id).map_err(Into::into)
}

#[tauri::command]
fn list_volumes(state: State<'_, AppState>, series_id: i64) -> Result<Vec<VolumeDto>, String> {
    state.db.list_volumes(series_id).map_err(Into::into)
}

#[tauri::command]
fn list_images(state: State<'_, AppState>, volume_id: i64) -> Result<Vec<ImageDto>, String> {
    state.db.list_images(volume_id).map_err(Into::into)
}

#[tauri::command]
fn reorder_images(
    state: State<'_, AppState>,
    volume_id: i64,
    ordered_image_ids: Vec<i64>,
) -> Result<(), String> {
    state
        .db
        .reorder_images(volume_id, &ordered_image_ids)
        .map_err(Into::into)
}

#[tauri::command]
fn reset_volume_custom_order(
    state: State<'_, AppState>,
    volume_id: i64,
) -> Result<(), String> {
    state
        .db
        .reset_volume_custom_order(volume_id)
        .map_err(Into::into)
}

#[tauri::command]
fn merge_series(
    state: State<'_, AppState>,
    target_series_id: i64,
    source_series_ids: Vec<i64>,
) -> Result<(), String> {
    state
        .db
        .merge_series(target_series_id, &source_series_ids)
        .map_err(Into::into)
}

#[tauri::command]
fn split_volume(state: State<'_, AppState>, volume_id: i64) -> Result<i64, String> {
    state
        .db
        .split_volume_to_new_series(volume_id)
        .map_err(Into::into)
}

#[tauri::command]
fn regroup_library(state: State<'_, AppState>, library_id: i64) -> Result<usize, String> {
    state.db.regroup_library(library_id).map_err(Into::into)
}

#[tauri::command]
fn set_volume_cover(
    state: State<'_, AppState>,
    volume_id: i64,
    image_id: Option<i64>,
) -> Result<(), String> {
    state
        .db
        .set_volume_cover(volume_id, image_id)
        .map_err(Into::into)
}

#[tauri::command]
fn set_series_cover(
    state: State<'_, AppState>,
    series_id: i64,
    image_id: Option<i64>,
) -> Result<(), String> {
    state
        .db
        .set_series_cover(series_id, image_id)
        .map_err(Into::into)
}

#[tauri::command]
fn prefetch_thumbnails(state: State<'_, AppState>, image_ids: Vec<i64>) -> Result<(), String> {
    let jobs = state.db.get_thumb_jobs_for_ids(&image_ids)?;
    state.thumb_queue.enqueue_priority(jobs);
    Ok(())
}

#[tauri::command]
fn get_cache_stats(state: State<'_, AppState>) -> CacheStatsDto {
    compute_cache_stats(&state.thumb_cache_dir, DEFAULT_CACHE_MAX_BYTES)
}

#[tauri::command]
fn prune_thumb_cache(state: State<'_, AppState>) -> (usize, u64) {
    prune_lru_cache(&state.thumb_cache_dir, DEFAULT_CACHE_MAX_BYTES)
}

#[tauri::command]
fn clear_thumb_cache(state: State<'_, AppState>) -> usize {
    clear_cache(&state.thumb_cache_dir)
}

#[tauri::command]
fn plan_file_ops(
    state: State<'_, AppState>,
    request: FileOpPlanRequest,
) -> Result<FileOpPlanDto, String> {
    build_plan(&state.db, &request).map_err(Into::into)
}

#[tauri::command]
fn execute_file_ops(
    state: State<'_, AppState>,
    request: FileOpPlanRequest,
) -> Result<BatchExecutionResultDto, String> {
    execute_plan(&state.db, &request).map_err(Into::into)
}

#[tauri::command]
fn revert_file_batch(
    state: State<'_, AppState>,
    batch_id: String,
) -> Result<BatchExecutionResultDto, String> {
    revert_batch(&state.db, &batch_id).map_err(Into::into)
}

#[tauri::command]
fn list_file_batches(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<Vec<BatchSummaryDto>, String> {
    list_batches(&state.db, limit.unwrap_or(10)).map_err(Into::into)
}

#[tauri::command]
fn get_scan_status(state: State<'_, AppState>) -> Result<ScanStatusDto, String> {
    let last_progress = state
        .last_progress
        .lock()
        .map_err(|_| "Estado de escaneo bloqueado".to_string())?
        .clone();
    Ok(ScanStatusDto {
        is_scanning: state.is_scanning.load(Ordering::Relaxed),
        last_progress,
    })
}

#[tauri::command]
fn cancel_scan(state: State<'_, AppState>) -> bool {
    if state.is_scanning.load(Ordering::Relaxed) {
        state.cancel_scan.store(true, Ordering::Relaxed);
        true
    } else {
        false
    }
}

#[tauri::command]
fn start_scan(
    app: AppHandle,
    state: State<'_, AppState>,
    root_path: String,
    follow_symlinks: Option<bool>,
) -> Result<(), String> {
    if state
        .is_scanning
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("Ya hay un escaneo en progreso.".to_string());
    }

    state.cancel_scan.store(false, Ordering::Relaxed);
    let db = state.db.clone();
    let is_scanning = Arc::clone(&state.is_scanning);
    let cancel_flag = Arc::clone(&state.cancel_scan);
    let last_progress = Arc::clone(&state.last_progress);
    let follow = follow_symlinks.unwrap_or(false);
    let root_native = to_native_path(&root_path);

    std::thread::spawn(move || {
        let app_for_progress = app.clone();
        let last_for_progress = Arc::clone(&last_progress);

        let result = scanner::scan_library(&db, &root_native, &cancel_flag, follow, |payload| {
            if let Ok(mut guard) = last_for_progress.lock() {
                *guard = Some(payload.clone());
            }
            let _ = app_for_progress.emit("scan-progress", &payload);
        });

        if let Err(err) = result {
            let err_payload = ScanProgressPayload {
                library_id: None,
                root_path,
                phase: "error".to_string(),
                scanned_files: 0,
                indexed_files: 0,
                added_folders: 0,
                added_images: 0,
                updated_images: 0,
                skipped_unchanged: 0,
                unsupported_or_corrupt: 0,
                removed_files: 0,
                total_discovered: 0,
                current_file: None,
                message: Some(err.to_string()),
            };
            if let Ok(mut guard) = last_progress.lock() {
                *guard = Some(err_payload.clone());
            }
            let _ = app.emit("scan-progress", &err_payload);
        }

        is_scanning.store(false, Ordering::SeqCst);
        cancel_flag.store(false, Ordering::Relaxed);
    });

    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .register_asynchronous_uri_scheme_protocol("img", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            std::thread::spawn(move || {
                let state = app.state::<AppState>();
                let response = protocol::handle_media_request(
                    &state.db,
                    &state.thumb_cache_dir,
                    request,
                    false,
                );
                responder.respond(response);
            });
        })
        .register_asynchronous_uri_scheme_protocol("thumb", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            std::thread::spawn(move || {
                let state = app.state::<AppState>();
                let response = protocol::handle_media_request(
                    &state.db,
                    &state.thumb_cache_dir,
                    request,
                    true,
                );
                responder.respond(response);
            });
        })
        .setup(|app| {
            let app_data_dir = app
                .path()
                .app_data_dir()
                .expect("No se pudo obtener el directorio de datos de la aplicación");
            let app_cache_dir = app
                .path()
                .app_cache_dir()
                .expect("No se pudo obtener el directorio de caché de la aplicación");

            let db_path = app_data_dir.join("opsis.sqlite3");
            let thumb_cache_dir = app_cache_dir.join("thumbnails");
            std::fs::create_dir_all(&thumb_cache_dir)?;

            let db = Database::open(&db_path)?;
            let thumb_queue =
                ThumbnailQueue::new(thumb_cache_dir.clone(), DEFAULT_CACHE_MAX_BYTES);

            app.manage(AppState {
                db,
                db_path,
                thumb_cache_dir,
                thumb_queue,
                is_scanning: Arc::new(AtomicBool::new(false)),
                cancel_scan: Arc::new(AtomicBool::new(false)),
                last_progress: Arc::new(Mutex::new(None)),
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_app_info,
            list_libraries,
            list_library_items,
            get_app_settings,
            set_startup_auto_scan_root,
            remove_library,
            reorder_series,
            rename_series,
            rename_volume,
            reorder_volumes,
            delete_images_permanently,
            list_series,
            list_volumes,
            list_images,
            reorder_images,
            reset_volume_custom_order,
            merge_series,
            split_volume,
            regroup_library,
            set_volume_cover,
            set_series_cover,
            prefetch_thumbnails,
            get_cache_stats,
            prune_thumb_cache,
            clear_thumb_cache,
            plan_file_ops,
            execute_file_ops,
            revert_file_batch,
            list_file_batches,
            get_scan_status,
            cancel_scan,
            start_scan
        ])
        .run(tauri::generate_context!())
        .expect("Error al ejecutar Opsis");
}
