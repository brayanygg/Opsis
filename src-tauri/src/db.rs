use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};

use crate::models::{
    AppSettingsDto, ImageDto, LibraryDto, LibraryItemDto, OpsisError, SeriesDto, VolumeDto,
};
use crate::paths::canonical_key;
use crate::sequence::{fold_ascii_lower, parse_folder_sequence};
use crate::thumbnails::ThumbJob;

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

impl Database {
    pub fn open(db_path: &Path) -> Result<Self, OpsisError> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(db_path)?;
        Self::configure_and_migrate(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, OpsisError> {
        let conn = Connection::open_in_memory()?;
        Self::configure_and_migrate(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn with_conn<T, F>(&self, f: F) -> Result<T, OpsisError>
    where
        F: FnOnce(&mut Connection) -> Result<T, OpsisError>,
    {
        let mut guard = self
            .conn
            .lock()
            .map_err(|_| OpsisError::Internal("No se pudo bloquear la conexión SQLite".into()))?;
        f(&mut guard)
    }

    fn configure_and_migrate(conn: &Connection) -> Result<(), OpsisError> {
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 5000;

            CREATE TABLE IF NOT EXISTS libraries (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                root_path TEXT NOT NULL UNIQUE,
                last_scanned_at INTEGER
            );

            CREATE TABLE IF NOT EXISTS series (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                library_id INTEGER NOT NULL,
                display_name TEXT NOT NULL,
                normalized_key TEXT NOT NULL,
                parent_context TEXT NOT NULL DEFAULT '',
                cover_image_id INTEGER,
                is_auto_grouped INTEGER NOT NULL DEFAULT 0,
                grouping_locked INTEGER NOT NULL DEFAULT 0,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                FOREIGN KEY (library_id) REFERENCES libraries(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS volumes (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                series_id INTEGER NOT NULL,
                folder_path TEXT NOT NULL UNIQUE,
                folder_name TEXT NOT NULL,
                order_index INTEGER NOT NULL DEFAULT 0,
                sequence_confidence REAL NOT NULL DEFAULT 0.0,
                file_count INTEGER NOT NULL DEFAULT 0,
                cover_image_id INTEGER,
                FOREIGN KEY (series_id) REFERENCES series(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS images (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                volume_id INTEGER NOT NULL,
                file_path TEXT NOT NULL UNIQUE,
                file_name TEXT NOT NULL,
                extension TEXT NOT NULL,
                size_bytes INTEGER NOT NULL,
                mtime_ms INTEGER NOT NULL,
                width INTEGER,
                height INTEGER,
                exif_orientation INTEGER NOT NULL DEFAULT 1,
                natural_sort_key TEXT NOT NULL,
                sort_index INTEGER NOT NULL DEFAULT 0,
                custom_order INTEGER,
                content_fingerprint TEXT NOT NULL,
                thumb_cache_key TEXT NOT NULL,
                format_status TEXT NOT NULL DEFAULT 'ok',
                FOREIGN KEY (volume_id) REFERENCES volumes(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS operation_batches (
                id TEXT PRIMARY KEY,
                op_type TEXT NOT NULL,
                status TEXT NOT NULL,
                total_ops INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                finished_at INTEGER
            );

            CREATE TABLE IF NOT EXISTS file_operations_journal (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                batch_id TEXT NOT NULL,
                op_order INTEGER NOT NULL,
                op_type TEXT NOT NULL,
                source_path TEXT NOT NULL,
                target_path TEXT NOT NULL,
                temp_path TEXT,
                expected_size_bytes INTEGER,
                expected_mtime_ms INTEGER,
                status TEXT NOT NULL,
                error_message TEXT,
                created_at INTEGER NOT NULL,
                FOREIGN KEY (batch_id) REFERENCES operation_batches(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS app_settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_series_library_key
                ON series(library_id, parent_context, normalized_key);

            CREATE INDEX IF NOT EXISTS idx_volumes_series_order
                ON volumes(series_id, order_index);

            CREATE INDEX IF NOT EXISTS idx_images_volume_order
                ON images(volume_id, custom_order, sort_index);

            CREATE INDEX IF NOT EXISTS idx_images_fingerprint
                ON images(content_fingerprint);

            CREATE INDEX IF NOT EXISTS idx_journal_batch_order
                ON file_operations_journal(batch_id, op_order);
            ",
        )?;
        Self::ensure_column_exists(
            conn,
            "series",
            "grouping_locked",
            "INTEGER NOT NULL DEFAULT 0",
        )?;
        Ok(())
    }

    fn ensure_column_exists(
        conn: &Connection,
        table: &str,
        column: &str,
        definition: &str,
    ) -> Result<(), OpsisError> {
        let pragma = format!("PRAGMA table_info({})", table);
        let mut stmt = conn.prepare(&pragma)?;
        let existing: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        if !existing.iter().any(|c| c == column) {
            let alter = format!(
                "ALTER TABLE {} ADD COLUMN {} {}",
                table, column, definition
            );
            conn.execute(&alter, [])?;
        }
        Ok(())
    }

    pub fn upsert_library(&self, name: &str, root_path: &str) -> Result<i64, OpsisError> {
        let target_key = canonical_key(root_path);
        self.with_conn(|conn| {
            // Reuse an existing library if its canonical key matches (handles Windows case differences).
            let existing: Option<(i64, String)> = {
                let mut stmt = conn.prepare("SELECT id, root_path FROM libraries")?;
                let mut found = None;
                let rows = stmt.query_map([], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?;
                for row in rows {
                    let (id, existing_path) = row?;
                    if canonical_key(&existing_path) == target_key {
                        found = Some((id, existing_path));
                        break;
                    }
                }
                found
            };

            if let Some((id, _)) = existing {
                conn.execute(
                    "UPDATE libraries SET name = ?1 WHERE id = ?2",
                    params![name, id],
                )?;
                return Ok(id);
            }

            conn.execute(
                "INSERT INTO libraries (name, root_path) VALUES (?1, ?2)
                 ON CONFLICT(root_path) DO UPDATE SET name = excluded.name",
                params![name, root_path],
            )?;
            let id = conn.query_row(
                "SELECT id FROM libraries WHERE root_path = ?1",
                params![root_path],
                |row| row.get(0),
            )?;
            Ok(id)
        })
    }

    pub fn get_app_settings(&self) -> Result<AppSettingsDto, OpsisError> {
        self.with_conn(|conn| {
            let raw: Option<String> = conn
                .query_row(
                    "SELECT value FROM app_settings WHERE key = 'startup_auto_scan_library_id'",
                    [],
                    |row| row.get(0),
                )
                .optional()?;
            let startup_auto_scan_library_id = match raw.and_then(|v| v.trim().parse::<i64>().ok()) {
                Some(id) => {
                    let exists: Option<i64> = conn
                        .query_row(
                            "SELECT id FROM libraries WHERE id = ?1",
                            params![id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    exists
                }
                None => None,
            };
            Ok(AppSettingsDto {
                startup_auto_scan_library_id,
            })
        })
    }

    pub fn set_startup_auto_scan_root(&self, library_id: Option<i64>) -> Result<(), OpsisError> {
        self.with_conn(|conn| {
            match library_id {
                Some(id) => {
                    let exists: Option<i64> = conn
                        .query_row(
                            "SELECT id FROM libraries WHERE id = ?1",
                            params![id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if exists.is_none() {
                        return Err(OpsisError::InvalidPath(
                            "La biblioteca seleccionada para auto-escaneo no existe".into(),
                        ));
                    }
                    conn.execute(
                        "INSERT INTO app_settings (key, value) VALUES ('startup_auto_scan_library_id', ?1)
                         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                        params![id.to_string()],
                    )?;
                }
                None => {
                    conn.execute(
                        "DELETE FROM app_settings WHERE key = 'startup_auto_scan_library_id'",
                        [],
                    )?;
                }
            }
            Ok(())
        })
    }

    /// Returns all series/folders across all libraries in a single SQL query for the Library home screen.
    pub fn list_library_items(&self) -> Result<Vec<LibraryItemDto>, OpsisError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT s.id,
                        s.display_name,
                        s.library_id,
                        l.name,
                        s.parent_context,
                        (SELECT COUNT(*) FROM volumes v WHERE v.series_id = s.id) AS volume_count,
                        (SELECT COUNT(*) FROM images i
                           JOIN volumes v ON v.id = i.volume_id
                          WHERE v.series_id = s.id) AS total_images,
                        COALESCE(
                            (SELECT i.id FROM images i
                               JOIN volumes v ON v.id = i.volume_id
                              WHERE i.id = s.cover_image_id AND v.series_id = s.id
                              LIMIT 1),
                            (SELECT i.id FROM images i
                               JOIN volumes v ON v.id = i.volume_id
                              WHERE v.series_id = s.id
                              ORDER BY v.order_index ASC, COALESCE(i.custom_order, i.sort_index) ASC, i.id ASC
                              LIMIT 1)
                        ) AS effective_cover_image_id,
                        s.cover_image_id,
                        CASE
                            WHEN (SELECT COUNT(*) FROM volumes v WHERE v.series_id = s.id) = 1
                            THEN (SELECT v.id FROM volumes v WHERE v.series_id = s.id LIMIT 1)
                            ELSE NULL
                        END AS single_volume_id,
                        s.is_auto_grouped,
                        s.grouping_locked
                 FROM series s
                 JOIN libraries l ON l.id = s.library_id
                 ORDER BY s.sort_order ASC, s.display_name COLLATE NOCASE ASC, s.id ASC",
            )?;
            let rows = stmt
                .query_map([], |row| {
                    Ok(LibraryItemDto {
                        series_id: row.get(0)?,
                        display_name: row.get(1)?,
                        library_id: row.get(2)?,
                        library_name: row.get(3)?,
                        parent_context: row.get(4)?,
                        volume_count: row.get(5)?,
                        total_images: row.get(6)?,
                        effective_cover_image_id: row.get(7)?,
                        cover_image_id: row.get(8)?,
                        single_volume_id: row.get(9)?,
                        is_auto_grouped: row.get::<_, i64>(10)? != 0,
                        grouping_locked: row.get::<_, i64>(11)? != 0,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn mark_library_scanned(&self, library_id: i64) -> Result<(), OpsisError> {
        let now = now_ms();
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE libraries SET last_scanned_at = ?1 WHERE id = ?2",
                params![now, library_id],
            )?;
            Ok(())
        })
    }

    pub fn list_libraries(&self) -> Result<Vec<LibraryDto>, OpsisError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT l.id, l.name, l.root_path, l.last_scanned_at,
                        (SELECT COUNT(*) FROM series s WHERE s.library_id = l.id),
                        (SELECT COUNT(*) FROM volumes v
                           JOIN series s ON s.id = v.series_id
                          WHERE s.library_id = l.id),
                        (SELECT COUNT(*) FROM images i
                           JOIN volumes v ON v.id = i.volume_id
                           JOIN series s ON s.id = v.series_id
                          WHERE s.library_id = l.id)
                 FROM libraries l
                 ORDER BY l.name COLLATE NOCASE ASC",
            )?;
            let rows = stmt
                .query_map([], |row| {
                    Ok(LibraryDto {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        root_path: row.get(2)?,
                        last_scanned_at: row.get(3)?,
                        series_count: row.get(4)?,
                        volume_count: row.get(5)?,
                        image_count: row.get(6)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn remove_library(&self, library_id: i64) -> Result<(), OpsisError> {
        self.with_conn(|conn| {
            conn.execute(
                "DELETE FROM app_settings
                 WHERE key = 'startup_auto_scan_library_id' AND value = ?1",
                params![library_id.to_string()],
            )?;
            conn.execute("DELETE FROM libraries WHERE id = ?1", params![library_id])?;
            Ok(())
        })
    }

    pub fn list_series(&self, library_id: i64) -> Result<Vec<SeriesDto>, OpsisError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT s.id, s.library_id, s.display_name, s.normalized_key,
                        s.parent_context, s.cover_image_id, s.is_auto_grouped,
                        s.grouping_locked, s.sort_order,
                        (SELECT COUNT(*) FROM volumes v WHERE v.series_id = s.id),
                        (SELECT COUNT(*) FROM images i
                           JOIN volumes v ON v.id = i.volume_id
                          WHERE v.series_id = s.id),
                        COALESCE(
                            (SELECT i.id FROM images i
                               JOIN volumes v ON v.id = i.volume_id
                              WHERE i.id = s.cover_image_id AND v.series_id = s.id
                              LIMIT 1),
                            (SELECT i.id FROM images i
                               JOIN volumes v ON v.id = i.volume_id
                              WHERE v.series_id = s.id
                              ORDER BY v.order_index ASC, COALESCE(i.custom_order, i.sort_index) ASC, i.id ASC
                              LIMIT 1)
                        ) AS effective_cover_image_id
                 FROM series s
                 WHERE s.library_id = ?1
                 ORDER BY s.sort_order ASC, s.display_name COLLATE NOCASE ASC",
            )?;
            let rows = stmt
                .query_map(params![library_id], |row| {
                    Ok(SeriesDto {
                        id: row.get(0)?,
                        library_id: row.get(1)?,
                        display_name: row.get(2)?,
                        normalized_key: row.get(3)?,
                        parent_context: row.get(4)?,
                        cover_image_id: row.get(5)?,
                        is_auto_grouped: row.get::<_, i64>(6)? != 0,
                        grouping_locked: row.get::<_, i64>(7)? != 0,
                        sort_order: row.get(8)?,
                        volume_count: row.get(9)?,
                        image_count: row.get(10)?,
                        effective_cover_image_id: row.get(11)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn list_volumes(&self, series_id: i64) -> Result<Vec<VolumeDto>, OpsisError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT v.id, v.series_id, v.folder_path, v.folder_name, v.order_index,
                        v.sequence_confidence, v.file_count, v.cover_image_id,
                        COALESCE(
                            (SELECT i.id FROM images i
                              WHERE i.id = v.cover_image_id AND i.volume_id = v.id
                              LIMIT 1),
                            (SELECT i.id FROM images i
                              WHERE i.volume_id = v.id
                              ORDER BY COALESCE(i.custom_order, i.sort_index) ASC, i.id ASC
                              LIMIT 1)
                        ) AS effective_cover_image_id,
                        EXISTS(
                            SELECT 1 FROM images i
                             WHERE i.volume_id = v.id AND i.custom_order IS NOT NULL
                        ) AS has_custom_order
                 FROM volumes v
                 WHERE v.series_id = ?1
                 ORDER BY v.order_index ASC, v.folder_name COLLATE NOCASE ASC",
            )?;
            let rows = stmt
                .query_map(params![series_id], |row| {
                    Ok(VolumeDto {
                        id: row.get(0)?,
                        series_id: row.get(1)?,
                        folder_path: row.get(2)?,
                        folder_name: row.get(3)?,
                        order_index: row.get(4)?,
                        sequence_confidence: row.get(5)?,
                        file_count: row.get(6)?,
                        cover_image_id: row.get(7)?,
                        effective_cover_image_id: row.get(8)?,
                        has_custom_order: row.get::<_, i64>(9)? != 0,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn list_images(&self, volume_id: i64) -> Result<Vec<ImageDto>, OpsisError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, volume_id, file_path, file_name, extension, size_bytes, mtime_ms,
                        width, height, exif_orientation, natural_sort_key, sort_index,
                        custom_order, content_fingerprint, thumb_cache_key, format_status
                 FROM images
                 WHERE volume_id = ?1
                 ORDER BY COALESCE(custom_order, sort_index) ASC, id ASC",
            )?;
            let rows = stmt
                .query_map(params![volume_id], |row| {
                    Ok(ImageDto {
                        id: row.get(0)?,
                        volume_id: row.get(1)?,
                        file_path: row.get(2)?,
                        file_name: row.get(3)?,
                        extension: row.get(4)?,
                        size_bytes: row.get(5)?,
                        mtime_ms: row.get(6)?,
                        width: row.get(7)?,
                        height: row.get(8)?,
                        exif_orientation: row.get(9)?,
                        natural_sort_key: row.get(10)?,
                        sort_index: row.get(11)?,
                        custom_order: row.get(12)?,
                        content_fingerprint: row.get(13)?,
                        thumb_cache_key: row.get(14)?,
                        format_status: row.get(15)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    /// Look up the file path, extension, thumb cache key, format status and EXIF orientation for an image ID.
    /// Used by the `img://` and `thumb://` custom URI schemes so the WebView never supplies arbitrary paths.
    pub fn get_image_media_ref(
        &self,
        image_id: i64,
    ) -> Result<Option<(String, String, String, String, i64)>, OpsisError> {
        self.with_conn(|conn| {
            let row = conn
                .query_row(
                    "SELECT file_path, extension, thumb_cache_key, format_status, exif_orientation
                     FROM images WHERE id = ?1",
                    params![image_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            Ok(row)
        })
    }

    pub fn get_thumb_jobs_for_ids(&self, image_ids: &[i64]) -> Result<Vec<ThumbJob>, OpsisError> {
        if image_ids.is_empty() {
            return Ok(Vec::new());
        }
        self.with_conn(|conn| {
            let mut jobs = Vec::with_capacity(image_ids.len());
            let mut stmt = conn.prepare(
                "SELECT file_path, extension, thumb_cache_key, exif_orientation, format_status
                 FROM images WHERE id = ?1",
            )?;
            for &id in image_ids {
                if let Some((fp, ext, key, ori, status)) = stmt
                    .query_row(params![id], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, i64>(3)?,
                            r.get::<_, String>(4)?,
                        ))
                    })
                    .optional()?
                {
                    if status == "ok" {
                        jobs.push(ThumbJob {
                            file_path_norm: fp,
                            extension: ext,
                            cache_key: key,
                            exif_orientation: ori,
                        });
                    }
                }
            }
            Ok(jobs)
        })
    }

    /// Sets or resets (`None` = automatic first image) the manual cover image of a volume.
    pub fn set_volume_cover(
        &self,
        volume_id: i64,
        image_id: Option<i64>,
    ) -> Result<(), OpsisError> {
        self.with_conn(|conn| {
            if let Some(iid) = image_id {
                let belongs: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM images WHERE id = ?1 AND volume_id = ?2",
                        params![iid, volume_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if belongs.is_none() {
                    return Err(OpsisError::InvalidPath(
                        "La imagen seleccionada no pertenece a esta carpeta".into(),
                    ));
                }
            }
            conn.execute(
                "UPDATE volumes SET cover_image_id = ?1 WHERE id = ?2",
                params![image_id, volume_id],
            )?;
            Ok(())
        })
    }

    /// Sets or resets (`None` = automatic first image of first volume) the manual cover image of a series.
    pub fn set_series_cover(
        &self,
        series_id: i64,
        image_id: Option<i64>,
    ) -> Result<(), OpsisError> {
        self.with_conn(|conn| {
            if let Some(iid) = image_id {
                let belongs: Option<i64> = conn
                    .query_row(
                        "SELECT i.id FROM images i
                         JOIN volumes v ON v.id = i.volume_id
                         WHERE i.id = ?1 AND v.series_id = ?2",
                        params![iid, series_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if belongs.is_none() {
                    return Err(OpsisError::InvalidPath(
                        "La imagen seleccionada no pertenece a esta serie".into(),
                    ));
                }
            }
            conn.execute(
                "UPDATE series SET cover_image_id = ?1 WHERE id = ?2",
                params![image_id, series_id],
            )?;
            Ok(())
        })
    }

    /// Persists a manual drag-and-drop image order inside a volume (`custom_order = 0..n`).
    /// Never touches files on disk; automatically updates default cover when slot #0 changes.
    pub fn reorder_images(
        &self,
        volume_id: i64,
        ordered_image_ids: &[i64],
    ) -> Result<(), OpsisError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let existing: HashSet<i64> = {
                let mut stmt = tx.prepare("SELECT id FROM images WHERE volume_id = ?1")?;
                let rows = stmt.query_map(params![volume_id], |r| r.get::<_, i64>(0))?;
                rows.collect::<Result<HashSet<_>, _>>()?
            };
            if existing.len() != ordered_image_ids.len() {
                return Err(OpsisError::InvalidPath(
                    "La lista de imágenes no coincide con el contenido del volumen".into(),
                ));
            }
            for &id in ordered_image_ids {
                if !existing.contains(&id) {
                    return Err(OpsisError::InvalidPath(format!(
                        "La imagen {} no pertenece al volumen {}",
                        id, volume_id
                    )));
                }
            }
            for (pos, &image_id) in ordered_image_ids.iter().enumerate() {
                tx.execute(
                    "UPDATE images SET custom_order = ?1 WHERE id = ?2 AND volume_id = ?3",
                    params![pos as i64, image_id, volume_id],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Clears manual `custom_order` values for a volume, returning it to automatic natural sort.
    pub fn reset_volume_custom_order(&self, volume_id: i64) -> Result<(), OpsisError> {
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE images SET custom_order = NULL WHERE volume_id = ?1",
                params![volume_id],
            )?;
            Ok(())
        })
    }

    /// Merges one or more source series into `target_series_id` inside the same library.
    /// Locks grouping (`grouping_locked = 1`, `is_auto_grouped = 0`) so re-scans never undo it.
    pub fn merge_series(
        &self,
        target_series_id: i64,
        source_series_ids: &[i64],
    ) -> Result<(), OpsisError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let target_library: i64 = tx.query_row(
                "SELECT library_id FROM series WHERE id = ?1",
                params![target_series_id],
                |r| r.get(0),
            )?;

            let mut moved_any = false;
            for &src_id in source_series_ids {
                if src_id == target_series_id {
                    continue;
                }
                let src_library: Option<i64> = tx
                    .query_row(
                        "SELECT library_id FROM series WHERE id = ?1",
                        params![src_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if src_library != Some(target_library) {
                    continue;
                }
                tx.execute(
                    "UPDATE volumes SET series_id = ?1 WHERE series_id = ?2",
                    params![target_series_id, src_id],
                )?;
                tx.execute("DELETE FROM series WHERE id = ?1", params![src_id])?;
                moved_any = true;
            }

            if moved_any {
                tx.execute(
                    "UPDATE series SET is_auto_grouped = 0, grouping_locked = 1 WHERE id = ?1",
                    params![target_series_id],
                )?;
                reindex_series_volumes_tx(&tx, target_series_id)?;
            }

            tx.commit()?;
            Ok(())
        })
    }

    /// Separates a volume out of a multi-volume series into its own locked 1-volume series.
    /// Returns the newly created `series_id`.
    pub fn split_volume_to_new_series(&self, volume_id: i64) -> Result<i64, OpsisError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let (old_series_id, folder_name): (i64, String) = tx.query_row(
                "SELECT series_id, folder_name FROM volumes WHERE id = ?1",
                params![volume_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let vol_count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM volumes WHERE series_id = ?1",
                params![old_series_id],
                |r| r.get(0),
            )?;
            if vol_count <= 1 {
                return Err(OpsisError::InvalidPath(
                    "Este volumen ya está en su propia serie".into(),
                ));
            }
            let (library_id, parent_context): (i64, String) = tx.query_row(
                "SELECT library_id, parent_context FROM series WHERE id = ?1",
                params![old_series_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;

            let norm_key = fold_ascii_lower(&folder_name);
            tx.execute(
                "INSERT INTO series (
                    library_id, display_name, normalized_key, parent_context,
                    is_auto_grouped, grouping_locked, sort_order, created_at
                ) VALUES (?1, ?2, ?3, ?4, 0, 1, 0, ?5)",
                params![library_id, folder_name, norm_key, parent_context, now_ms()],
            )?;
            let new_series_id = tx.last_insert_rowid();

            tx.execute(
                "UPDATE volumes SET series_id = ?1, order_index = 0 WHERE id = ?2",
                params![new_series_id, volume_id],
            )?;

            // Lock the old series so automatic re-grouping won't immediately pull the volume back in.
            tx.execute(
                "UPDATE series SET is_auto_grouped = 0, grouping_locked = 1 WHERE id = ?1",
                params![old_series_id],
            )?;

            // Clear old series manual cover if it pointed to an image inside the split volume.
            tx.execute(
                "UPDATE series SET cover_image_id = NULL
                 WHERE id = ?1 AND cover_image_id IN (
                     SELECT id FROM images WHERE volume_id = ?2
                 )",
                params![old_series_id, volume_id],
            )?;

            reindex_series_volumes_tx(&tx, old_series_id)?;
            tx.commit()?;
            Ok(new_series_id)
        })
    }

    /// Persists a manual drag-and-drop order for series/folders in Biblioteca (`sort_order = 0..n`).
    pub fn reorder_series(&self, ordered_series_ids: &[i64]) -> Result<(), OpsisError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let mut stmt = tx.prepare("UPDATE series SET sort_order = ?1 WHERE id = ?2")?;
            for (idx, &series_id) in ordered_series_ids.iter().enumerate() {
                stmt.execute(params![idx as i64, series_id])?;
            }
            drop(stmt);
            tx.commit()?;
            Ok(())
        })
    }

    /// Renames a series logically inside SQLite without modifying folders on disk.
    /// Sets `grouping_locked = 1` so future incremental scans never overwrite the user's name.
    pub fn rename_series(&self, series_id: i64, new_name: &str) -> Result<String, OpsisError> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return Err(OpsisError::InvalidPath(
                "El nombre de la serie no puede estar vacío.".into(),
            ));
        }
        self.with_conn(|conn| {
            let updated = conn.execute(
                "UPDATE series SET display_name = ?1, grouping_locked = 1 WHERE id = ?2",
                params![trimmed, series_id],
            )?;
            if updated == 0 {
                return Err(OpsisError::InvalidPath(
                    "No se encontró la serie seleccionada.".into(),
                ));
            }
            Ok(trimmed.to_string())
        })
    }

    /// Renames a chapter/volume logically inside SQLite (`volumes.folder_name`) without modifying
    /// folders on disk. Locks the parent series (`grouping_locked = 1`) so future re-scans never
    /// regroup or reorder it based on the changed logical name.
    pub fn rename_volume(&self, volume_id: i64, new_name: &str) -> Result<String, OpsisError> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return Err(OpsisError::InvalidPath(
                "El nombre del capítulo no puede estar vacío.".into(),
            ));
        }
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let series_id: Option<i64> = tx
                .query_row(
                    "SELECT series_id FROM volumes WHERE id = ?1",
                    params![volume_id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(sid) = series_id else {
                return Err(OpsisError::InvalidPath(
                    "No se encontró el capítulo seleccionado.".into(),
                ));
            };
            tx.execute(
                "UPDATE volumes SET folder_name = ?1 WHERE id = ?2",
                params![trimmed, volume_id],
            )?;
            tx.execute(
                "UPDATE series SET grouping_locked = 1 WHERE id = ?1",
                params![sid],
            )?;
            tx.commit()?;
            Ok(trimmed.to_string())
        })
    }

    /// Persists a manual drag-and-drop order for volumes/chapters inside a series (`order_index = 0..n`).
    /// Sets `grouping_locked = 1` on the series so future re-scans never revert the manual order.
    pub fn reorder_volumes(
        &self,
        series_id: i64,
        ordered_volume_ids: &[i64],
    ) -> Result<(), OpsisError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let existing: HashSet<i64> = {
                let mut stmt = tx.prepare("SELECT id FROM volumes WHERE series_id = ?1")?;
                let rows = stmt.query_map(params![series_id], |r| r.get::<_, i64>(0))?;
                rows.collect::<Result<HashSet<_>, _>>()?
            };
            if existing.len() != ordered_volume_ids.len() {
                return Err(OpsisError::InvalidPath(
                    "La lista de capítulos no coincide con los volúmenes de la serie".into(),
                ));
            }
            for &vid in ordered_volume_ids {
                if !existing.contains(&vid) {
                    return Err(OpsisError::InvalidPath(format!(
                        "El capítulo {} no pertenece a la serie {}",
                        vid, series_id
                    )));
                }
            }
            for (pos, &volume_id) in ordered_volume_ids.iter().enumerate() {
                tx.execute(
                    "UPDATE volumes SET order_index = ?1 WHERE id = ?2 AND series_id = ?3",
                    params![pos as i64, volume_id, series_id],
                )?;
            }
            tx.execute(
                "UPDATE series SET grouping_locked = 1 WHERE id = ?1",
                params![series_id],
            )?;
            tx.commit()?;
            Ok(())
        })
    }

    /// Triggers conservative automatic grouping of sequential folders in a library.
    /// Respects all series with `grouping_locked = 1`.
    pub fn regroup_library(&self, library_id: i64) -> Result<usize, OpsisError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let groups = auto_group_library_series_tx(&tx, library_id)?;
            tx.commit()?;
            Ok(groups)
        })
    }
}

fn reindex_series_volumes_tx(tx: &rusqlite::Transaction<'_>, series_id: i64) -> Result<(), OpsisError> {
    let mut vols: Vec<(i64, String)> = {
        let mut stmt =
            tx.prepare("SELECT id, folder_name FROM volumes WHERE series_id = ?1")?;
        let rows = stmt.query_map(params![series_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    vols.sort_by(|a, b| {
        let pa = parse_folder_sequence(&a.1);
        let pb = parse_folder_sequence(&b.1);
        pa.index_value
            .unwrap_or(u64::MAX)
            .cmp(&pb.index_value.unwrap_or(u64::MAX))
            .then_with(|| {
                pa.index_end_value
                    .unwrap_or(u64::MAX)
                    .cmp(&pb.index_end_value.unwrap_or(u64::MAX))
            })
            .then_with(|| pa.index_suffix.cmp(&pb.index_suffix))
            .then_with(|| fold_ascii_lower(&a.1).cmp(&fold_ascii_lower(&b.1)))
    });

    for (idx, (vid, _)) in vols.iter().enumerate() {
        tx.execute(
            "UPDATE volumes SET order_index = ?1 WHERE id = ?2",
            params![idx as i64, vid],
        )?;
    }
    Ok(())
}

/// Conservatively groups sequential folders inside `library_id` that are NOT locked
/// (`grouping_locked = 0`).
///
/// A group is only formed when **2 or more volumes** share `(parent_context, normalized_base)`
/// AND have **distinct** sequence indices (primary, end, suffix). This prevents merging
/// unrelated folders or nested folders like `Obra/Tomo 1/Cap 01` and `Obra/Tomo 2/Cap 01`.
pub fn auto_group_library_series_tx(
    tx: &rusqlite::Transaction<'_>,
    library_id: i64,
) -> Result<usize, OpsisError> {
    #[derive(Clone)]
    struct EligibleVolume {
        volume_id: i64,
        series_id: i64,
        folder_name: String,
        display_base: String,
        index_value: u64,
        index_end_value: u64,
        index_suffix: Option<char>,
    }

    let rows: Vec<(i64, i64, String, String)> = {
        let mut stmt = tx.prepare(
            "SELECT v.id, v.series_id, v.folder_name, s.parent_context
             FROM volumes v
             JOIN series s ON s.id = v.series_id
             WHERE s.library_id = ?1 AND s.grouping_locked = 0",
        )?;
        let iter = stmt.query_map(params![library_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
        iter.collect::<Result<Vec<_>, _>>()?
    };

    let mut buckets: HashMap<(String, String), Vec<EligibleVolume>> = HashMap::new();
    for (vid, sid, folder_name, parent_context) in rows {
        let parsed = parse_folder_sequence(&folder_name);
        if !parsed.is_grouped_candidate {
            continue;
        }
        let Some(idx_val) = parsed.index_value else {
            continue;
        };
        let idx_end = parsed.index_end_value.unwrap_or(idx_val);
        let key = (parent_context, parsed.normalized_base);
        buckets.entry(key).or_default().push(EligibleVolume {
            volume_id: vid,
            series_id: sid,
            folder_name,
            display_base: parsed.display_base,
            index_value: idx_val,
            index_end_value: idx_end,
            index_suffix: parsed.index_suffix,
        });
    }

    let mut grouped_count = 0usize;
    for ((parent_context, norm_base), mut items) in buckets {
        if items.len() < 2 {
            continue;
        }
        // Require distinct sequence indices/ranges to reduce false positives.
        let distinct_indices: HashSet<(u64, u64, Option<char>)> = items
            .iter()
            .map(|i| (i.index_value, i.index_end_value, i.index_suffix))
            .collect();
        if distinct_indices.len() < 2 {
            continue;
        }

        items.sort_by(|a, b| {
            a.index_value
                .cmp(&b.index_value)
                .then_with(|| a.index_end_value.cmp(&b.index_end_value))
                .then_with(|| a.index_suffix.cmp(&b.index_suffix))
                .then_with(|| fold_ascii_lower(&a.folder_name).cmp(&fold_ascii_lower(&b.folder_name)))
        });

        let display_name = items[0].display_base.clone();
        // Reuse an unlocked series that already matches this base key if present,
        // otherwise reuse the first item's series.
        let existing_target: Option<i64> = tx
            .query_row(
                "SELECT id FROM series
                 WHERE library_id = ?1 AND parent_context = ?2 AND normalized_key = ?3
                   AND grouping_locked = 0
                 ORDER BY id ASC LIMIT 1",
                params![library_id, parent_context, norm_base],
                |r| r.get(0),
            )
            .optional()?;

        let target_series_id = match existing_target {
            Some(id) => {
                tx.execute(
                    "UPDATE series SET display_name = ?1, normalized_key = ?2, is_auto_grouped = 1
                     WHERE id = ?3",
                    params![display_name, norm_base, id],
                )?;
                id
            }
            None => {
                let first_sid = items[0].series_id;
                tx.execute(
                    "UPDATE series SET display_name = ?1, normalized_key = ?2, is_auto_grouped = 1
                     WHERE id = ?3",
                    params![display_name, norm_base, first_sid],
                )?;
                first_sid
            }
        };

        let mut old_series_ids: HashSet<i64> = HashSet::new();
        for (order_idx, item) in items.iter().enumerate() {
            if item.series_id != target_series_id {
                old_series_ids.insert(item.series_id);
            }
            tx.execute(
                "UPDATE volumes SET series_id = ?1, order_index = ?2 WHERE id = ?3",
                params![target_series_id, order_idx as i64, item.volume_id],
            )?;
        }

        // Remove any unlocked series left empty after moving their volumes.
        for old_sid in old_series_ids {
            tx.execute(
                "DELETE FROM series
                 WHERE id = ?1 AND grouping_locked = 0
                   AND NOT EXISTS (SELECT 1 FROM volumes v WHERE v.series_id = ?1)",
                params![old_sid],
            )?;
        }

        grouped_count += 1;
    }

    Ok(grouped_count)
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initializes_schema_and_resolves_default_vs_manual_cover() {
        let db = Database::open_in_memory().unwrap();
        let lib_id = db.upsert_library("Fotos", "/fotos").unwrap();
        let (series_id, vol_id, img1, img2) = db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO series (library_id, display_name, normalized_key, parent_context, created_at)
                     VALUES (?1, 'Playa', 'playa', '', 0)",
                    params![lib_id],
                )?;
                let sid = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO volumes (series_id, folder_path, folder_name, file_count)
                     VALUES (?1, '/fotos/Playa', 'Playa', 2)",
                    params![sid],
                )?;
                let vid = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO images (volume_id, file_path, file_name, extension, size_bytes, mtime_ms,
                        natural_sort_key, sort_index, content_fingerprint, thumb_cache_key, format_status)
                     VALUES (?1, '/fotos/Playa/01.png', '01.png', 'png', 100, 1, '01.png', 0, 'fp1', 'fp1', 'ok')",
                    params![vid],
                )?;
                let i1 = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO images (volume_id, file_path, file_name, extension, size_bytes, mtime_ms,
                        natural_sort_key, sort_index, content_fingerprint, thumb_cache_key, format_status)
                     VALUES (?1, '/fotos/Playa/02.png', '02.png', 'png', 100, 1, '02.png', 1, 'fp2', 'fp2', 'ok')",
                    params![vid],
                )?;
                let i2 = conn.last_insert_rowid();
                Ok((sid, vid, i1, i2))
            })
            .unwrap();

        // Default cover is always the first image (img1).
        let vols = db.list_volumes(series_id).unwrap();
        assert_eq!(vols[0].effective_cover_image_id, Some(img1));

        // Manual override via validated API selects img2, and rejects invalid IDs.
        db.set_volume_cover(vol_id, Some(img2)).unwrap();
        db.set_series_cover(series_id, Some(img2)).unwrap();
        assert!(db.set_volume_cover(vol_id, Some(999_999)).is_err());
        assert!(db.set_series_cover(series_id, Some(999_999)).is_err());
        let vols = db.list_volumes(series_id).unwrap();
        assert_eq!(vols[0].effective_cover_image_id, Some(img2));
        let series = db.list_series(lib_id).unwrap();
        assert_eq!(series[0].effective_cover_image_id, Some(img2));

        // Resetting back to None restores default first image (img1).
        db.set_volume_cover(vol_id, None).unwrap();
        db.set_series_cover(series_id, None).unwrap();
        let vols = db.list_volumes(series_id).unwrap();
        assert_eq!(vols[0].effective_cover_image_id, Some(img1));
        let series = db.list_series(lib_id).unwrap();
        assert_eq!(series[0].effective_cover_image_id, Some(img1));

        // Manual override again then deleting img2 resets cover seamlessly back to img1.
        db.set_volume_cover(vol_id, Some(img2)).unwrap();
        db.with_conn(|conn| {
            conn.execute("DELETE FROM images WHERE id = ?1", params![img2])?;
            // Simulate app clearing dangling cover_image_id (or ON DELETE SET NULL once FK defined)
            let vols_before_clear = conn.query_row(
                "SELECT id FROM images WHERE id = (SELECT cover_image_id FROM volumes WHERE id = ?1)",
                params![vol_id],
                |r| r.get::<_, i64>(0),
            ).optional()?;
            assert!(vols_before_clear.is_none());
            Ok(())
        })
        .unwrap();
        let vols = db.list_volumes(series_id).unwrap();
        assert_eq!(vols[0].effective_cover_image_id, Some(img1));
    }

    #[test]
    fn manages_app_settings_and_library_items_query() {
        let db = Database::open_in_memory().unwrap();
        assert_eq!(
            db.get_app_settings().unwrap().startup_auto_scan_library_id,
            None
        );

        let lib_id = db.upsert_library("Colección", "/coleccion").unwrap();
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO series (library_id, display_name, normalized_key, parent_context, created_at)
                 VALUES (?1, 'Manga A', 'manga a', '', 0)",
                params![lib_id],
            )?;
            let s1 = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO volumes (series_id, folder_path, folder_name, order_index, file_count)
                 VALUES (?1, '/coleccion/Manga A/Cap 1', 'Cap 1', 0, 1),
                        (?1, '/coleccion/Manga A/Cap 2', 'Cap 2', 1, 1)",
                params![s1],
            )?;
            let v1: i64 = conn.query_row(
                "SELECT id FROM volumes WHERE folder_path = '/coleccion/Manga A/Cap 1'",
                [],
                |r| r.get(0),
            )?;
            conn.execute(
                "INSERT INTO images (volume_id, file_path, file_name, extension, size_bytes, mtime_ms,
                    natural_sort_key, sort_index, content_fingerprint, thumb_cache_key, format_status)
                 VALUES (?1, '/coleccion/Manga A/Cap 1/01.png', '01.png', 'png', 10, 1, '01.png', 0, 'f1', 'f1', 'ok')",
                params![v1],
            )?;

            conn.execute(
                "INSERT INTO series (library_id, display_name, normalized_key, parent_context, created_at)
                 VALUES (?1, 'Album Solo', 'album solo', '', 0)",
                params![lib_id],
            )?;
            let s2 = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO volumes (series_id, folder_path, folder_name, order_index, file_count)
                 VALUES (?1, '/coleccion/Album Solo', 'Album Solo', 0, 0)",
                params![s2],
            )?;
            Ok(())
        })
        .unwrap();

        let items = db.list_library_items().unwrap();
        assert_eq!(items.len(), 2);
        let manga = items.iter().find(|i| i.display_name == "Manga A").unwrap();
        assert_eq!(manga.volume_count, 2);
        assert_eq!(manga.total_images, 1);
        assert_eq!(manga.single_volume_id, None);
        assert!(manga.effective_cover_image_id.is_some());

        let album = items.iter().find(|i| i.display_name == "Album Solo").unwrap();
        assert_eq!(album.volume_count, 1);
        assert!(album.single_volume_id.is_some());

        assert!(db.set_startup_auto_scan_root(Some(999_999)).is_err());
        db.set_startup_auto_scan_root(Some(lib_id)).unwrap();
        assert_eq!(
            db.get_app_settings().unwrap().startup_auto_scan_library_id,
            Some(lib_id)
        );

        db.remove_library(lib_id).unwrap();
        assert_eq!(
            db.get_app_settings().unwrap().startup_auto_scan_library_id,
            None
        );
    }

    #[test]
    fn reorders_and_renames_series_and_reorders_volumes() {
        let db = Database::open_in_memory().unwrap();
        let lib_id = db.upsert_library("Lib", "/lib").unwrap();
        let (s1, s2, v1, v2) = db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO series (library_id, display_name, normalized_key, parent_context, sort_order, created_at)
                     VALUES (?1, 'Alpha', 'alpha', '', 0, 0)",
                    params![lib_id],
                )?;
                let s1 = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO series (library_id, display_name, normalized_key, parent_context, sort_order, created_at)
                     VALUES (?1, 'Beta', 'beta', '', 1, 0)",
                    params![lib_id],
                )?;
                let s2 = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO volumes (series_id, folder_path, folder_name, order_index, file_count)
                     VALUES (?1, '/lib/Alpha/Cap 1', 'Cap 1', 0, 0)",
                    params![s1],
                )?;
                let v1 = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO volumes (series_id, folder_path, folder_name, order_index, file_count)
                     VALUES (?1, '/lib/Alpha/Cap 2', 'Cap 2', 1, 0)",
                    params![s1],
                )?;
                let v2 = conn.last_insert_rowid();
                Ok((s1, s2, v1, v2))
            })
            .unwrap();

        // Reorder series: Beta before Alpha
        db.reorder_series(&[s2, s1]).unwrap();
        let items = db.list_library_items().unwrap();
        assert_eq!(items[0].series_id, s2);
        assert_eq!(items[1].series_id, s1);

        // Rename series trims input, rejects empty, and locks grouping
        assert!(db.rename_series(s1, "   ").is_err());
        let saved = db.rename_series(s1, "  Mi Serie Nueva  ").unwrap();
        assert_eq!(saved, "Mi Serie Nueva");
        let items = db.list_library_items().unwrap();
        let alpha = items.iter().find(|i| i.series_id == s1).unwrap();
        assert_eq!(alpha.display_name, "Mi Serie Nueva");
        assert!(alpha.grouping_locked);

        // Reorder volumes inside s1
        db.reorder_volumes(s1, &[v2, v1]).unwrap();
        let vols = db.list_volumes(s1).unwrap();
        assert_eq!(vols[0].id, v2);
        assert_eq!(vols[0].order_index, 0);
        assert_eq!(vols[1].id, v1);
        assert_eq!(vols[1].order_index, 1);
        assert!(db.reorder_volumes(s1, &[v2]).is_err());

        // Rename volume trims input, rejects empty, and keeps parent series locked
        assert!(db.rename_volume(v1, "   ").is_err());
        assert!(db.rename_volume(999_999, "Inexistente").is_err());
        let saved_vol = db.rename_volume(v1, "  Capítulo 1 - Revisado  ").unwrap();
        assert_eq!(saved_vol, "Capítulo 1 - Revisado");
        let vols_after = db.list_volumes(s1).unwrap();
        let renamed_vol = vols_after.iter().find(|v| v.id == v1).unwrap();
        assert_eq!(renamed_vol.folder_name, "Capítulo 1 - Revisado");
    }
}
