use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::db::{now_ms, Database};
use crate::metadata::{compute_content_fingerprint, lowercase_extension};
use crate::models::OpsisError;
use crate::paths::{
    basic_normalized_key, compute_parent_context, display_name_from_normalized, normalize_path_str,
    normalize_raw_str, to_native_path,
};
use crate::sequence::sort_and_score_names;

static BATCH_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileOpPlanRequest {
    pub volume_id: i64,
    /// "rename" | "move"
    pub mode: String,
    /// Required when `mode == "move"`.
    pub target_folder: Option<String>,
    /// Optional filename prefix when renaming sequentially (e.g. `"playa_"`).
    pub prefix: Option<String>,
    /// Starting index for sequential rename (defaults to 1).
    pub start_index: Option<u64>,
    /// Zero-padding width for sequential numbers (e.g. `3` -> `001`).
    pub zero_pad: Option<usize>,
    /// When `mode == "move"`, whether to also rename sequentially in the target folder.
    pub rename_on_move: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedOpDto {
    pub image_id: i64,
    pub op_order: i64,
    pub op_type: String, // "rename" | "move"
    pub source_path: String,
    pub source_name: String,
    pub target_path: String,
    pub target_name: String,
    pub temp_path: Option<String>,
    pub expected_size_bytes: i64,
    pub expected_mtime_ms: i64,
    pub is_no_op: bool,
    pub is_cycle_member: bool,
    pub is_cross_device: bool,
    pub warnings: Vec<String>,
    pub blocking_errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileOpPlanDto {
    pub volume_id: i64,
    pub mode: String,
    pub total_ops: usize,
    pub active_ops: usize,
    pub no_op_count: usize,
    pub cycle_count: usize,
    pub cross_device_count: usize,
    pub has_blocking_errors: bool,
    pub global_warnings: Vec<String>,
    pub ops: Vec<PlannedOpDto>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchSummaryDto {
    pub batch_id: String,
    pub op_type: String,
    pub status: String,
    pub total_ops: i64,
    pub applied_ops: i64,
    pub failed_ops: i64,
    pub reverted_ops: i64,
    pub created_at: i64,
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchExecutionResultDto {
    pub batch_id: String,
    pub status: String,
    pub applied: usize,
    pub failed: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteResultDto {
    pub deleted_count: usize,
    pub failed_count: usize,
    pub deleted_image_ids: Vec<i64>,
    pub affected_volume_ids: Vec<i64>,
    pub errors: Vec<String>,
}

/// Permanently deletes the specified images from disk and SQLite.
/// This operation is irreversible and is not recorded in the undo journal.
/// Updates `volumes.file_count` and clears dangling `cover_image_id` references so
/// covers automatically fall back to the first remaining image.
pub fn delete_images_permanently(
    db: &Database,
    image_ids: &[i64],
) -> Result<DeleteResultDto, OpsisError> {
    let unique_ids: Vec<i64> = {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for &id in image_ids {
            if seen.insert(id) {
                out.push(id);
            }
        }
        out
    };

    if unique_ids.is_empty() {
        return Ok(DeleteResultDto {
            deleted_count: 0,
            failed_count: 0,
            deleted_image_ids: Vec::new(),
            affected_volume_ids: Vec::new(),
            errors: Vec::new(),
        });
    }

    let targets: Vec<(i64, i64, String, String)> = db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, volume_id, file_path, file_name FROM images WHERE id = ?1",
        )?;
        let mut list = Vec::new();
        for &id in &unique_ids {
            if let Some(row) = stmt
                .query_row(params![id], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                })
                .optional()?
            {
                list.push(row);
            }
        }
        Ok(list)
    })?;

    let mut deleted_ids: Vec<i64> = Vec::new();
    let mut affected_volumes: HashSet<i64> = HashSet::new();
    let mut errors: Vec<String> = Vec::new();
    let mut failed_count = 0usize;

    for (id, volume_id, file_path, file_name) in targets {
        let native = to_native_path(&file_path);
        match fs::remove_file(&native) {
            Ok(()) => {
                deleted_ids.push(id);
                affected_volumes.insert(volume_id);
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                // File is already absent on disk; remove stale DB record and report notice.
                deleted_ids.push(id);
                affected_volumes.insert(volume_id);
                errors.push(format!(
                    "{}: el archivo ya no existía en disco (registro eliminado de Opsis).",
                    file_name
                ));
            }
            Err(err) => {
                failed_count += 1;
                errors.push(format!("{}: no se pudo eliminar ({}).", file_name, err));
            }
        }
    }

    if !deleted_ids.is_empty() {
        db.with_conn(|conn| {
            let tx = conn.transaction()?;
            for &id in &deleted_ids {
                tx.execute(
                    "UPDATE volumes SET cover_image_id = NULL WHERE cover_image_id = ?1",
                    params![id],
                )?;
                tx.execute(
                    "UPDATE series SET cover_image_id = NULL WHERE cover_image_id = ?1",
                    params![id],
                )?;
                tx.execute("DELETE FROM images WHERE id = ?1", params![id])?;
            }
            for &vid in &affected_volumes {
                let count: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM images WHERE volume_id = ?1",
                    params![vid],
                    |r| r.get(0),
                )?;
                tx.execute(
                    "UPDATE volumes SET file_count = ?1 WHERE id = ?2",
                    params![count, vid],
                )?;
            }
            tx.commit()?;
            Ok(())
        })?;
    }

    let mut affected_volume_ids: Vec<i64> = affected_volumes.into_iter().collect();
    affected_volume_ids.sort_unstable();

    Ok(DeleteResultDto {
        deleted_count: deleted_ids.len(),
        failed_count,
        deleted_image_ids: deleted_ids,
        affected_volume_ids,
        errors,
    })
}

/// Validates a single filename component for cross-platform (Windows + Linux) safety.
/// Returns `(blocking_errors, warnings)`.
pub fn validate_filename_portable(file_name: &str) -> (Vec<String>, Vec<String>) {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    if file_name.is_empty() || file_name == "." || file_name == ".." {
        errors.push("Nombre de archivo vacío o inválido.".to_string());
        return (errors, warnings);
    }

    if file_name.len() > 255 {
        errors.push("El nombre supera el límite de 255 bytes.".to_string());
    }

    for ch in file_name.chars() {
        if matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            || (ch as u32) < 0x20
        {
            errors.push(format!("Carácter no permitido en Windows/multiplataforma: {:?}", ch));
            break;
        }
    }

    if file_name.ends_with(' ') || file_name.ends_with('.') {
        errors.push("El nombre no puede terminar en espacio ni punto (Windows).".to_string());
    }

    let stem = file_name
        .split_once('.')
        .map(|(s, _)| s)
        .unwrap_or(file_name)
        .to_ascii_uppercase();
    if is_windows_reserved_stem(&stem) {
        errors.push(format!("Nombre reservado de Windows: {}", stem));
    }

    if file_name.chars().count() > 180 {
        warnings.push("Nombre muy largo; podría complicar rutas en Windows.".to_string());
    }

    (errors, warnings)
}

