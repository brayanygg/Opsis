use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

use rusqlite::{params, OptionalExtension};
use walkdir::WalkDir;

use crate::db::{auto_group_library_series_tx, now_ms, Database};
use crate::metadata::{inspect_image_file, is_supported_scan_extension, lowercase_extension};
use crate::models::{ScanProgressPayload, OpsisError};
use crate::paths::{
    basic_normalized_key, canonical_key, compute_parent_context, display_name_from_normalized,
    normalize_path_str,
};
use crate::sequence::sort_and_score_names;

struct ExistingImageStat {
    id: i64,
    library_id: i64,
    size_bytes: i64,
    mtime_ms: i64,
    format_status: String,
    is_under_root: bool,
}

struct DiscoveredFile {
    native_path: PathBuf,
    normalized_path: String,
    canon_key: String,
    folder_norm: String,
    folder_canon_key: String,
    file_name: String,
    extension: String,
    size_bytes: u64,
    mtime_ms: i64,
}

fn is_key_equal_or_under(root_key: &str, candidate_key: &str) -> bool {
    if candidate_key == root_key {
        return true;
    }
    if root_key.ends_with('/') {
        return candidate_key.starts_with(root_key);
    }
    candidate_key
        .strip_prefix(root_key)
        .is_some_and(|rest| rest.starts_with('/'))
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
) -> Result<ScanProgressPayload, OpsisError>
where
    F: FnMut(ScanProgressPayload),
{
    if !root_path.exists() || !root_path.is_dir() {
        return Err(OpsisError::InvalidPath(format!(
            "La ruta no existe o no es una carpeta: {}",
            root_path.display()
        )));
    }

    let root_norm = normalize_path_str(root_path);
    let root_key = canonical_key(&root_norm);
    let lib_name = display_name_from_normalized(&root_norm);
    let library_id = db.upsert_library(&lib_name, &root_norm)?;

    let mut progress = ScanProgressPayload {
        library_id: Some(library_id),
        root_path: root_norm.clone(),
        phase: "discovering".to_string(),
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
        message: Some("Explorando carpetas...".to_string()),
    };
    on_progress(progress.clone());

    let mut discovered: Vec<DiscoveredFile> = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();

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
        let canon_key = canonical_key(&normalized_path);
        if !seen_keys.insert(canon_key.clone()) {
            continue;
        }

        let folder_norm = path
            .parent()
            .map(normalize_path_str)
            .unwrap_or_else(|| root_norm.clone());
        let folder_canon_key = canonical_key(&folder_norm);
        let file_name = entry.file_name().to_string_lossy().into_owned();

        discovered.push(DiscoveredFile {
            native_path: path.to_path_buf(),
            normalized_path,
            canon_key,
            folder_norm,
            folder_canon_key,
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

    // Preload all existing volumes keyed by canonical path so overlapping libraries
    // never duplicate volumes or lose manual cover/grouping state.
    let mut folder_to_volume: HashMap<String, i64> = db.with_conn(|conn| {
        let mut stmt = conn.prepare("SELECT id, folder_path FROM volumes")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        let mut map = HashMap::new();
        for row in rows {
            let (vid, fp) = row?;
            map.insert(canonical_key(&fp), vid);
        }
        Ok(map)
    })?;

    // Snapshot existing file stats for incremental skip & anti-duplicate checks
    // across this library AND any overlapping volumes under `root_path`.
    let existing_stats: HashMap<String, ExistingImageStat> = db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT i.file_path, i.id, s.library_id, i.size_bytes, i.mtime_ms, i.format_status
             FROM images i
             JOIN volumes v ON v.id = i.volume_id
             JOIN series s ON s.id = v.series_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?;
        let mut map = HashMap::new();
        for row in rows {
            let (fp, id, img_lib_id, size_bytes, mtime_ms, format_status) = row?;
            let key = canonical_key(&fp);
            let is_under_root = is_key_equal_or_under(&root_key, &key);
            if img_lib_id == library_id || is_under_root {
                map.insert(
                    key,
                    ExistingImageStat {
                        id,
                        library_id: img_lib_id,
                        size_bytes,
                        mtime_ms,
                        format_status,
                        is_under_root,
                    },
                );
            }
        }
        Ok(map)
    })?;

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

        let volume_id = if let Some(&vid) = folder_to_volume.get(&file.folder_canon_key) {
            vid
        } else {
            let (vid, created) =
                ensure_series_and_volume(db, library_id, &root_norm, &file.folder_norm)?;
            folder_to_volume.insert(file.folder_canon_key.clone(), vid);
            if created {
                progress.added_folders += 1;
            }
            vid
        };
        touched_volumes.insert(volume_id);

        if let Some(prev) = existing_stats.get(&file.canon_key) {
            if prev.size_bytes == file.size_bytes as i64 && prev.mtime_ms == file.mtime_ms {
                progress.skipped_unchanged += 1;
                if prev.format_status != "ok" {
                    progress.unsupported_or_corrupt += 1;
                }
                if progress.scanned_files % 25 == 0
                    || progress.scanned_files == progress.total_discovered
                {
                    on_progress(progress.clone());
                }
                continue;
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

            // Update existing row by ID to preserve custom_order and cover_image_id references.
            db.with_conn(|conn| {
                conn.execute(
                    "UPDATE images SET
                        volume_id = ?1,
                        file_name = ?2,
                        extension = ?3,
                        size_bytes = ?4,
                        mtime_ms = ?5,
                        width = ?6,
                        height = ?7,
                        exif_orientation = ?8,
                        natural_sort_key = ?9,
                        content_fingerprint = ?10,
                        thumb_cache_key = ?10,
                        format_status = ?11
                     WHERE id = ?12",
                    params![
                        volume_id,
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
                        prev.id,
                    ],
                )?;
                Ok(())
            })?;

            progress.updated_images += 1;
            progress.indexed_files += 1;
        } else {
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
                // Preserve custom_order on conflict.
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

            progress.added_images += 1;
            progress.indexed_files += 1;
        }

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

        for (existing_key, stat) in &existing_stats {
            if (stat.library_id == library_id || stat.is_under_root)
                && !seen_keys.contains(existing_key)
            {
                tx.execute(
                    "UPDATE volumes SET cover_image_id = NULL WHERE cover_image_id = ?1",
                    params![stat.id],
                )?;
                tx.execute(
                    "UPDATE series SET cover_image_id = NULL WHERE cover_image_id = ?1",
                    params![stat.id],
                )?;
                tx.execute("DELETE FROM images WHERE id = ?1", params![stat.id])?;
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

        // Recompute sort_index and file_count for all volumes in library + touched overlapping volumes.
        let mut volume_ids: HashSet<i64> = touched_volumes.clone();
        {
            let mut stmt = tx.prepare(
                "SELECT v.id FROM volumes v
                 JOIN series s ON s.id = v.series_id
                 WHERE s.library_id = ?1",
            )?;
            let rows = stmt.query_map(params![library_id], |r| r.get::<_, i64>(0))?;
            for row in rows {
                volume_ids.insert(row?);
            }
        }

        for vid in volume_ids {
            let rows: Vec<(i64, String)> = {
                let mut stmt = tx.prepare(
                    "SELECT id, file_name FROM images WHERE volume_id = ?1",
                )?;
                let iter = stmt.query_map(params![vid], |r| Ok((r.get(0)?, r.get(1)?)))?;
                iter.collect::<Result<Vec<_>, _>>()?
            };
            if rows.is_empty() {
                continue;
            }
            let names: Vec<String> = rows.iter().map(|(_, n)| n.clone()).collect();
            let (sorted, confidence) = sort_and_score_names(&names);
            for (sort_idx, (orig_idx, parsed)) in sorted.iter().enumerate() {
                let image_id = rows[*orig_idx].0;
                tx.execute(
                    "UPDATE images
                     SET sort_index = ?1, natural_sort_key = ?2
                     WHERE id = ?3",
                    params![sort_idx as i64, parsed.natural_sort_key, image_id],
                )?;
            }
            tx.execute(
                "UPDATE volumes
                 SET file_count = ?1, sequence_confidence = ?2
                 WHERE id = ?3",
                params![rows.len() as i64, confidence, vid],
            )?;
        }

        // Run conservative sequential folder auto-grouping (skips locked manual series).
        auto_group_library_series_tx(&tx, library_id)?;

        tx.commit()?;
        Ok(removed_count)
    })?;

    db.mark_library_scanned(library_id)?;

    progress.removed_files = removed;
    progress.phase = "completed".to_string();
    let mut extras = Vec::new();
    if progress.updated_images > 0 {
        extras.push(format!("{} actualizadas", progress.updated_images));
    }
    if progress.removed_files > 0 {
        extras.push(format!("{} eliminadas", progress.removed_files));
    }
    let extra_suffix = if extras.is_empty() {
        String::new()
    } else {
        format!(", {}", extras.join(", "))
    };
    progress.message = Some(format!(
        "Escaneo completado: {} carpetas nuevas, {} imágenes nuevas, {} ya existentes (omitidas){}.",
        progress.added_folders,
        progress.added_images,
        progress.skipped_unchanged,
        extra_suffix
    ));
    on_progress(progress.clone());

    Ok(progress)
}

/// Ensures a `volume` (and its default 1:1 `series`) exists for `folder_norm`.
/// Returns `(volume_id, created_new_volume)`.
/// Preserves existing manual series grouping or `is_auto_grouped` flags if the volume already exists.
fn ensure_series_and_volume(
    db: &Database,
    library_id: i64,
    root_norm: &str,
    folder_norm: &str,
) -> Result<(i64, bool), OpsisError> {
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
            return Ok((existing_vid, false));
        }

        let series_id = if let Some(sid) = conn
            .query_row(
                "SELECT id FROM series
                 WHERE library_id = ?1 AND parent_context = ?2 AND normalized_key = ?3
                   AND grouping_locked = 0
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
                    is_auto_grouped, grouping_locked, sort_order, created_at
                ) VALUES (
                    ?1, ?2, ?3, ?4, 0, 0,
                    COALESCE((SELECT MAX(sort_order) + 1 FROM series), 0),
                    ?5
                )",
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
        Ok((conn.last_insert_rowid(), true))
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

    #[test]
    fn auto_groups_sequential_folders_and_isolates_nested_parent_context() {
        let tmp = TempDir::new().unwrap();

        // Top-level sequential pair
        for folder in ["fotos playa 2", "fotos playa 1"] {
            let p = tmp.path().join(folder);
            fs::create_dir_all(&p).unwrap();
            fs::write(p.join("01.png"), tiny_png()).unwrap();
            fs::write(p.join("02.png"), tiny_png()).unwrap();
        }

        // Nested folders with same leaf names under DIFFERENT parent contexts
        let t1_c1 = tmp.path().join("Obra/Tomo 1/Cap 01");
        let t1_c2 = tmp.path().join("Obra/Tomo 1/Cap 02");
        let t2_c1 = tmp.path().join("Obra/Tomo 2/Cap 01");
        for p in [&t1_c1, &t1_c2, &t2_c1] {
            fs::create_dir_all(p).unwrap();
            fs::write(p.join("10.png"), tiny_png()).unwrap();
            fs::write(p.join("2.png"), tiny_png()).unwrap();
        }

        let db = Database::open_in_memory().unwrap();
        let cancel = AtomicBool::new(false);
        scan_library(&db, tmp.path(), &cancel, false, |_| {}).unwrap();

        let libs = db.list_libraries().unwrap();
        let series = db.list_series(libs[0].id).unwrap();
        // Expected 3 series:
        // 1) "fotos playa" (2 vols, auto-grouped, parent "")
        // 2) "Cap" (2 vols, auto-grouped, parent "obra/tomo 1")
        // 3) "Cap 01" (1 vol, NOT grouped, parent "obra/tomo 2")
        assert_eq!(series.len(), 3, "series: {:?}", series);

        let playa = series
            .iter()
            .find(|s| s.display_name == "fotos playa")
            .expect("fotos playa grouped series");
        assert!(playa.is_auto_grouped);
        assert_eq!(playa.volume_count, 2);
        let playa_vols = db.list_volumes(playa.id).unwrap();
        assert_eq!(playa_vols[0].folder_name, "fotos playa 1");
        assert_eq!(playa_vols[1].folder_name, "fotos playa 2");

        let tomo1 = series
            .iter()
            .find(|s| s.parent_context == "obra/tomo 1")
            .expect("tomo 1 series");
        assert!(tomo1.is_auto_grouped);
        assert_eq!(tomo1.volume_count, 2);

        let tomo2 = series
            .iter()
            .find(|s| s.parent_context == "obra/tomo 2")
            .expect("tomo 2 series");
        assert!(!tomo2.is_auto_grouped);
        assert_eq!(tomo2.volume_count, 1);

        // Verify natural sort inside nested volume (2.png before 10.png)
        let t2_vols = db.list_volumes(tomo2.id).unwrap();
        let t2_imgs = db.list_images(t2_vols[0].id).unwrap();
        assert_eq!(t2_imgs[0].file_name, "2.png");
        assert_eq!(t2_imgs[1].file_name, "10.png");
        assert!(t2_vols[0].sequence_confidence >= 0.6);

        // Manual split must stick across re-scan!
        let new_sid = db.split_volume_to_new_series(playa_vols[1].id).unwrap();
        scan_library(&db, tmp.path(), &cancel, false, |_| {}).unwrap();
        let series_after = db.list_series(libs[0].id).unwrap();
        assert!(series_after.iter().any(|s| s.id == new_sid && s.grouping_locked));
        assert!(series_after.iter().any(|s| s.id == playa.id && s.volume_count == 1 && s.grouping_locked));

        // Drag-and-drop reorder updates effective default cover automatically!
        let img_ids: Vec<i64> = t2_imgs.iter().map(|i| i.id).collect();
        let reversed = vec![img_ids[1], img_ids[0]];
        db.reorder_images(t2_vols[0].id, &reversed).unwrap();
        let t2_vols_after = db.list_volumes(tomo2.id).unwrap();
        assert!(t2_vols_after[0].has_custom_order);
        assert_eq!(t2_vols_after[0].effective_cover_image_id, Some(img_ids[1]));

        // Reset restores natural order cover (2.png).
        db.reset_volume_custom_order(t2_vols[0].id).unwrap();
        let t2_vols_reset = db.list_volumes(tomo2.id).unwrap();
        assert!(!t2_vols_reset[0].has_custom_order);
        assert_eq!(t2_vols_reset[0].effective_cover_image_id, Some(img_ids[0]));

        // Manual merge locks target series and combines volumes.
        db.merge_series(playa.id, &[new_sid]).unwrap();
        let playa_vols_merged = db.list_volumes(playa.id).unwrap();
        assert_eq!(playa_vols_merged.len(), 2);
    }

    #[test]
    fn bulk_scan_prevents_duplicates_across_rescans_and_overlapping_roots() {
        let tmp = TempDir::new().unwrap();
        let child_a = tmp.path().join("Alpha");
        let child_b = tmp.path().join("Beta");
        fs::create_dir_all(&child_a).unwrap();
        fs::create_dir_all(&child_b).unwrap();
        fs::write(child_a.join("01.png"), tiny_png()).unwrap();
        fs::write(child_a.join("02.png"), tiny_png()).unwrap();
        fs::write(child_b.join("01.png"), tiny_png()).unwrap();

        let db = Database::open_in_memory().unwrap();
        let cancel = AtomicBool::new(false);

        // First import only child_a as its own library.
        let r_child = scan_library(&db, &child_a, &cancel, false, |_| {}).unwrap();
        assert_eq!(r_child.added_folders, 1);
        assert_eq!(r_child.added_images, 2);
        assert_eq!(r_child.skipped_unchanged, 0);

        // Lock a manual custom_order and cover on child_a.
        let items_before = db.list_library_items().unwrap();
        let vol_a = items_before[0].single_volume_id.unwrap();
        let imgs_a = db.list_images(vol_a).unwrap();
        db.reorder_images(vol_a, &[imgs_a[1].id, imgs_a[0].id]).unwrap();
        db.set_volume_cover(vol_a, Some(imgs_a[1].id)).unwrap();

        // Now bulk-import the parent root containing child_a (existing) and child_b (new).
        let r_parent = scan_library(&db, tmp.path(), &cancel, false, |_| {}).unwrap();
        assert_eq!(r_parent.added_folders, 1); // only Beta
        assert_eq!(r_parent.added_images, 1); // only Beta/01.png
        assert_eq!(r_parent.skipped_unchanged, 2); // Alpha/01.png + Alpha/02.png skipped

        let items_after = db.list_library_items().unwrap();
        assert_eq!(items_after.len(), 2); // Alpha + Beta, no duplicates

        // Re-scan parent immediately: 0 new folders, 0 new images.
        let r_repeat = scan_library(&db, tmp.path(), &cancel, false, |_| {}).unwrap();
        assert_eq!(r_repeat.added_folders, 0);
        assert_eq!(r_repeat.added_images, 0);
        assert_eq!(r_repeat.updated_images, 0);
        assert_eq!(r_repeat.skipped_unchanged, 3);

        // Alpha's manual order and cover remain intact.
        let imgs_a_after = db.list_images(vol_a).unwrap();
        assert_eq!(imgs_a_after[0].id, imgs_a[1].id);
        assert_eq!(imgs_a_after[0].custom_order, Some(0));

        // Add 1 new subfolder and 3 new images in Beta, re-scan.
        let child_c = tmp.path().join("Gamma");
        fs::create_dir_all(&child_c).unwrap();
        fs::write(child_c.join("01.png"), tiny_png()).unwrap();
        fs::write(child_b.join("02.png"), tiny_png()).unwrap();
        fs::write(child_b.join("03.png"), tiny_png()).unwrap();

        let r_delta = scan_library(&db, tmp.path(), &cancel, false, |_| {}).unwrap();
        assert_eq!(r_delta.added_folders, 1);
        assert_eq!(r_delta.added_images, 3);
        assert_eq!(r_delta.skipped_unchanged, 3);
    }

    #[test]
    fn groups_intermediate_and_multi_chapter_folders_in_correct_order() {
        let tmp = TempDir::new().unwrap();
        for folder in [
            "acuaman 2 -El legado",
            "acuaman 1 -El legado",
            "obra cap 3 final",
            "obra cap 1-2 final",
            "vacaciones 2023 playa",
            "cumpleanos 2024 casa",
        ] {
            let p = tmp.path().join(folder);
            fs::create_dir_all(&p).unwrap();
            fs::write(p.join("01.png"), tiny_png()).unwrap();
        }

        let db = Database::open_in_memory().unwrap();
        let cancel = AtomicBool::new(false);
        scan_library(&db, tmp.path(), &cancel, false, |_| {}).unwrap();

        let libs = db.list_libraries().unwrap();
        let series = db.list_series(libs[0].id).unwrap();
        assert_eq!(series.len(), 4, "series: {:?}", series);

        let acuaman = series
            .iter()
            .find(|s| s.normalized_key == "acuaman # el legado")
            .expect("acuaman series");
        assert!(acuaman.is_auto_grouped);
        assert_eq!(acuaman.volume_count, 2);
        let ac_vols = db.list_volumes(acuaman.id).unwrap();
        assert_eq!(ac_vols[0].folder_name, "acuaman 1 -El legado");
        assert_eq!(ac_vols[1].folder_name, "acuaman 2 -El legado");

        let obra = series
            .iter()
            .find(|s| s.normalized_key == "obra cap # final")
            .expect("obra series");
        assert!(obra.is_auto_grouped);
        assert_eq!(obra.volume_count, 2);
        let ob_vols = db.list_volumes(obra.id).unwrap();
        assert_eq!(ob_vols[0].folder_name, "obra cap 1-2 final");
        assert_eq!(ob_vols[1].folder_name, "obra cap 3 final");

        // Now add "acuaman 1 y 2 -El legado" and "acuaman 3 -El legado" in a separate library
        let tmp2 = TempDir::new().unwrap();
        for folder in ["acuaman 3 -El legado", "acuaman 1 y 2 -El legado"] {
            let p = tmp2.path().join(folder);
            fs::create_dir_all(&p).unwrap();
            fs::write(p.join("01.png"), tiny_png()).unwrap();
        }
        let db2 = Database::open_in_memory().unwrap();
        scan_library(&db2, tmp2.path(), &cancel, false, |_| {}).unwrap();
        let libs2 = db2.list_libraries().unwrap();
        let series2 = db2.list_series(libs2[0].id).unwrap();
        assert_eq!(series2.len(), 1);
        let v2 = db2.list_volumes(series2[0].id).unwrap();
        assert_eq!(v2[0].folder_name, "acuaman 1 y 2 -El legado");
        assert_eq!(v2[1].folder_name, "acuaman 3 -El legado");
    }
}
