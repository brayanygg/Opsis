use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};

use crate::models::{ImageDto, LibraryDto, SeriesDto, VisorError, VolumeDto};

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

impl Database {
    pub fn open(db_path: &Path) -> Result<Self, VisorError> {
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
    pub fn open_in_memory() -> Result<Self, VisorError> {
        let conn = Connection::open_in_memory()?;
        Self::configure_and_migrate(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn with_conn<T, F>(&self, f: F) -> Result<T, VisorError>
    where
        F: FnOnce(&mut Connection) -> Result<T, VisorError>,
    {
        let mut guard = self
            .conn
            .lock()
            .map_err(|_| VisorError::Internal("No se pudo bloquear la conexión SQLite".into()))?;
        f(&mut guard)
    }

    fn configure_and_migrate(conn: &Connection) -> Result<(), VisorError> {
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
        Ok(())
    }

    pub fn upsert_library(&self, name: &str, root_path: &str) -> Result<i64, VisorError> {
        self.with_conn(|conn| {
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

    pub fn mark_library_scanned(&self, library_id: i64) -> Result<(), VisorError> {
        let now = now_ms();
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE libraries SET last_scanned_at = ?1 WHERE id = ?2",
                params![now, library_id],
            )?;
            Ok(())
        })
    }

    pub fn list_libraries(&self) -> Result<Vec<LibraryDto>, VisorError> {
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

    pub fn remove_library(&self, library_id: i64) -> Result<(), VisorError> {
        self.with_conn(|conn| {
            conn.execute("DELETE FROM libraries WHERE id = ?1", params![library_id])?;
            Ok(())
        })
    }

    pub fn list_series(&self, library_id: i64) -> Result<Vec<SeriesDto>, VisorError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT s.id, s.library_id, s.display_name, s.normalized_key,
                        s.parent_context, s.cover_image_id, s.is_auto_grouped, s.sort_order,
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
                        sort_order: row.get(7)?,
                        volume_count: row.get(8)?,
                        image_count: row.get(9)?,
                        effective_cover_image_id: row.get(10)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn list_volumes(&self, series_id: i64) -> Result<Vec<VolumeDto>, VisorError> {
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
                        ) AS effective_cover_image_id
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
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn list_images(&self, volume_id: i64) -> Result<Vec<ImageDto>, VisorError> {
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

    /// Look up the file path, extension, thumb cache key and format status for an image ID.
    /// Used by the `img://` and `thumb://` custom URI schemes so the WebView never supplies arbitrary paths.
    pub fn get_image_media_ref(
        &self,
        image_id: i64,
    ) -> Result<Option<(String, String, String, String)>, VisorError> {
        self.with_conn(|conn| {
            let row = conn
                .query_row(
                    "SELECT file_path, extension, thumb_cache_key, format_status
                     FROM images WHERE id = ?1",
                    params![image_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            Ok(row)
        })
    }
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

        // Manual override selects img2.
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE volumes SET cover_image_id = ?1 WHERE id = ?2",
                params![img2, vol_id],
            )?;
            Ok(())
        })
        .unwrap();
        let vols = db.list_volumes(series_id).unwrap();
        assert_eq!(vols[0].effective_cover_image_id, Some(img2));

        // Deleting img2 resets cover seamlessly back to img1.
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
}