fn is_windows_reserved_stem(upper_stem: &str) -> bool {
    matches!(
        upper_stem,
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn make_unique_batch_id() -> String {
    let seq = BATCH_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("batch-{}-{}-{}", now_ms(), std::process::id(), seq)
}

fn make_temp_path_in_same_dir(source_norm: &str, tag: &str, order: usize, ext: &str) -> String {
    let parent = source_norm
        .rsplit_once('/')
        .map(|(p, _)| p)
        .unwrap_or(".");
    let suffix = if ext.is_empty() {
        String::new()
    } else {
        format!(".{}", ext)
    };
    format!("{}/.opsis_tmp_{}_{}{}", parent, tag, order, suffix)
}

fn nearest_existing_ancestor(path: &Path) -> Option<PathBuf> {
    let mut cur = Some(path);
    while let Some(p) = cur {
        if p.exists() {
            return Some(p.to_path_buf());
        }
        cur = p.parent();
    }
    None
}

/// Checks if moving `src` to `dst` crosses filesystem/device boundaries (`EXDEV`).
pub fn is_cross_device_move(src: &Path, dst: &Path) -> bool {
    let Some(src_anc) = src.parent().and_then(nearest_existing_ancestor).or_else(|| nearest_existing_ancestor(src)) else {
        return false;
    };
    let Some(dst_anc) = dst.parent().and_then(nearest_existing_ancestor).or_else(|| nearest_existing_ancestor(dst)) else {
        return false;
    };

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (fs::metadata(&src_anc), fs::metadata(&dst_anc)) {
            (Ok(sm), Ok(dm)) => sm.dev() != dm.dev(),
            _ => false,
        }
    }

    #[cfg(windows)]
    {
        let sr = src_anc.to_string_lossy().to_ascii_lowercase();
        let dr = dst_anc.to_string_lossy().to_ascii_lowercase();
        sr.get(0..2) != dr.get(0..2)
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = (src_anc, dst_anc);
        false
    }
}

fn is_cross_device_error(err: &std::io::Error) -> bool {
    // Unix EXDEV = 18; Windows ERROR_NOT_SAME_DEVICE = 17
    matches!(err.raw_os_error(), Some(18) | Some(17))
}

/// Builds a dry-run plan for renaming or moving all images in `volume_id`
/// according to the current effective order (`COALESCE(custom_order, sort_index)`).
pub fn build_plan(db: &Database, req: &FileOpPlanRequest) -> Result<FileOpPlanDto, OpsisError> {
    let mode = req.mode.trim().to_ascii_lowercase();
    if mode != "rename" && mode != "move" {
        return Err(OpsisError::InvalidPath(format!(
            "Modo de operación no soportado: {}",
            req.mode
        )));
    }

    let images = db.list_images(req.volume_id)?;
    let mut global_warnings = Vec::new();

    if images.is_empty() {
        return Ok(FileOpPlanDto {
            volume_id: req.volume_id,
            mode,
            total_ops: 0,
            active_ops: 0,
            no_op_count: 0,
            cycle_count: 0,
            cross_device_count: 0,
            has_blocking_errors: false,
            global_warnings: vec!["No hay imágenes en este volumen.".to_string()],
            ops: Vec::new(),
        });
    }

    let prefix = req.prefix.as_deref().unwrap_or("");
    let start_index = req.start_index.unwrap_or(1);
    let max_index = start_index.saturating_add(images.len().saturating_sub(1) as u64);
    let auto_pad = max_index.to_string().len().max(2);
    let zero_pad = req.zero_pad.unwrap_or(auto_pad).clamp(1, 10);
    let rename_on_move = req.rename_on_move.unwrap_or(false);

    let target_dir_norm = if mode == "move" {
        let raw = req.target_folder.as_deref().unwrap_or("").trim();
        if raw.is_empty() {
            return Err(OpsisError::InvalidPath(
                "Debes seleccionar una carpeta de destino.".to_string(),
            ));
        }
        let native = to_native_path(&normalize_raw_str(raw));
        let norm = normalize_path_str(&native);
        let anc = nearest_existing_ancestor(&native);
        if let Some(a) = anc {
            if let Ok(meta) = fs::metadata(&a) {
                if meta.permissions().readonly() {
                    global_warnings.push(
                        "La carpeta de destino (o su padre) parece de solo lectura.".to_string(),
                    );
                }
            }
        }
        Some(norm)
    } else {
        None
    };

    // Build initial raw ops.
    let mut ops: Vec<PlannedOpDto> = Vec::with_capacity(images.len());
    let mut active_sources_lower: HashSet<String> = HashSet::new();
    let mut source_to_idx: HashMap<String, usize> = HashMap::new();

    let preview_tag = format!("p{}", now_ms() % 1_000_000);

    for (pos, img) in images.iter().enumerate() {
        let src_dir = img
            .file_path
            .rsplit_once('/')
            .map(|(p, _)| p)
            .unwrap_or(".");
        let dst_dir = target_dir_norm.as_deref().unwrap_or(src_dir);

        let should_rename = mode == "rename" || rename_on_move;
        let target_name = if should_rename {
            let num = start_index.saturating_add(pos as u64);
            let ext_part = if img.extension.is_empty() {
                String::new()
            } else {
                format!(".{}", img.extension)
            };
            format!("{}{:0width$}{}", prefix, num, ext_part, width = zero_pad)
        } else {
            img.file_name.clone()
        };

        let target_path = if dst_dir == "/" {
            format!("/{}", target_name)
        } else {
            format!("{}/{}", dst_dir, target_name)
        };

        let (mut blocking_errors, mut warnings) = validate_filename_portable(&target_name);
        if target_path.chars().count() > 240 {
            warnings.push(format!(
                "Ruta larga ({} caracteres); podría superar MAX_PATH en Windows.",
                target_path.chars().count()
            ));
        }

        let is_no_op = img.file_path == target_path;
        let src_native = to_native_path(&img.file_path);
        let dst_native = to_native_path(&target_path);

        if !src_native.is_file() {
            blocking_errors.push("El archivo origen ya no existe en disco.".to_string());
        }

        let is_cross_device =
            !is_no_op && mode == "move" && is_cross_device_move(&src_native, &dst_native);
        if is_cross_device {
            warnings.push("Cruce de partición (EXDEV): se usará copiar -> verificar -> borrar.".to_string());
        }

        let op_type = if dst_dir != src_dir {
            "move".to_string()
        } else {
            "rename".to_string()
        };

        if !is_no_op {
            active_sources_lower.insert(img.file_path.to_lowercase());
            source_to_idx.insert(img.file_path.to_lowercase(), ops.len());
        }

        ops.push(PlannedOpDto {
            image_id: img.id,
            op_order: pos as i64,
            op_type,
            source_path: img.file_path.clone(),
            source_name: img.file_name.clone(),
            target_path,
            target_name,
            temp_path: None,
            expected_size_bytes: img.size_bytes,
            expected_mtime_ms: img.mtime_ms,
            is_no_op,
            is_cycle_member: false,
            is_cross_device,
            warnings,
            blocking_errors,
        });
    }

    // 1. Detect duplicate destination collisions (case-insensitive for Windows parity).
    let mut target_counts: HashMap<String, usize> = HashMap::new();
    for op in &ops {
        let key = op.target_path.to_lowercase();
        *target_counts.entry(key).or_insert(0) += 1;
    }
    for op in &mut ops {
        let key = op.target_path.to_lowercase();
        if target_counts.get(&key).copied().unwrap_or(0) > 1 {
            op.blocking_errors
                .push("Colisión: dos o más archivos apuntan al mismo nombre destino (sin distinguir mayúsculas).".to_string());
        }
    }

    // 2. Detect collisions with existing files OUTSIDE this batch (including case-insensitive siblings).
    let mut sibling_cache: HashMap<String, HashMap<String, String>> = HashMap::new();
    for op in &mut ops {
        if op.is_no_op {
            continue;
        }
        let target_lower = op.target_path.to_lowercase();
        let src_lower = op.source_path.to_lowercase();

        // Case-only rename (`foto.jpg` -> `FOTO.jpg`) always requires a two-phase temp step.
        if target_lower == src_lower && op.source_path != op.target_path {
            op.is_cycle_member = true;
            op.temp_path = Some(make_temp_path_in_same_dir(
                &op.source_path,
                &preview_tag,
                op.op_order as usize,
                &lowercase_extension(Path::new(&op.source_path)).unwrap_or_default(),
            ));
            op.warnings
                .push("Renombrado solo de mayúsculas/minúsculas: se usará paso temporal seguro.".to_string());
            continue;
        }

        // If target matches another active source in this batch, it's a cycle/chain (not external collision).
        if active_sources_lower.contains(&target_lower) {
            op.is_cycle_member = true;
            op.temp_path = Some(make_temp_path_in_same_dir(
                &op.source_path,
                &preview_tag,
                op.op_order as usize,
                &lowercase_extension(Path::new(&op.source_path)).unwrap_or_default(),
            ));
            continue;
        }

        // Otherwise check filesystem for an external existing file matching exact or case-folded path.
        let dst_dir = op
            .target_path
            .rsplit_once('/')
            .map(|(p, _)| p)
            .unwrap_or(".")
            .to_string();
        let dir_entries = sibling_cache.entry(dst_dir.clone()).or_insert_with(|| {
            let mut map = HashMap::new();
            if let Ok(read) = fs::read_dir(to_native_path(&dst_dir)) {
                for entry in read.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let full = if dst_dir == "/" {
                        format!("/{}", name)
                    } else {
                        format!("{}/{}", dst_dir, name)
                    };
                    map.insert(full.to_lowercase(), full);
                }
            }
            map
        });

        if let Some(existing_full) = dir_entries.get(&target_lower) {
            if existing_full.to_lowercase() != src_lower {
                op.blocking_errors.push(format!(
                    "Colisión con archivo existente en disco: {}",
                    display_name_from_normalized(existing_full)
                ));
            }
        }
    }

    // If op A writes to B's source path, mark B as staged too so two-phase execution is completely order-independent.
    let targets_hitting_sources: Vec<String> = ops
        .iter()
        .filter(|op| op.is_cycle_member)
        .map(|op| op.target_path.to_lowercase())
        .collect();
    for hit_src in targets_hitting_sources {
        if let Some(&b_idx) = source_to_idx.get(&hit_src) {
            if !ops[b_idx].is_cycle_member {
                ops[b_idx].is_cycle_member = true;
                let ext = lowercase_extension(Path::new(&ops[b_idx].source_path)).unwrap_or_default();
                ops[b_idx].temp_path = Some(make_temp_path_in_same_dir(
                    &ops[b_idx].source_path,
                    &preview_tag,
                    ops[b_idx].op_order as usize,
                    &ext,
                ));
            }
        }
    }

    let total_ops = ops.len();
    let no_op_count = ops.iter().filter(|o| o.is_no_op).count();
    let active_ops = total_ops.saturating_sub(no_op_count);
    let cycle_count = ops.iter().filter(|o| o.is_cycle_member).count();
    let cross_device_count = ops.iter().filter(|o| o.is_cross_device).count();
    let has_blocking_errors = ops.iter().any(|o| !o.blocking_errors.is_empty());

    if cycle_count > 0 {
        global_warnings.push(format!(
            "Se detectaron {} operaciones en ciclo/cadena; se ejecutarán en 2 fases con nombres temporales en el mismo directorio.",
            cycle_count
        ));
    }
    if cross_device_count > 0 {
        global_warnings.push(format!(
            "{} movimientos cruzan particiones (EXDEV); se verificará copia con BLAKE3 antes de borrar el origen.",
            cross_device_count
        ));
    }

    Ok(FileOpPlanDto {
        volume_id: req.volume_id,
        mode,
        total_ops,
        active_ops,
        no_op_count,
        cycle_count,
        cross_device_count,
        has_blocking_errors,
        global_warnings,
        ops,
    })
}

