use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

use rusqlite::{params, OptionalExtension};
use walkdir::WalkDir;

use crate::db::{now_ms, Database};
use crate::metadata::{inspect_image_file, is_supported_scan_extension, lowercase_extension};
use crate::models::{ScanProgressPayload, VisorError};
use crate::paths::{
    basic_normalized_key, compute_parent_context, display_name_from_normalized, normalize_path_str,
};

struct DiscoveredFile {
    native_path: PathBuf,
    normalized_path: String,
    folder_norm: String,
    file_name: String,
    extension: String,
    size_bytes: u64,
    mtime_ms: i64,
}

/// Runs a manual incremental recursive scan for `root_path`.
///
/// - Follows symlinks: `false` by default (prevents infinite loops and escaping the root).
/// - Preserves `custom_order`, `cover_image_id`, `is_auto_grouped`, and `sort_order`.
/// - Supports cancellation cleanly through `cancel_flag`.
pub fn scan_library<F>(
    db: &Database,
    root_path: &Path,
    cancel_flag: &AtomicBool,
    follow_symlinks: bool,
    mut on_progress: F,
) -> Result<ScanProgressPayload, VisorError>
where
    F: FnMut(ScanProgressPayload),
{
    if !root_path.exists() || !root_path.is_dir() {
        return Err(VisorError::InvalidPath(format!(
            "La ruta no existe o no es una carpeta: {}",
            root_path.display()
        )));
    }

    let root_norm = normalize_path_str(root_path);
    let lib_name = display_name_from_normalized(&root_norm);
    let library_id = db.upsert_library(&lib_name, &root_norm)?;

    let mut progress = ScanProgressPayload {
        library_id: Some(library_id),
        root_path: root_norm.clone(),
        phase: "discovering".to_string(),
        scanned_files: 0,
        indexed_files: 0,
        skipped_unchanged: 0,
        unsupported_or_corrupt: 0,
        removed_files: 0,
        total_discovered: 0,
        current_file: None,
        message: Some("Explorando carpetas...".to_string()),
    };
    on_progress(progress.clone());

    let mut discovered: Vec<DiscoveredFile> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();

    let walker = WalkDir::new(root_path)
        .follow_links(follow_symlinks)
        .into_iter();

    for entry_result in walker {
        if cancel_flag.load(Ordering::Relaxed) {
            progress.phase = "cancelled".to_string();
            progress.message = Some("Escaneo cancelado por el usuario.".to_string());
            on_progress(progress.clone());
            return Ok(progress);
        }

        let Ok(entry) = entry_result else {
            continue;
        };

        // Even when follow_symlinks is true, skip symlink files that point outside or fail metadata.
        if !follow_symlinks && entry.path_is_symlink() {
            continue;
        }
        if !entry.file_type().is_file() {
            continue;
        }

        let path = entry.path();
        let Some(ext) = lowercase_extension(path) else {
            continue;
        };
        if !is_supported_scan_extension(&ext) {
            continue;
        }

        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let size_bytes = meta.len();
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);

        let normalized_path = normalize_path_str(path);
        if !seen_paths.insert(normalized_path.clone()) {
            continue;
        }

        let folder_norm = path
            .parent()
            .map(normalize_path_str)
            .unwrap_or_else(|| root_norm.clone());
        let file_name = entry.file_name().to_string_lossy().into_owned();

        discovered.push(DiscoveredFile {
            native_path: path.to_path_buf(),
            normalized_path,
            folder_norm,
            file_name,
            extension: ext,
            size_bytes,
            mtime_ms,
        });

        progress.total_discovered = discovered.len();
        if discovered.len() % 50 == 0 {
            on_progress(progress.clone());
        }
    }

    progress.phase = "indexing".to_string();
    progress.total_discovered = discovered.len();
    progress.message = Some(format!("Indexando {} imágenes...", discovered.len()));
    on_progress(progress.clone());

    // Snapshot existing file stats for incremental skip check.
    let existing_stats: HashMap<String, (i64, i64, i64, String)> = db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT i.file_path, i.id, i.size_bytes, i.mtime_ms, i.format_status
             FROM images i
             JOIN volumes v ON v.id = i.volume_id
             JOIN series s ON s.id = v.series_id
             WHERE s.library_id = ?1",
        )?;
        let rows = stmt.query_map(params![library_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                (
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                ),
            ))
        })?;
        let mut map = HashMap::new();
        for row in rows {
            let (fp, stats) = row?;
            map.insert(fp, stats);
        }
        Ok(map)
    })?;

    let mut folder_to_volume: HashMap<String, i64> = HashMap::new();
    let mut touched_volumes: HashSet<i64> = HashSet::new();

    for file in &discovered {
        if cancel_flag.load(Ordering::Relaxed) {
            progress.phase = "cancelled".to_string();
            progress.message = Some("Escaneo cancelado por el usuario.".to_string());
            on_progress(progress.clone());
            return Ok(progress);
        }

        progress.scanned_files += 1;
        progress.current_file = Some(file.file_name.clone());

        let volume_id = if let Some(&vid) = folder_to_volume.get(&file.folder_norm) {
            vid
        } else {
            let vid = ensure_series_and_volume(db, library_id, &root_norm, &file.folder_norm)?;
            folder_to_volume.insert(file.folder_norm.clone(), vid);
            vid
        };
        touched_volumes.insert(volume_id);

        if let Some((_, prev_size, prev_mtime, prev_status)) =
            existing_stats.get(&file.normalized_path)
        {
            if *prev_size == file.size_bytes as i64 && *prev_mtime == file.mtime_ms {
                progress.skipped_unchanged += 1;
                if prev_status != "ok" {
                    progress.unsupported_or_corrupt += 1;
                }
                if progress.scanned_files % 25 == 0 || progress.scanned_files == progress.total_discovered {
                    on_progress(progress.clone());
                }
                continue;
            }
        }

        let meta = inspect_image_file(
            &file.native_path,
            &file.extension,
            file.size_bytes,
            file.mtime_ms,
        );
        if meta.format_status != "ok" {
            progress.unsupported_or_corrupt += 1;
        }
        let sort_key = basic_normalized_key(&file.file_name);

        db.with_conn(|conn| {
            // Preserve custom_order on re-scan/update!
            conn.execute(
                "INSERT INTO images (
                    volume_id, file_path, file_name, extension, size_bytes, mtime_ms,
                    width, height, exif_orientation, natural_sort_key, sort_index,
                    content_fingerprint, thumb_cache_key, format_status
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11, ?11, ?12)
                ON CONFLICT(file_path) DO UPDATE SET
                    volume_id = excluded.volume_id,
                    file_name = excluded.file_name,
                    extension = excluded.extension,
                    size_bytes = excluded.size_bytes,
                    mtime_ms = excluded.mtime_ms,
                    width = excluded.width,
                    height = excluded.height,
                    exif_orientation = excluded.exif_orientation,
                    natural_sort_key = excluded.natural_sort_key,
                    content_fingerprint = excluded.content_fingerprint,
                    thumb_cache_key = excluded.thumb_cache_key,
                    format_status = excluded.format_status",
                params![
                    volume_id,
                    file.normalized_path,
                    file.file_name,
                    meta.extension,
                    meta.size_bytes,
                    meta.mtime_ms,
                    meta.width,
                    meta.height,
                    meta.exif_orientation,
                    sort_key,
                    meta.content_fingerprint,
                    meta.format_status,
                ],
            )?;
            Ok(())
        })?;

        progress.indexed_files += 1;
        if progress.scanned_files % 20 == 0 || progress.scanned_files == progress.total_discovered {
            on_progress(progress.clone());
        }
    }

    // Prune deleted files and clear any dangling cover_image_id references.
    progress.phase = "pruning".to_string();
    progress.current_file = None;
    progress.message = Some("Actualizando índices y portadas...".to_string());
    on_progress(progress.clone());

    let removed = db.with_conn(|conn| {
        let tx = conn.transaction()?;
        let mut removed_count = 0usize;

        for (existing_path, (image_id, _, _, _)) in &existing_stats {
            if !seen_paths.contains(existing_path) {
                tx.execute(
                    "UPDATE volumes SET cover_image_id = NULL WHERE cover_image_id = ?1",
                    params![image_id],
                )?;
                tx.execute(
                    "UPDATE series SET cover_image_id = NULL WHERE cover_image_id = ?1",
                    params![image_id],
                )?;
                tx.execute("DELETE FROM images WHERE id = ?1", params![image_id])?;
                removed_count += 1;
            }
        }

        // Remove empty volumes and empty series inside this library.
        tx.execute(
            "DELETE FROM volumes
             WHERE id IN (
                 SELECT v.id FROM volumes v
                 JOIN series s ON s.id = v.series_id
                 WHERE s.library_id = ?1
                   AND NOT EXISTS (SELECT 1 FROM images i WHERE i.volume_id = v.id)
             )",
            params![library_id],
        )?;
        tx.execute(
            "DELETE FROM series
             WHERE library_id = ?1
               AND NOT EXISTS (SELECT 1 FROM volumes v WHERE v.series_id = series.id)",
            params![library_id],
        )?;

        // Recompute sort_index (Phase 1 basic order) and file_count for all volumes in library.
        let volume_ids: Vec<i64> = {
            let mut stmt = tx.prepare(
                "SELECT v.id FROM volumes v
                 JOIN series s ON s.id = v.series_id
                 WHERE s.library_id = ?1",
            )?;
            let rows = stmt.query_map(params![library_id], |r| r.get(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };

        for vid in volume_ids {
            let image_ids: Vec<i64> = {
                let mut stmt = tx.prepare(
                    "SELECT id FROM images
                     WHERE volume_id = ?1
                     ORDER BY natural_sort_key ASC, file_name ASC, id ASC",
                )?;
                let rows = stmt.query_map(params![vid], |r| r.get(0))?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            for (idx, iid) in image_ids.iter().enumerate() {
                tx.execute(
                    "UPDATE images SET sort_index = ?1 WHERE id = ?2",
                    params![idx as i64, iid],
                )?;
            }
            tx.execute(
                "UPDATE volumes SET file_count = ?1 WHERE id = ?2",
                params![image_ids.len() as i64, vid],
            )?;
        }

        tx.commit()?;
        Ok(removed_count)
    })?;

    db.mark_library_scanned(library_id)?;

    progress.removed_files = removed;
    progress.phase = "completed".to_string();
    progress.message = Some(format!(
        "Escaneo completado: {} nuevas/actualizadas, {} sin cambios, {} eliminadas.",
        progress.indexed_files, progress.skipped_unchanged, progress.removed_files
    ));
    on_progress(progress.clone());

    Ok(progress)
}

/// Ensures a `volume` (and its default 1:1 `series` in Phase 1) exists for `folder_norm`.
/// Preserves existing manual series grouping or `is_auto_grouped` flags if the volume already exists.
fn ensure_series_and_volume(
    db: &Database,
    library_id: i64,
    root_norm: &str,
    folder_norm: &str,
) -> Result<i64, VisorError> {
    let folder_name = display_name_from_normalized(folder_norm);
    let parent_context = compute_parent_context(root_norm, folder_norm);
    let normalized_key = basic_normalized_key(&folder_name);

    db.with_conn(|conn| {
        if let Some(existing_vid) = conn
            .query_row(
                "SELECT id FROM volumes WHERE folder_path = ?1",
                params![folder_norm],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
        {
            return Ok(existing_vid);
        }

        let series_id = if let Some(sid) = conn
            .query_row(
                "SELECT id FROM series
                 WHERE library_id = ?1 AND parent_context = ?2 AND normalized_key = ?3
                 LIMIT 1",
                params![library_id, parent_context, normalized_key],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
        {
            sid
        } else {
            conn.execute(
                "INSERT INTO series (
                    library_id, display_name, normalized_key, parent_context,
                    is_auto_grouped, sort_order, created_at
                ) VALUES (?1, ?2, ?3, ?4, 0, 0, ?5)",
                params![
                    library_id,
                    folder_name,
                    normalized_key,
                    parent_context,
                    now_ms()
                ],
            )?;
            conn.last_insert_rowid()
        };

        conn.execute(
            "INSERT INTO volumes (
                series_id, folder_path, folder_name, order_index, sequence_confidence, file_count
            ) VALUES (?1, ?2, ?3, 0, 0.0, 0)",
            params![series_id, folder_norm, folder_name],
        )?;
        Ok(conn.last_insert_rowid())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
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
    fn incremental_scan_preserves_manual_order_and_prunes_deleted_files() {
        let tmp = TempDir::new().unwrap();
        let vol_dir = tmp.path().join("Playa");
        fs::create_dir_all(&vol_dir).unwrap();
        fs::write(vol_dir.join("01.png"), tiny_png()).unwrap();
        fs::write(vol_dir.join("02.png"), tiny_png()).unwrap();
        fs::write(vol_dir.join("notas.txt"), b"ignore me").unwrap();
        fs::write(vol_dir.join("raw.avif"), b"placeholder").unwrap();

        let db = Database::open_in_memory().unwrap();
        let cancel = AtomicBool::new(false);

        let res1 = scan_library(&db, tmp.path(), &cancel, false, |_| {}).unwrap();
        assert_eq!(res1.phase, "completed");
        assert_eq!(res1.indexed_files, 3); // 2 png + 1 avif (txt ignored)
        assert_eq!(res1.unsupported_or_corrupt, 1); // avif marked unsupported

        let libs = db.list_libraries().unwrap();
        assert_eq!(libs.len(), 1);
        let series = db.list_series(libs[0].id).unwrap();
        assert_eq!(series.len(), 1);
        let vols = db.list_volumes(series[0].id).unwrap();
        assert_eq!(vols.len(), 1);
        let imgs = db.list_images(vols[0].id).unwrap();
        assert_eq!(imgs.len(), 3);

        // Set manual custom_order and manual cover_image_id.
        let second_png_id = imgs.iter().find(|i| i.file_name == "02.png").unwrap().id;
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE images SET custom_order = 99 WHERE id = ?1",
                params![second_png_id],
            )?;
            conn.execute(
                "UPDATE volumes SET cover_image_id = ?1 WHERE id = ?2",
                params![second_png_id, vols[0].id],
            )?;
            Ok(())
        })
        .unwrap();

        // Remove raw.avif and re-scan incrementally.
        fs::remove_file(vol_dir.join("raw.avif")).unwrap();
        let res2 = scan_library(&db, tmp.path(), &cancel, false, |_| {}).unwrap();
        assert_eq!(res2.indexed_files, 0);
        assert_eq!(res2.skipped_unchanged, 2);
        assert_eq!(res2.removed_files, 1);

        let imgs_after = db.list_images(vols[0].id).unwrap();
        assert_eq!(imgs_after.len(), 2);
        let kept = imgs_after.iter().find(|i| i.id == second_png_id).unwrap();
        assert_eq!(kept.custom_order, Some(99));

        let vols_after = db.list_volumes(series[0].id).unwrap();
        assert_eq!(vols_after[0].effective_cover_image_id, Some(second_png_id));
    }
}
