use std::fs;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use image::{ImageBuffer, ImageFormat, Rgb};
use tempfile::TempDir;

use opsis_lib::db::Database;
use opsis_lib::file_ops::{build_plan, FileOpPlanRequest};
use opsis_lib::scanner::scan_library;
use opsis_lib::thumbnails::{
    get_or_generate_thumbnail, prune_lru_cache, ThumbJob, DISPLAY_MAX_WIDTH, THUMB_MAX_WIDTH,
};

fn build_synthetic_png(width: u32, height: u32, seed: u8) -> Vec<u8> {
    let img = ImageBuffer::from_fn(width, height, |x, y| {
        Rgb([
            ((x as u8).wrapping_add(seed)),
            ((y as u8).wrapping_add(seed / 2)),
            seed,
        ])
    });
    let mut buf = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut buf), ImageFormat::Png)
        .expect("encode synthetic png");
    buf
}

fn run_scale_case(count: usize) {
    let tmp = TempDir::new().unwrap();
    let lib_dir = tmp.path().join("library");
    let cache_dir = tmp.path().join("cache");
    let vol_a = lib_dir.join("Coleccion 1");
    let vol_b = lib_dir.join("Coleccion 2");
    fs::create_dir_all(&vol_a).unwrap();
    fs::create_dir_all(&vol_b).unwrap();

    // Generate 1 base PNG and vary trailing marker byte for distinct content_fingerprint per image.
    let base_png = build_synthetic_png(320, 240, 64);
    let split = count / 2;
    for i in 0..count {
        let dir = if i < split { &vol_a } else { &vol_b };
        let name = format!("img_{}.png", i + 1);
        let mut bytes = base_png.clone();
        bytes.extend_from_slice(&(i as u32).to_le_bytes());
        fs::write(dir.join(name), &bytes).unwrap();
    }

    let db_path = tmp.path().join("bench.sqlite3");
    let db = Database::open(&db_path).unwrap();
    let cancel = AtomicBool::new(false);

    // 1. Full bulk scan
    let t0 = Instant::now();
    let scan1 = scan_library(&db, &lib_dir, &cancel, false, |_| {}).unwrap();
    let scan1_ms = t0.elapsed().as_millis();
    assert_eq!(scan1.indexed_files, count);

    // 2. Incremental re-scan (must skip 100% unchanged!)
    let t1 = Instant::now();
    let scan2 = scan_library(&db, &lib_dir, &cancel, false, |_| {}).unwrap();
    let scan2_ms = t1.elapsed().as_millis();
    assert_eq!(scan2.indexed_files, 0);
    assert_eq!(scan2.skipped_unchanged, count);

    // Verify auto-grouping merged "Coleccion 1" and "Coleccion 2".
    let libs = db.list_libraries().unwrap();
    let series = db.list_series(libs[0].id).unwrap();
    assert_eq!(series.len(), 1);
    assert!(series[0].is_auto_grouped);
    let vols = db.list_volumes(series[0].id).unwrap();
    assert_eq!(vols.len(), 2);

    // 3. Dry-run rename plan across volume 1
    let t2 = Instant::now();
    let plan = build_plan(
        &db,
        &FileOpPlanRequest {
            volume_id: vols[0].id,
            mode: "rename".to_string(),
            target_folder: None,
            prefix: Some("seq_".to_string()),
            start_index: Some(1),
            zero_pad: Some(4),
            rename_on_move: None,
        },
    )
    .unwrap();
    let plan_ms = t2.elapsed().as_millis();
    assert!(!plan.has_blocking_errors);
    assert_eq!(plan.total_ops, split);

    // 4. Thumbnail generation throughput + cache hit latency (first 20 images)
    let imgs = db.list_images(vols[0].id).unwrap();
    let sample = imgs.iter().take(20.min(imgs.len())).collect::<Vec<_>>();
    let t3 = Instant::now();
    for img in &sample {
        let job = ThumbJob {
            file_path_norm: img.file_path.clone(),
            extension: img.extension.clone(),
            cache_key: img.thumb_cache_key.clone(),
            exif_orientation: img.exif_orientation,
        };
        let _ = get_or_generate_thumbnail(&cache_dir, &job, THUMB_MAX_WIDTH).unwrap();
    }
    let thumb_gen_ms = t3.elapsed().as_millis();

    // Display 1600px variant smoke test on first image
    let first = &sample[0];
    let display_bytes = get_or_generate_thumbnail(
        &cache_dir,
        &ThumbJob {
            file_path_norm: first.file_path.clone(),
            extension: first.extension.clone(),
            cache_key: first.thumb_cache_key.clone(),
            exif_orientation: first.exif_orientation,
        },
        DISPLAY_MAX_WIDTH,
    )
    .unwrap();
    assert!(display_bytes.starts_with(&[0xFF, 0xD8]));

    let t4 = Instant::now();
    for img in &sample {
        let job = ThumbJob {
            file_path_norm: img.file_path.clone(),
            extension: img.extension.clone(),
            cache_key: img.thumb_cache_key.clone(),
            exif_orientation: img.exif_orientation,
        };
        let _ = get_or_generate_thumbnail(&cache_dir, &job, THUMB_MAX_WIDTH).unwrap();
    }
    let thumb_hit_ms = t4.elapsed().as_millis();

    let (_evicted, _rem) = prune_lru_cache(&cache_dir, 64 * 1024 * 1024);

    println!(
        "[scale={}]: scan_full={}ms | scan_incremental={}ms | dry_run_plan({})={}ms | thumb_gen({})={}ms | thumb_cache_hit({})={}ms",
        count,
        scan1_ms,
        scan2_ms,
        split,
        plan_ms,
        sample.len(),
        thumb_gen_ms,
        sample.len(),
        thumb_hit_ms
    );
}

#[test]
fn scale_bench_40_250_1000() {
    run_scale_case(40);
    run_scale_case(250);
    run_scale_case(1000);
}