fn verify_file_unchanged(
    native_path: &Path,
    expected_size: i64,
    expected_mtime_ms: i64,
) -> Result<(), OpsisError> {
    let meta = fs::metadata(native_path).map_err(|_| {
        OpsisError::InvalidPath(format!(
            "El archivo no existe o no es accesible: {}",
            native_path.display()
        ))
    })?;
    let actual_size = meta.len() as i64;
    if actual_size != expected_size {
        return Err(OpsisError::InvalidPath(format!(
            "El archivo cambió de tamaño desde el dry-run ({} vs {} bytes).",
            actual_size, expected_size
        )));
    }
    let actual_mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    // Allow 1ms rounding difference across filesystems.
    if (actual_mtime - expected_mtime_ms).abs() > 2 {
        return Err(OpsisError::InvalidPath(
            "El archivo fue modificado externamente después de generar la previsualización."
                .to_string(),
        ));
    }
    Ok(())
}

/// Safely moves `src` to `dst`. If `fs::rename` fails with `EXDEV`, performs
/// `copy -> fsync -> verify size & BLAKE3 fingerprint -> remove src`.
fn move_file_safe(src: &Path, dst: &Path) -> Result<(), OpsisError> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(err) if is_cross_device_error(&err) => {
            let src_size = fs::metadata(src)?.len();
            let src_fp = compute_content_fingerprint(src, src_size)?;

            if let Err(copy_err) = fs::copy(src, dst) {
                let _ = fs::remove_file(dst);
                return Err(OpsisError::Io(copy_err));
            }
            // fsync destination file before verification.
            if let Ok(dst_file) = File::open(dst) {
                let _ = dst_file.sync_all();
            }
            let dst_size = fs::metadata(dst)?.len();
            let dst_fp = compute_content_fingerprint(dst, dst_size)?;
            if dst_size != src_size || dst_fp != src_fp {
                let _ = fs::remove_file(dst);
                return Err(OpsisError::Internal(
                    "Falló la verificación de integridad tras copia entre particiones; origen intacto.".into(),
                ));
            }
            fs::remove_file(src)?;
            Ok(())
        }
        Err(err) => Err(OpsisError::Io(err)),
    }
}

