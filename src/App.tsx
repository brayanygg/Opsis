import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { buildMediaUrl, formatBytes } from "./media";
import type {
  AppInfoDto,
  ImageDto,
  LibraryDto,
  ScanProgressPayload,
  ScanStatusDto,
  SeriesDto,
  VolumeDto,
} from "./types";

export default function App() {
  const [appInfo, setAppInfo] = useState<AppInfoDto | null>(null);
  const [libraries, setLibraries] = useState<LibraryDto[]>([]);
  const [selectedLibraryId, setSelectedLibraryId] = useState<number | null>(null);
  const [seriesList, setSeriesList] = useState<SeriesDto[]>([]);
  const [selectedSeriesId, setSelectedSeriesId] = useState<number | null>(null);
  const [volumes, setVolumes] = useState<VolumeDto[]>([]);
  const [selectedVolumeId, setSelectedVolumeId] = useState<number | null>(null);
  const [images, setImages] = useState<ImageDto[]>([]);
  const [previewImage, setPreviewImage] = useState<ImageDto | null>(null);
  const [followSymlinks, setFollowSymlinks] = useState(false);

  const [mergeSelection, setMergeSelection] = useState<number[]>([]);
  const [dragImageId, setDragImageId] = useState<number | null>(null);
  const [dragOverImageId, setDragOverImageId] = useState<number | null>(null);

  const [isScanning, setIsScanning] = useState(false);
  const [progress, setProgress] = useState<ScanProgressPayload | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  const platform = appInfo?.platform;

  const refreshSeries = useCallback(async (libId: number) => {
    const list = await invoke<SeriesDto[]>("list_series", { libraryId: libId });
    setSeriesList(list);
    setSelectedSeriesId((prev) =>
      prev && list.some((s) => s.id === prev)
        ? prev
        : list.length > 0
          ? list[0].id
          : null
    );
  }, []);

  const refreshVolumes = useCallback(async (seriesId: number) => {
    const list = await invoke<VolumeDto[]>("list_volumes", { seriesId });
    setVolumes(list);
    setSelectedVolumeId((prev) =>
      prev && list.some((v) => v.id === prev)
        ? prev
        : list.length > 0
          ? list[0].id
          : null
    );
  }, []);

  const refreshImages = useCallback(async (volumeId: number) => {
    const list = await invoke<ImageDto[]>("list_images", { volumeId });
    setImages(list);
  }, []);

  const refreshLibraries = useCallback(async (preferredId?: number | null) => {
    const libs = await invoke<LibraryDto[]>("list_libraries");
    setLibraries(libs);
    setSelectedLibraryId((prev) => {
      const target = preferredId ?? prev;
      if (target && libs.some((l) => l.id === target)) return target;
      return libs.length > 0 ? libs[0].id : null;
    });
  }, []);

  useEffect(() => {
    invoke<AppInfoDto>("get_app_info")
      .then(setAppInfo)
      .catch((e) => setErrorMsg(String(e)));

    invoke<ScanStatusDto>("get_scan_status")
      .then((status) => {
        setIsScanning(status.isScanning);
        if (status.lastProgress) setProgress(status.lastProgress);
      })
      .catch(() => {});

    refreshLibraries().catch((e) => setErrorMsg(String(e)));
  }, [refreshLibraries]);

  useEffect(() => {
    const unlistenPromise = listen<ScanProgressPayload>(
      "scan-progress",
      (event) => {
        const payload = event.payload;
        setProgress(payload);
        if (
          payload.phase === "completed" ||
          payload.phase === "cancelled" ||
          payload.phase === "error"
        ) {
          setIsScanning(false);
          if (payload.phase === "completed") {
            refreshLibraries(payload.libraryId).catch(() => {});
          }
          if (payload.phase === "error" && payload.message) {
            setErrorMsg(payload.message);
          }
        } else {
          setIsScanning(true);
        }
      }
    );
    return () => {
      unlistenPromise.then((unlisten) => unlisten());
    };
  }, [refreshLibraries]);

  useEffect(() => {
    if (selectedLibraryId === null) {
      setSeriesList([]);
      setSelectedSeriesId(null);
      setMergeSelection([]);
      return;
    }
    setMergeSelection([]);
    refreshSeries(selectedLibraryId).catch((e) => setErrorMsg(String(e)));
  }, [selectedLibraryId, libraries, refreshSeries]);

  useEffect(() => {
    if (selectedSeriesId === null) {
      setVolumes([]);
      setSelectedVolumeId(null);
      return;
    }
    refreshVolumes(selectedSeriesId).catch((e) => setErrorMsg(String(e)));
  }, [selectedSeriesId, refreshVolumes]);

  useEffect(() => {
    if (selectedVolumeId === null) {
      setImages([]);
      return;
    }
    refreshImages(selectedVolumeId).catch((e) => setErrorMsg(String(e)));
  }, [selectedVolumeId, volumes, refreshImages]);

  const handleAddFolder = async () => {
    setErrorMsg(null);
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: "Seleccionar carpeta de imágenes",
      });
      if (!selected || typeof selected !== "string") return;
      setIsScanning(true);
      await invoke("start_scan", {
        rootPath: selected,
        followSymlinks,
      });
    } catch (e) {
      setIsScanning(false);
      setErrorMsg(String(e));
    }
  };

  const handleRescanLibrary = async (lib: LibraryDto) => {
    setErrorMsg(null);
    try {
      setIsScanning(true);
      await invoke("start_scan", {
        rootPath: lib.rootPath,
        followSymlinks,
      });
    } catch (e) {
      setIsScanning(false);
      setErrorMsg(String(e));
    }
  };

  const handleCancelScan = async () => {
    try {
      await invoke("cancel_scan");
    } catch (e) {
      setErrorMsg(String(e));
    }
  };

  const handleRemoveLibrary = async (lib: LibraryDto) => {
    try {
      await invoke("remove_library", { libraryId: lib.id });
      await refreshLibraries();
    } catch (e) {
      setErrorMsg(String(e));
    }
  };

  const toggleMergeSelection = (seriesId: number) => {
    setMergeSelection((prev) =>
      prev.includes(seriesId)
        ? prev.filter((id) => id !== seriesId)
        : [...prev, seriesId]
    );
  };

  const handleMergeSelected = async () => {
    if (mergeSelection.length < 2 || selectedLibraryId === null) return;
    const [targetId, ...sourceIds] = mergeSelection;
    try {
      await invoke("merge_series", {
        targetSeriesId: targetId,
        sourceSeriesIds: sourceIds,
      });
      setMergeSelection([]);
      setSelectedSeriesId(targetId);
      await refreshSeries(selectedLibraryId);
      await refreshVolumes(targetId);
    } catch (e) {
      setErrorMsg(String(e));
    }
  };

  const handleRegroupLibrary = async () => {
    if (selectedLibraryId === null) return;
    try {
      await invoke("regroup_library", { libraryId: selectedLibraryId });
      await refreshSeries(selectedLibraryId);
    } catch (e) {
      setErrorMsg(String(e));
    }
  };

  const handleSplitVolume = async (volumeId: number) => {
    if (selectedLibraryId === null) return;
    try {
      const newSeriesId = await invoke<number>("split_volume", { volumeId });
      await refreshSeries(selectedLibraryId);
      setSelectedSeriesId(newSeriesId);
    } catch (e) {
      setErrorMsg(String(e));
    }
  };

  const handleDropImage = async (targetImageId: number) => {
    const sourceId = dragImageId;
    setDragImageId(null);
    setDragOverImageId(null);
    if (
      sourceId === null ||
      sourceId === targetImageId ||
      selectedVolumeId === null ||
      selectedSeriesId === null ||
      selectedLibraryId === null
    ) {
      return;
    }

    const current = [...images];
    const fromIdx = current.findIndex((i) => i.id === sourceId);
    const toIdx = current.findIndex((i) => i.id === targetImageId);
    if (fromIdx === -1 || toIdx === -1) return;

    const [moved] = current.splice(fromIdx, 1);
    current.splice(toIdx, 0, moved);
    setImages(current);

    try {
      await invoke("reorder_images", {
        volumeId: selectedVolumeId,
        orderedImageIds: current.map((i) => i.id),
      });
      await refreshVolumes(selectedSeriesId);
      await refreshSeries(selectedLibraryId);
    } catch (e) {
      setErrorMsg(String(e));
      await refreshImages(selectedVolumeId);
    }
  };

  const handleResetOrder = async () => {
    if (
      selectedVolumeId === null ||
      selectedSeriesId === null ||
      selectedLibraryId === null
    ) {
      return;
    }
    try {
      await invoke("reset_volume_custom_order", { volumeId: selectedVolumeId });
      await refreshImages(selectedVolumeId);
      await refreshVolumes(selectedSeriesId);
      await refreshSeries(selectedLibraryId);
    } catch (e) {
      setErrorMsg(String(e));
    }
  };

  const activeVolume = volumes.find((v) => v.id === selectedVolumeId) ?? null;
  const confidenceTier = (score: number) => {
    if (score >= 0.8) return { label: "Alta", cls: "conf-high" };
    if (score >= 0.5) return { label: "Media", cls: "conf-medium" };
    return { label: "Baja", cls: "conf-low" };
  };

  const pct =
    progress && progress.totalDiscovered > 0
      ? Math.min(
          100,
          Math.round((progress.scannedFiles / progress.totalDiscovered) * 100)
        )
      : 0;

  return (
    <div className="app-shell">
      <header className="topbar">
        <div className="brand">
          <span className="brand-dot" />
          <strong>Visor</strong>
          <span className="badge">Fase 2 · Secuencias y Agrupación</span>
        </div>

        <div className="topbar-actions">
          <label className="checkbox-label" title="Desactivado por defecto por seguridad">
            <input
              type="checkbox"
              checked={followSymlinks}
              onChange={(e) => setFollowSymlinks(e.target.checked)}
              disabled={isScanning}
            />
            Seguir symlinks
          </label>
          {isScanning ? (
            <button className="btn btn-danger" onClick={handleCancelScan}>
              Cancelar escaneo
            </button>
          ) : (
            <button className="btn btn-primary" onClick={handleAddFolder}>
              + Agregar carpeta
            </button>
          )}
        </div>
      </header>

      {errorMsg && (
        <div className="banner banner-error">
          <span>{errorMsg}</span>
          <button className="btn-link" onClick={() => setErrorMsg(null)}>
            Cerrar
          </button>
        </div>
      )}

      {progress && (
        <div className={`banner banner-progress phase-${progress.phase}`}>
          <div className="progress-header">
            <strong>
              {progress.phase === "discovering" && "Explorando carpetas..."}
              {progress.phase === "indexing" && `Indexando (${pct}%)`}
              {progress.phase === "pruning" && "Actualizando índices..."}
              {progress.phase === "completed" && "Escaneo completado"}
              {progress.phase === "cancelled" && "Escaneo cancelado"}
              {progress.phase === "error" && "Error en escaneo"}
            </strong>
            <span className="progress-stats">
              {progress.scannedFiles}/{progress.totalDiscovered} · Nuevas:{" "}
              {progress.indexedFiles} · Sin cambios: {progress.skippedUnchanged} ·
              No soportadas/corruptas: {progress.unsupportedOrCorrupt} · Eliminadas:{" "}
              {progress.removedFiles}
            </span>
          </div>
          {(progress.phase === "discovering" ||
            progress.phase === "indexing" ||
            progress.phase === "pruning") && (
            <div className="progress-bar">
              <div className="progress-fill" style={{ width: `${pct}%` }} />
            </div>
          )}
          {progress.message && (
            <div className="progress-sub">{progress.message}</div>
          )}
        </div>
      )}

      <div className="workspace">
        <aside className="sidebar">
          <section>
            <h3>Bibliotecas ({libraries.length})</h3>
            {libraries.length === 0 ? (
              <p className="empty-hint">
                Agrega una carpeta para iniciar el escaneo bulk incremental.
              </p>
            ) : (
              <ul className="nav-list">
                {libraries.map((lib) => (
                  <li
                    key={lib.id}
                    className={selectedLibraryId === lib.id ? "active" : ""}
                  >
                    <button
                      className="nav-item"
                      onClick={() => setSelectedLibraryId(lib.id)}
                    >
                      <span className="nav-title">{lib.name}</span>
                      <span className="nav-meta">{lib.imageCount} imgs</span>
                    </button>
                    <div className="nav-actions">
                      <button
                        className="btn-tiny"
                        onClick={() => handleRescanLibrary(lib)}
                        disabled={isScanning}
                        title="Re-escanear incrementalmente"
                      >
                        ↻
                      </button>
                      <button
                        className="btn-tiny"
                        onClick={() => handleRemoveLibrary(lib)}
                        disabled={isScanning}
                        title="Quitar de la biblioteca (no borra archivos)"
                      >
                        ×
                      </button>
                    </div>
                  </li>
                ))}
              </ul>
            )}
          </section>

          <section>
            <div className="section-head">
              <h3>Carpetas / Series ({seriesList.length})</h3>
              {selectedLibraryId !== null && seriesList.length > 1 && (
                <button
                  className="btn-tiny"
                  onClick={handleRegroupLibrary}
                  title="Re-agrupar carpetas secuenciales (respeta series manuales)"
                >
                  Auto
                </button>
              )}
            </div>
            {mergeSelection.length >= 2 && (
              <div className="merge-bar">
                <span>{mergeSelection.length} seleccionadas</span>
                <button className="btn btn-primary btn-xs" onClick={handleMergeSelected}>
                  Fusionar series
                </button>
              </div>
            )}
            <ul className="nav-list">
              {seriesList.map((s) => (
                <li
                  key={s.id}
                  className={selectedSeriesId === s.id ? "active" : ""}
                >
                  {seriesList.length > 1 && (
                    <input
                      type="checkbox"
                      className="merge-check"
                      checked={mergeSelection.includes(s.id)}
                      onChange={() => toggleMergeSelection(s.id)}
                      title="Seleccionar para fusionar series"
                    />
                  )}
                  <button
                    className="nav-item"
                    onClick={() => setSelectedSeriesId(s.id)}
                  >
                    {s.effectiveCoverImageId && (
                      <img
                        className="sidebar-thumb"
                        src={buildMediaUrl(
                          "thumb",
                          s.effectiveCoverImageId,
                          platform
                        )}
                        alt=""
                        loading="lazy"
                      />
                    )}
                    <div className="nav-text">
                      <span className="nav-title">{s.displayName}</span>
                      <span className="nav-meta">
                        {s.parentContext ? `${s.parentContext} · ` : ""}
                        {s.volumeCount > 1 ? `${s.volumeCount} vols · ` : ""}
                        {s.imageCount} imgs
                        {s.isAutoGrouped ? " · Auto" : ""}
                        {s.groupingLocked ? " · Manual" : ""}
                      </span>
                    </div>
                  </button>
                </li>
              ))}
            </ul>
          </section>
        </aside>

        <main className="content">
          {activeVolume && (
            <div className="volume-toolbar">
              <div className="volume-toolbar-left">
                {volumes.length > 1 && (
                  <div className="volume-tabs">
                    {volumes.map((v) => (
                      <button
                        key={v.id}
                        className={`tab ${selectedVolumeId === v.id ? "active" : ""}`}
                        onClick={() => setSelectedVolumeId(v.id)}
                      >
                        {v.folderName} ({v.fileCount})
                      </button>
                    ))}
                  </div>
                )}
                {(() => {
                  const tier = confidenceTier(activeVolume.sequenceConfidence);
                  return (
                    <span className={`conf-badge ${tier.cls}`}>
                      Confianza secuencia: {tier.label} (
                      {Math.round(activeVolume.sequenceConfidence * 100)}%)
                    </span>
                  );
                })()}
                {activeVolume.hasCustomOrder && (
                  <span className="conf-badge conf-manual">Orden manual</span>
                )}
              </div>
              <div className="volume-toolbar-right">
                {activeVolume.hasCustomOrder && (
                  <button className="btn btn-xs" onClick={handleResetOrder}>
                    Restablecer orden natural
                  </button>
                )}
                {volumes.length > 1 && (
                  <button
                    className="btn btn-xs"
                    onClick={() => handleSplitVolume(activeVolume.id)}
                  >
                    Separar volumen
                  </button>
                )}
              </div>
            </div>
          )}

          {images.length === 0 ? (
            <div className="empty-state">
              <h2>Listo para explorar y ordenar colecciones</h2>
              <p>
                Pulsa <strong>+ Agregar carpeta</strong> para escanear una colección,
                detectar secuencias y agrupar carpetas automáticamente. Luego podrás
                reordenar imágenes con <em>drag and drop</em>.
              </p>
              {appInfo && (
                <div className="info-box">
                  <div>
                    <strong>BD SQLite:</strong> <code>{appInfo.dbPath}</code>
                  </div>
                  <div>
                    <strong>Caché miniaturas:</strong>{" "}
                    <code>{appInfo.thumbCacheDir}</code>
                  </div>
                  <div>
                    <strong>Plataforma:</strong> {appInfo.platform} · v
                    {appInfo.version}
                  </div>
                </div>
              )}
            </div>
          ) : (
            <div className="image-grid">
              {images.map((img, idx) => (
                <article
                  key={img.id}
                  className={`image-card ${
                    dragImageId === img.id ? "dragging" : ""
                  } ${dragOverImageId === img.id ? "drag-over" : ""}`}
                  draggable
                  onDragStart={(e) => {
                    setDragImageId(img.id);
                    e.dataTransfer.effectAllowed = "move";
                    e.dataTransfer.setData("text/plain", String(img.id));
                  }}
                  onDragOver={(e) => {
                    e.preventDefault();
                    e.dataTransfer.dropEffect = "move";
                    if (dragOverImageId !== img.id) setDragOverImageId(img.id);
                  }}
                  onDragLeave={() => {
                    if (dragOverImageId === img.id) setDragOverImageId(null);
                  }}
                  onDrop={(e) => {
                    e.preventDefault();
                    handleDropImage(img.id);
                  }}
                  onDragEnd={() => {
                    setDragImageId(null);
                    setDragOverImageId(null);
                  }}
                  onClick={() => setPreviewImage(img)}
                >
                  <div className="thumb-frame">
                    <img
                      src={buildMediaUrl("thumb", img.id, platform)}
                      alt={img.fileName}
                      loading="lazy"
                      decoding="async"
                      draggable={false}
                    />
                    <span className="order-badge">#{idx + 1}</span>
                    <span className={`status-pill status-${img.formatStatus}`}>
                      {img.formatStatus}
                    </span>
                  </div>
                  <div className="card-body">
                    <div className="card-title" title={img.fileName}>
                      {img.fileName}
                    </div>
                    <div className="card-meta">
                      {img.width && img.height
                        ? `${img.width}×${img.height}`
                        : "—"}{" "}
                      · {formatBytes(img.sizeBytes)}
                      {img.exifOrientation !== 1
                        ? ` · EXIF ${img.exifOrientation}`
                        : ""}
                    </div>
                    <div className="card-fp" title={img.naturalSortKey}>
                      {img.customOrder !== null
                        ? `orden manual: ${img.customOrder + 1}`
                        : `fp: ${img.contentFingerprint.slice(0, 12)}…`}
                    </div>
                  </div>
                </article>
              ))}
            </div>
          )}
        </main>
      </div>

      {previewImage && (
        <div className="modal-backdrop" onClick={() => setPreviewImage(null)}>
          <div className="modal-content" onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <div>
                <strong>{previewImage.fileName}</strong>
                <span className="modal-sub">
                  {" "}
                  · cargado vía <code>img://</code> ·{" "}
                  {previewImage.width && previewImage.height
                    ? `${previewImage.width}×${previewImage.height}`
                    : "sin dimensiones"}
                </span>
              </div>
              <button
                className="btn"
                onClick={() => setPreviewImage(null)}
              >
                Cerrar
              </button>
            </div>
            <div className="modal-image-wrap">
              <img
                src={buildMediaUrl("img", previewImage.id, platform)}
                alt={previewImage.fileName}
              />
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
