# Opsis

**Opsis** es un visor de imágenes de escritorio **local-first**, ligero y multiplataforma (**Windows y Linux**), construido con **Tauri v2 + Rust + React/TypeScript + SQLite**.

## Características principales

- **Escaneo *bulk* incremental:** selector nativo de carpetas, progreso en segundo plano, cancelación, normalización de rutas Windows/Linux, política segura de symlinks (`follow_symlinks = false` por defecto), extracción de dimensiones ajustadas por orientación **EXIF** y huella rápida `BLAKE3`.
- **Motor de secuencias y agrupación:** tokenizador estricto (evita falsos positivos con `p`), *natural sort*, números romanos, decimales (`1.5`), sufijos (`01a`/`01b`), etiquetas especiales (`portada`/`extra`), puntuación de confianza, agrupación conservadora por `parent_context`, fusión/separación persistente y reordenamiento *drag and drop* (`custom_order`).
- **Caché de miniaturas y portadas:** generación asíncrona en JPEG con `fast_image_resize` respetando orientación EXIF, caché desacoplada por `content_fingerprint`, limpieza LRU automática (`256 MiB`) y resolución intermedia opcional de `1600px` para lectura fluida. Portada por defecto = primera imagen de la carpeta/serie, con selección manual y restablecimiento vía `cover_image_id`.
- **Tres modos virtualizados:**
  - **Miniaturas** (`1`): grilla adaptable virtualizada por filas (`@tanstack/react-virtual`).
  - **Cascada** (`2`): scroll vertical continuo virtualizado con reserva de altura EXIF, *placeholder* progresivo, *scroll anchoring* y toggle `1600px (Fluido) / Original`.
  - **Detallada** (`3`): vista individual con flechas flotantes, teclado (`←`/`→`/`Home`/`End`/`Esc`) y *prefetch* de `n-1`/`n+1`.
- **Operaciones destructivas seguras:** planificador *dry-run* obligatorio para renombrar/mover en lote, validación portable Windows/Linux, detección *case-insensitive* de colisiones, resolución de ciclos en 2 fases en el mismo directorio, *fallback* `EXDEV` (`copy -> fsync -> BLAKE3 verify -> remove`), journal en SQLite (`operation_batches` + `file_operations_journal`), guarda `size_bytes`/`mtime_ms` y reversión en orden inverso (`op_order DESC`).
- **Protocolos nativos seguros:** `img://` y `thumb://` resuelven únicamente IDs numéricos registrados en SQLite (sin rutas arbitrarias desde el WebView).

## Requisitos en Linux (Ubuntu 24.04)

```bash
sudo apt-get update && sudo apt-get install -y \
  libwebkit2gtk-4.1-dev \
  libgtk-3-dev \
  libayatana-appindicator3-dev \
  librsvg2-dev \
  libssl-dev \
  pkg-config \
  libxdo-dev \
  libsoup-3.0-dev
```

## Desarrollo y pruebas

```bash
npm install
npm run build
npm run tauri dev

# Pruebas unitarias y benchmark de escala (40 / 250 / 1 000 imágenes)
cargo test --lib --manifest-path src-tauri/Cargo.toml
cargo test --test scale_bench --manifest-path src-tauri/Cargo.toml -- --nocapture

# Compilación opcional con soporte TIFF
cargo check --manifest-path src-tauri/Cargo.toml --features format-tiff
```

## Formatos

- **Núcleo garantizado:** `JPEG`, `PNG`, `WebP`, `GIF`, `BMP`.
- **Feature opcional:** `TIFF` (`--features format-tiff`).
- **Degradación elegante:** formatos aún sin decodificador nativo (`AVIF`, `HEIC`/`HEIF`) o archivos corruptos no detienen el escaneo y muestran una tarjeta SVG de respaldo con su extensión.

## Empaquetado multiplataforma

El workflow [`.github/workflows/ci.yml`](.github/workflows/ci.yml) ejecuta pruebas en matriz **Ubuntu 24.04 + Windows** y genera instaladores nativos (`.deb`, `.AppImage`, `.msi`, `.exe`) en tags `v*` o mediante ejecución manual (`workflow_dispatch`).