/// Executes a validated plan with full SQLite journal (`operation_batches` + `file_operations_journal`),
/// two-phase temp renames for cycles, stale-file verification, EXDEV fallback and DB re-sync.
pub fn execute_plan(
    db: &Database,
    req: &FileOpPlanRequest,
) -> Result<BatchExecutionResultDto, OpsisError> {
    let plan = build_plan(db, req)?;
    if plan.has_blocking_errors {
        return Err(OpsisError::InvalidPath(
            "El plan contiene errores bloqueantes; corrige las colisiones o nombres antes de ejecutar.".into(),
        ));
    }

    let active_ops: Vec<PlannedOpDto> = plan.ops.into_iter().filter(|o| !o.is_no_op).collect();
    if active_ops.is_empty() {
        return Ok(BatchExecutionResultDto {
            batch_id: String::new(),
            status: "completed".to_string(),
            applied: 0,
            failed: 0,
            errors: Vec::new(),
        });
    }

    let batch_id = make_unique_batch_id();
    let created_at = now_ms();
    let batch_op_type = plan.mode.clone();

    // Generate final unique temp paths tied to the real `batch_id`.
    let active_ops: Vec<PlannedOpDto> = active_ops
        .into_iter()
        .enumerate()
        .map(|(idx, mut op)| {
            if op.is_cycle_member {
                let ext = lowercase_extension(Path::new(&op.source_path)).unwrap_or_default();
                op.temp_path = Some(make_temp_path_in_same_dir(
                    &op.source_path,
                    &batch_id,
                    idx,
                    &ext,
                ));
            }
            op.op_order = idx as i64;
            op
        })
        .collect();

    // 1. Persist batch header & pending journal rows BEFORE mutating disk.
    db.with_conn(|conn| {
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO operation_batches (id, op_type, status, total_ops, created_at)
             VALUES (?1, ?2, 'in_progress', ?3, ?4)",
            params![batch_id, batch_op_type, active_ops.len() as i64, created_at],
        )?;
        for op in &active_ops {
            tx.execute(
                "INSERT INTO file_operations_journal (
                    batch_id, op_order, op_type, source_path, target_path, temp_path,
                    expected_size_bytes, expected_mtime_ms, status, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending', ?9)",
                params![
                    batch_id,
                    op.op_order,
                    op.op_type,
                    op.source_path,
                    op.target_path,
                    op.temp_path,
                    op.expected_size_bytes,
                    op.expected_mtime_ms,
                    created_at,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    })?;

    // 2. Phase A: stage all cycle/case-rename files to temp paths in the SAME directory.
    let mut staged_ops: Vec<&PlannedOpDto> = Vec::new();
    for op in active_ops.iter().filter(|o| o.temp_path.is_some()) {
        let src_native = to_native_path(&op.source_path);
        let tmp_native = to_native_path(op.temp_path.as_ref().unwrap());
        let step_res = verify_file_unchanged(
            &src_native,
            op.expected_size_bytes,
            op.expected_mtime_ms,
        )
        .and_then(|()| move_file_safe(&src_native, &tmp_native));

        match step_res {
            Ok(()) => {
                let _ = db.with_conn(|conn| {
                    conn.execute(
                        "UPDATE file_operations_journal SET status = 'staged'
                         WHERE batch_id = ?1 AND op_order = ?2",
                        params![batch_id, op.op_order],
                    )?;
                    Ok(())
                });
                staged_ops.push(op);
            }
            Err(err) => {
                let err_msg = err.to_string();
                let _ = db.with_conn(|conn| {
                    conn.execute(
                        "UPDATE file_operations_journal SET status = 'failed', error_message = ?1
                         WHERE batch_id = ?2 AND op_order = ?3",
                        params![err_msg, batch_id, op.op_order],
                    )?;
                    Ok(())
                });
                // Immediately restore any temp files already staged during Phase A.
                for prev in staged_ops.into_iter().rev() {
                    let prev_tmp = to_native_path(prev.temp_path.as_ref().unwrap());
                    let prev_src = to_native_path(&prev.source_path);
                    if move_file_safe(&prev_tmp, &prev_src).is_ok() {
                        let _ = db.with_conn(|conn| {
                            conn.execute(
                                "UPDATE file_operations_journal SET status = 'reverted'
                                 WHERE batch_id = ?1 AND op_order = ?2",
                                params![batch_id, prev.op_order],
                            )?;
                            Ok(())
                        });
                    }
                }
                let _ = db.with_conn(|conn| {
                    conn.execute(
                        "UPDATE operation_batches SET status = 'partial_failed', finished_at = ?1
                         WHERE id = ?2",
                        params![now_ms(), batch_id],
                    )?;
                    Ok(())
                });
                return Ok(BatchExecutionResultDto {
                    batch_id,
                    status: "partial_failed".to_string(),
                    applied: 0,
                    failed: 1,
                    errors: vec![err_msg],
                });
            }
        }
    }

    // 3. Phase B: move from `temp_path` (if staged) or `source_path` -> `target_path`.
    let mut applied = 0usize;
    let mut failed = 0usize;
    let mut errors: Vec<String> = Vec::new();
    let mut applied_ops: Vec<(i64, String, String)> = Vec::new();

    for op in &active_ops {
        let from_norm = op.temp_path.as_deref().unwrap_or(&op.source_path);
        let from_native = to_native_path(from_norm);
        let dst_native = to_native_path(&op.target_path);

        let verify_res = if op.temp_path.is_none() {
            verify_file_unchanged(&from_native, op.expected_size_bytes, op.expected_mtime_ms)
        } else {
            Ok(())
        };

        let move_res = verify_res.and_then(|()| move_file_safe(&from_native, &dst_native));
        match move_res {
            Ok(()) => {
                applied += 1;
                applied_ops.push((op.image_id, op.source_path.clone(), op.target_path.clone()));
                let _ = db.with_conn(|conn| {
                    conn.execute(
                        "UPDATE file_operations_journal SET status = 'applied'
                         WHERE batch_id = ?1 AND op_order = ?2",
                        params![batch_id, op.op_order],
                    )?;
                    Ok(())
                });
            }
            Err(err) => {
                failed += 1;
                let msg = format!("{}: {}", op.source_name, err);
                errors.push(msg.clone());
                let _ = db.with_conn(|conn| {
                    conn.execute(
                        "UPDATE file_operations_journal SET status = 'failed', error_message = ?1
                         WHERE batch_id = ?2 AND op_order = ?3",
                        params![msg, batch_id, op.op_order],
                    )?;
                    Ok(())
                });
            }
        }
    }

    // 4. Re-sync SQLite paths (preserving thumbnail cache by `content_fingerprint`!).
    if !applied_ops.is_empty() {
        sync_db_after_file_moves(db, &applied_ops)?;
    }

    let final_status = if failed == 0 {
        "completed"
    } else {
        "partial_failed"
    };
    db.with_conn(|conn| {
        conn.execute(
            "UPDATE operation_batches SET status = ?1, finished_at = ?2 WHERE id = ?3",
            params![final_status, now_ms(), batch_id],
        )?;
        Ok(())
    })?;

    Ok(BatchExecutionResultDto {
        batch_id,
        status: final_status.to_string(),
        applied,
        failed,
        errors,
    })
}

/// Reverts a batch in exact reverse order (`op_order DESC`), using a two-phase
/// temp rename whenever reverting involves cycles/case-only changes.
pub fn revert_batch(db: &Database, batch_id: &str) -> Result<BatchExecutionResultDto, OpsisError> {
    struct JournalRow {
        op_order: i64,
        source_path: String,
        target_path: String,
        temp_path: Option<String>,
        status: String,
    }

    let rows: Vec<JournalRow> = db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT op_order, source_path, target_path, temp_path, status
             FROM file_operations_journal
             WHERE batch_id = ?1
               AND (
                   status IN ('applied', 'staged')
                   OR (status = 'failed' AND temp_path IS NOT NULL)
               )
             ORDER BY op_order DESC",
        )?;
        let iter = stmt.query_map(params![batch_id], |r| {
            Ok(JournalRow {
                op_order: r.get(0)?,
                source_path: r.get(1)?,
                target_path: r.get(2)?,
                temp_path: r.get(3)?,
                status: r.get(4)?,
            })
        })?;
        Ok(iter.collect::<Result<Vec<_>, _>>()?)
    })?;

    if rows.is_empty() {
        return Ok(BatchExecutionResultDto {
            batch_id: batch_id.to_string(),
            status: "reverted".to_string(),
            applied: 0,
            failed: 0,
            errors: Vec::new(),
        });
    }

    let rev_tag = format!("rev{}", now_ms() % 1_000_000);
    let mut staged_rev: Vec<(&JournalRow, String)> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut reverted = 0usize;
    let mut failed = 0usize;
    let mut db_moves: Vec<(i64, String, String)> = Vec::new();

    // Phase A (for any row that had a temp_path / cycle): move current path -> revert temp path.
    for row in &rows {
        // Recover failed Phase B cycle rows only if their staged temp file is still on disk.
        if row.status == "failed" {
            let Some(tmp) = row.temp_path.as_deref() else {
                continue;
            };
            if !to_native_path(tmp).is_file() {
                continue;
            }
            staged_rev.push((row, tmp.to_string()));
            continue;
        }

        let cur_norm = if row.status == "staged" {
            row.temp_path.as_deref().unwrap_or(&row.source_path)
        } else {
            &row.target_path
        };

        if row.status == "applied" && row.temp_path.is_some() {
            let ext = lowercase_extension(Path::new(&row.source_path)).unwrap_or_default();
            let rev_tmp = make_temp_path_in_same_dir(
                cur_norm,
                &rev_tag,
                row.op_order as usize,
                &ext,
            );
            match move_file_safe(&to_native_path(cur_norm), &to_native_path(&rev_tmp)) {
                Ok(()) => staged_rev.push((row, rev_tmp)),
                Err(err) => {
                    failed += 1;
                    errors.push(format!("{}: {}", cur_norm, err));
                }
            }
        } else {
            staged_rev.push((row, cur_norm.to_string()));
        }
    }

    // Phase B: move staged revert path -> original `source_path` in reverse `op_order`.
    for (row, from_norm) in staged_rev {
        match move_file_safe(&to_native_path(&from_norm), &to_native_path(&row.source_path)) {
            Ok(()) => {
                reverted += 1;
                if row.status == "applied" {
                    let img_id_opt = db.with_conn(|conn| {
                        Ok(conn
                            .query_row(
                                "SELECT id FROM images WHERE file_path = ?1",
                                params![row.target_path],
                                |r| r.get::<_, i64>(0),
                            )
                            .optional()?)
                    })?;
                    if let Some(img_id) = img_id_opt {
                        db_moves.push((img_id, row.target_path.clone(), row.source_path.clone()));
                    }
                }
                let _ = db.with_conn(|conn| {
                    conn.execute(
                        "UPDATE file_operations_journal SET status = 'reverted'
                         WHERE batch_id = ?1 AND op_order = ?2",
                        params![batch_id, row.op_order],
                    )?;
                    Ok(())
                });
            }
            Err(err) => {
                failed += 1;
                let msg = format!("{}: {}", row.target_path, err);
                errors.push(msg.clone());
                let _ = db.with_conn(|conn| {
                    conn.execute(
                        "UPDATE file_operations_journal SET error_message = ?1
                         WHERE batch_id = ?2 AND op_order = ?3",
                        params![msg, batch_id, row.op_order],
                    )?;
                    Ok(())
                });
            }
        }
    }

    if !db_moves.is_empty() {
        sync_db_after_file_moves(db, &db_moves)?;
    }

    let final_status = if failed == 0 {
        "reverted"
    } else {
        "partial_failed"
    };
    db.with_conn(|conn| {
        conn.execute(
            "UPDATE operation_batches SET status = ?1, finished_at = ?2 WHERE id = ?3",
            params![final_status, now_ms(), batch_id],
        )?;
        Ok(())
    })?;

    Ok(BatchExecutionResultDto {
        batch_id: batch_id.to_string(),
        status: final_status.to_string(),
        applied: reverted,
        failed,
        errors,
    })
}

