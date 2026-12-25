mod db;
mod metadata;
mod models;
mod paths;
mod protocol;
mod scanner;
mod sequence;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Emitter, Manager, State};

use crate::db::Database;
use crate::models::{
    AppInfoDto, ImageDto, LibraryDto, ScanProgressPayload, ScanStatusDto, SeriesDto, VolumeDto,
};
use crate::paths::to_native_path;

pub struct AppState {
    pub db: Database,
    pub db_path: PathBuf,
    pub thumb_cache_dir: PathBuf,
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
fn remove_library(state: State<'_, AppState>, library_id: i64) -> Result<(), String> {
    state.db.remove_library(library_id).map_err(Into::into)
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

            let db_path = app_data_dir.join("visor.sqlite3");
            let thumb_cache_dir = app_cache_dir.join("thumbnails");
            std::fs::create_dir_all(&thumb_cache_dir)?;

            let db = Database::open(&db_path)?;

            app.manage(AppState {
                db,
                db_path,
                thumb_cache_dir,
                is_scanning: Arc::new(AtomicBool::new(false)),
                cancel_scan: Arc::new(AtomicBool::new(false)),
                last_progress: Arc::new(Mutex::new(None)),
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_app_info,
            list_libraries,
            remove_library,
            list_series,
            list_volumes,
            list_images,
            reorder_images,
            reset_volume_custom_order,
            merge_series,
            split_volume,
            regroup_library,
            get_scan_status,
            cancel_scan,
            start_scan
        ])
        .run(tauri::generate_context!())
        .expect("Error al ejecutar Visor");
}