/// Updates SQLite paths, volumes, cover pointers, and natural sort keys after applied file moves.
/// Uses a two-pass temporary path update inside a single transaction so UNIQUE(`file_path`)
/// never fails when swapping/cycling filenames!
fn sync_db_after_file_moves(
    db: &Database,
    moves: &[(i64, String, String)],
) -> Result<(), OpsisError> {
    db.with_conn(|conn| {
        let tx = conn.transaction()?;
        let mut touched_volumes: HashSet<i64> = HashSet::new();

        // Pass 1: park affected rows under unique temp file_path values to avoid UNIQUE collisions in cycles.
        for (idx, (image_id, _, _)) in moves.iter().enumerate() {
            let tmp_db_path = format!("__opsis_db_swap__{}_{}", image_id, idx);
            tx.execute(
                "UPDATE images SET file_path = ?1 WHERE id = ?2",
                params![tmp_db_path, image_id],
            )?;
        }

        // Load libraries so moved files into another folder inside a library attach cleanly.
        let libraries: Vec<(i64, String)> = {
            let mut stmt = tx.prepare("SELECT id, root_path FROM libraries")?;
            let iter = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            iter.collect::<Result<Vec<_>, _>>()?
        };

        // Pass 2: write final file_path, file_name, extension and volume_id (preserving id & thumb_cache_key!).
        for (image_id, old_path, new_path) in moves {
            let old_dir = old_path.rsplit_once('/').map(|(p, _)| p).unwrap_or(".");
            let new_dir = new_path.rsplit_once('/').map(|(p, _)| p).unwrap_or(".");
            let new_name = display_name_from_normalized(new_path);
            let new_ext = lowercase_extension(Path::new(new_path)).unwrap_or_default();

            let cur_vol_id: Option<i64> = tx
                .query_row(
                    "SELECT volume_id FROM images WHERE id = ?1",
                    params![image_id],
                    |r| r.get(0),
                )
                .optional()?;

            if let Some(vid) = cur_vol_id {
                touched_volumes.insert(vid);
            }

            if new_dir == old_dir {
                // Same-folder rename: keep volume_id, image.id, thumb_cache_key and cover_image_id intact!
                tx.execute(
                    "UPDATE images SET file_path = ?1, file_name = ?2, extension = ?3 WHERE id = ?4",
                    params![new_path, new_name, new_ext, image_id],
                )?;
            } else {
                // Clear manual cover pointers if the moved image leaves its old volume/series.
                if let Some(old_vid) = cur_vol_id {
                    tx.execute(
                        "UPDATE volumes SET cover_image_id = NULL WHERE id = ?1 AND cover_image_id = ?2",
                        params![old_vid, image_id],
                    )?;
                }
                let matched_lib = libraries
                    .iter()
                    .find(|(_, root)| {
                        new_dir == root.as_str()
                            || new_dir
                                .strip_prefix(root.as_str())
                                .map(|rest| rest.starts_with('/'))
                                .unwrap_or(false)
                    })
                    .cloned();

                if let Some((lib_id, root_norm)) = matched_lib {
                    let target_vid: i64 = match tx
                        .query_row(
                            "SELECT id FROM volumes WHERE folder_path = ?1",
                            params![new_dir],
                            |r| r.get(0),
                        )
                        .optional()?
                    {
                        Some(v) => v,
                        None => {
                            let fname = display_name_from_normalized(new_dir);
                            let pctx = compute_parent_context(&root_norm, new_dir);
                            let nkey = basic_normalized_key(&fname);
                            tx.execute(
                                "INSERT INTO series (
                                    library_id, display_name, normalized_key, parent_context,
                                    is_auto_grouped, grouping_locked, sort_order, created_at
                                ) VALUES (?1, ?2, ?3, ?4, 0, 0, 0, ?5)",
                                params![lib_id, fname, nkey, pctx, now_ms()],
                            )?;
                            let sid = tx.last_insert_rowid();
                            tx.execute(
                                "INSERT INTO volumes (
                                    series_id, folder_path, folder_name, order_index,
                                    sequence_confidence, file_count
                                ) VALUES (?1, ?2, ?3, 0, 0.0, 0)",
                                params![sid, new_dir, fname],
                            )?;
                            tx.last_insert_rowid()
                        }
                    };
                    // Clear old series cover if moving into a different series.
                    tx.execute(
                        "UPDATE series SET cover_image_id = NULL
                         WHERE cover_image_id = ?1
                           AND id != (SELECT series_id FROM volumes WHERE id = ?2)",
                        params![image_id, target_vid],
                    )?;
                    tx.execute(
                        "UPDATE images
                         SET volume_id = ?1, file_path = ?2, file_name = ?3, extension = ?4
                         WHERE id = ?5",
                        params![target_vid, new_path, new_name, new_ext, image_id],
                    )?;
                    touched_volumes.insert(target_vid);
                } else {
                    // Moved outside all tracked libraries: remove stale image record safely.
                    tx.execute(
                        "UPDATE series SET cover_image_id = NULL WHERE cover_image_id = ?1",
                        params![image_id],
                    )?;
                    tx.execute("DELETE FROM images WHERE id = ?1", params![image_id])?;
                }
            }
        }

        // Refresh sort keys, confidence, and file counts for affected volumes.
        for vid in touched_volumes {
            let rows: Vec<(i64, String)> = {
                let mut stmt =
                    tx.prepare("SELECT id, file_name FROM images WHERE volume_id = ?1")?;
                let iter = stmt.query_map(params![vid], |r| Ok((r.get(0)?, r.get(1)?)))?;
                iter.collect::<Result<Vec<_>, _>>()?
            };
            let names: Vec<String> = rows.iter().map(|(_, n)| n.clone()).collect();
            let (sorted, confidence) = sort_and_score_names(&names);
            for (sort_idx, (orig_idx, parsed)) in sorted.iter().enumerate() {
                tx.execute(
                    "UPDATE images SET sort_index = ?1, natural_sort_key = ?2 WHERE id = ?3",
                    params![sort_idx as i64, parsed.natural_sort_key, rows[*orig_idx].0],
                )?;
            }
            tx.execute(
                "UPDATE volumes SET file_count = ?1, sequence_confidence = ?2 WHERE id = ?3",
                params![rows.len() as i64, confidence, vid],
            )?;
        }

        tx.commit()?;
        Ok(())
    })
}

/// Lists recent file operation batches (including any stuck `in_progress` batches for crash recovery).
pub fn list_batches(db: &Database, limit: usize) -> Result<Vec<BatchSummaryDto>, OpsisError> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT b.id, b.op_type, b.status, b.total_ops, b.created_at, b.finished_at,
                    (SELECT COUNT(*) FROM file_operations_journal j WHERE j.batch_id = b.id AND j.status IN ('applied', 'staged')),
                    (SELECT COUNT(*) FROM file_operations_journal j WHERE j.batch_id = b.id AND j.status = 'failed'),
                    (SELECT COUNT(*) FROM file_operations_journal j WHERE j.batch_id = b.id AND j.status = 'reverted')
             FROM operation_batches b
             ORDER BY b.created_at DESC
             LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit as i64], |r| {
                Ok(BatchSummaryDto {
                    batch_id: r.get(0)?,
                    op_type: r.get(1)?,
                    status: r.get(2)?,
                    total_ops: r.get(3)?,
                    created_at: r.get(4)?,
                    finished_at: r.get(5)?,
                    applied_ops: r.get(6)?,
                    failed_ops: r.get(7)?,
                    reverted_ops: r.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::scan_library;
    use std::sync::atomic::AtomicBool;
    use tempfile::TempDir;

    fn tiny_png_with_tag(tag: u8) -> Vec<u8> {
        let mut b = vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        // Append trailing marker byte so content differs deterministically while keeping PNG header valid.
        b.push(tag);
        b
    }

    #[test]
    fn validates_windows_reserved_and_illegal_filenames() {
        assert!(!validate_filename_portable("CON.jpg").0.is_empty());
        assert!(!validate_filename_portable("nul").0.is_empty());
        assert!(!validate_filename_portable("COM1.png").0.is_empty());
        assert!(!validate_filename_portable("bad:name.jpg").0.is_empty());
        assert!(!validate_filename_portable("trailing.").0.is_empty());
        assert!(!validate_filename_portable("trailing ").0.is_empty());
        assert!(validate_filename_portable("playa_001.jpg").0.is_empty());
    }

    #[test]
    fn detects_and_executes_rename_cycle_and_rolls_back_in_reverse() {
        let tmp = TempDir::new().unwrap();
        let vol_dir = tmp.path().join("Ciclo");
        fs::create_dir_all(&vol_dir).unwrap();
        let p1 = vol_dir.join("01.png");
        let p2 = vol_dir.join("02.png");
        let bytes_a = tiny_png_with_tag(0xAA);
        let bytes_b = tiny_png_with_tag(0xBB);
        fs::write(&p1, &bytes_a).unwrap();
        fs::write(&p2, &bytes_b).unwrap();

        let db = Database::open_in_memory().unwrap();
        let cancel = AtomicBool::new(false);
        scan_library(&db, tmp.path(), &cancel, false, |_| {}).unwrap();

        let libs = db.list_libraries().unwrap();
        let series = db.list_series(libs[0].id).unwrap();
        let vols = db.list_volumes(series[0].id).unwrap();
        let imgs = db.list_images(vols[0].id).unwrap();
        let orig_fp_1 = imgs[0].content_fingerprint.clone();

        // Manually swap order so 02.png -> 01.png and 01.png -> 02.png (classic 2-cycle!).
        db.reorder_images(vols[0].id, &[imgs[1].id, imgs[0].id])
            .unwrap();

        let req = FileOpPlanRequest {
            volume_id: vols[0].id,
            mode: "rename".to_string(),
            target_folder: None,
            prefix: Some(String::new()),
            start_index: Some(1),
            zero_pad: Some(2),
            rename_on_move: None,
        };

        let plan = build_plan(&db, &req).unwrap();
        assert!(!plan.has_blocking_errors);
        assert_eq!(plan.cycle_count, 2);
        assert!(plan.ops.iter().all(|o| o.temp_path.is_some()));

        let exec = execute_plan(&db, &req).unwrap();
        assert_eq!(exec.status, "completed");
        assert_eq!(exec.applied, 2);
        assert_eq!(exec.failed, 0);

        // Contents MUST be swapped without losing or overwriting either file!
        assert_eq!(fs::read(&p1).unwrap(), bytes_b);
        assert_eq!(fs::read(&p2).unwrap(), bytes_a);

        // Thumbnail cache fingerprint must still match moved file (no forced regen!).
        let imgs_after = db.list_images(vols[0].id).unwrap();
        assert!(imgs_after.iter().any(|i| i.thumb_cache_key == orig_fp_1));

        // Rollback restores original bytes AND paths!
        let rev = revert_batch(&db, &exec.batch_id).unwrap();
        assert_eq!(rev.status, "reverted");
        assert_eq!(rev.applied, 2);
        assert_eq!(fs::read(&p1).unwrap(), bytes_a);
        assert_eq!(fs::read(&p2).unwrap(), bytes_b);

        let batches = list_batches(&db, 5).unwrap();
        assert_eq!(batches[0].status, "reverted");
    }

    #[test]
    fn blocks_collision_with_existing_untracked_file() {
        let tmp = TempDir::new().unwrap();
        let vol_dir = tmp.path().join("Colision");
        fs::create_dir_all(&vol_dir).unwrap();
        fs::write(vol_dir.join("foto.png"), tiny_png_with_tag(1)).unwrap();

        let db = Database::open_in_memory().unwrap();
        let cancel = AtomicBool::new(false);
        scan_library(&db, tmp.path(), &cancel, false, |_| {}).unwrap();

        // Create an untracked file on disk matching the target rename name `01.png`.
        fs::write(vol_dir.join("01.png"), b"external").unwrap();

        let libs = db.list_libraries().unwrap();
        let series = db.list_series(libs[0].id).unwrap();
        let vols = db.list_volumes(series[0].id).unwrap();

        let req = FileOpPlanRequest {
            volume_id: vols[0].id,
            mode: "rename".to_string(),
            target_folder: None,
            prefix: Some(String::new()),
            start_index: Some(1),
            zero_pad: Some(2),
            rename_on_move: None,
        };

        let plan = build_plan(&db, &req).unwrap();
        assert!(plan.has_blocking_errors);
        assert!(execute_plan(&db, &req).is_err());
        assert_eq!(fs::read(vol_dir.join("01.png")).unwrap(), b"external");
    }

    #[test]
    fn detects_stale_file_modification_after_dry_run_and_moves_to_folder() {
        let tmp = TempDir::new().unwrap();
        let src_dir = tmp.path().join("Origen");
        let dst_dir = tmp.path().join("Destino");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();
        let src_file = src_dir.join("a.png");
        fs::write(&src_file, tiny_png_with_tag(7)).unwrap();

        let db = Database::open_in_memory().unwrap();
        let cancel = AtomicBool::new(false);
        scan_library(&db, tmp.path(), &cancel, false, |_| {}).unwrap();

        let libs = db.list_libraries().unwrap();
        let series = db.list_series(libs[0].id).unwrap();
        let vols = db.list_volumes(series[0].id).unwrap();

        // Externally modify the file so size_bytes no longer matches DB snapshot.
        let mut modified = tiny_png_with_tag(7);
        modified.extend_from_slice(b"changed!");
        fs::write(&src_file, &modified).unwrap();

        let req = FileOpPlanRequest {
            volume_id: vols[0].id,
            mode: "move".to_string(),
            target_folder: Some(dst_dir.to_string_lossy().into_owned()),
            prefix: None,
            start_index: None,
            zero_pad: None,
            rename_on_move: Some(false),
        };

        let res = execute_plan(&db, &req).unwrap();
        assert_eq!(res.status, "partial_failed");
        assert_eq!(res.failed, 1);
        assert!(src_file.exists()); // Original file untouched!
        assert!(!dst_dir.join("a.png").exists());
    }

    #[test]
    fn revert_batch_recovers_failed_phase_b_cycle_file_stranded_in_temp_path() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("Recover");
        fs::create_dir_all(&dir).unwrap();
        let orig = dir.join("01.png");
        let staged = dir.join(".opsis_tmp_recover_0.png");
        let target = dir.join("02.png");
        let payload = tiny_png_with_tag(0x55);
        // Simulate Phase A having moved 01.png -> temp_path before Phase B failed.
        fs::write(&staged, &payload).unwrap();

        let db = Database::open_in_memory().unwrap();
        let batch_id = "batch-recover-test";
        let orig_norm = normalize_path_str(&orig);
        let staged_norm = normalize_path_str(&staged);
        let target_norm = normalize_path_str(&target);

        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO operation_batches (id, op_type, status, total_ops, created_at)
                 VALUES (?1, 'rename', 'partial_failed', 1, ?2)",
                params![batch_id, now_ms()],
            )?;
            conn.execute(
                "INSERT INTO file_operations_journal (
                    batch_id, op_order, op_type, source_path, target_path, temp_path,
                    expected_size_bytes, expected_mtime_ms, status, error_message, created_at
                ) VALUES (?1, 0, 'rename', ?2, ?3, ?4, ?5, 0, 'failed', 'simulated error', ?6)",
                params![
                    batch_id,
                    orig_norm,
                    target_norm,
                    staged_norm,
                    payload.len() as i64,
                    now_ms()
                ],
            )?;
            Ok(())
        })
        .unwrap();

        let rev = revert_batch(&db, batch_id).unwrap();
        assert_eq!(rev.status, "reverted");
        assert_eq!(rev.applied, 1);
        assert_eq!(rev.failed, 0);
        assert!(!staged.exists());
        assert_eq!(fs::read(&orig).unwrap(), payload);
    }

    #[test]
    fn deletes_images_permanently_updates_count_and_resets_cover() {
        let tmp = TempDir::new().unwrap();
        let f1 = tmp.path().join("01.png");
        let f2 = tmp.path().join("02.png");
        fs::write(&f1, b"img1").unwrap();
        fs::write(&f2, b"img2").unwrap();

        let db = Database::open_in_memory().unwrap();
        let lib_id = db.upsert_library("Lib", &normalize_path_str(tmp.path())).unwrap();
        let (sid, vid, id1, id2) = db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO series (library_id, display_name, normalized_key, parent_context, created_at)
                     VALUES (?1, 'Test', 'test', '', 0)",
                    params![lib_id],
                )?;
                let sid = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO volumes (series_id, folder_path, folder_name, file_count)
                     VALUES (?1, ?2, 'Test', 2)",
                    params![sid, normalize_path_str(tmp.path())],
                )?;
                let vid = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO images (volume_id, file_path, file_name, extension, size_bytes, mtime_ms,
                        natural_sort_key, sort_index, content_fingerprint, thumb_cache_key, format_status)
                     VALUES (?1, ?2, '01.png', 'png', 4, 1, '01.png', 0, 'h1', 'h1', 'ok')",
                    params![vid, normalize_path_str(&f1)],
                )?;
                let i1 = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO images (volume_id, file_path, file_name, extension, size_bytes, mtime_ms,
                        natural_sort_key, sort_index, content_fingerprint, thumb_cache_key, format_status)
                     VALUES (?1, ?2, '02.png', 'png', 4, 1, '02.png', 1, 'h2', 'h2', 'ok')",
                    params![vid, normalize_path_str(&f2)],
                )?;
                let i2 = conn.last_insert_rowid();
                Ok((sid, vid, i1, i2))
            })
            .unwrap();

        // Set f1 as manual cover for both volume and series
        db.set_volume_cover(vid, Some(id1)).unwrap();
        db.set_series_cover(sid, Some(id1)).unwrap();

        let res = delete_images_permanently(&db, &[id1]).unwrap();
        assert_eq!(res.deleted_count, 1);
        assert_eq!(res.failed_count, 0);
        assert!(!f1.exists());
        assert!(f2.exists());

        let vols = db.list_volumes(sid).unwrap();
        assert_eq!(vols[0].file_count, 1);
        assert_eq!(vols[0].cover_image_id, None);
        assert_eq!(vols[0].effective_cover_image_id, Some(id2));

        let series = db.list_series(lib_id).unwrap();
        assert_eq!(series[0].cover_image_id, None);
        assert_eq!(series[0].effective_cover_image_id, Some(id2));
    }
}
