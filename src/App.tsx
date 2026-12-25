import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { buildMediaUrl, formatBytes } from "./media";
import { CascadeView } from "./components/CascadeView";
import { DetailView } from "./components/DetailView";
import { FileOpsModal } from "./components/FileOpsModal";
import { ThumbnailsView } from "./components/ThumbnailsView";
import type {
  AppInfoDto,
  BatchSummaryDto,
  CacheStatsDto,
  ImageDto,
  LibraryDto,
  ScanProgressPayload,
  ScanStatusDto,
  SeriesDto,
  ViewMode,
  VolumeDto,
} from "./types";

export default function App() {
  const [appInfo, setAppInfo] = useState<AppInfoDto | null>(null);
  const [cacheStats, setCacheStats] = useState<CacheStatsDto | null>(null);
  const [libraries, setLibraries] = useState<LibraryDto[]>([]);
  const [selectedLibraryId, setSelectedLibraryId] = useState<number | null>(null);
  const [seriesList, setSeriesList] = useState<SeriesDto[]>([]);
  const [selectedSeriesId, setSelectedSeriesId] = useState<number | null>(null);
  const [volumes, setVolumes] = useState<VolumeDto[]>([]);
  const [selectedVolumeId, setSelectedVolumeId] = useState<number | null>(null);
  const [images, setImages] = useState<ImageDto[]>([]);

  const [viewMode, setViewMode] = useState<ViewMode>("thumbnails");
  const [detailIndex, setDetailIndex] = useState(0);
  const [followSymlinks, setFollowSymlinks] = useState(false);
  const [mergeSelection, setMergeSelection] = useState<number[]>([]);
  const [showFileOps, setShowFileOps] = useState(false);
  const [recentBatches, setRecentBatches] = useState<BatchSummaryDto[]>([]);

  const [isScanning, setIsScanning] = useState(false);
  const [progress, setProgress] = useState<ScanProgressPayload | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  const platform = appInfo?.platform;

  const refreshCacheStats = useCallback(async () => {
    try {
      const stats = await invoke<CacheStatsDto>("get_cache_stats");
      setCacheStats(stats);
    } catch {
      // non-fatal
    }
  }, []);

  const refreshBatches = useCallback(async () => {
    try {
      const list = await invoke<BatchSummaryDto[]>("list_file_batches", {
        limit: 8,
      });
      setRecentBatches(list);
    } catch {
      // non-fatal
    }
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
    refreshCacheStats();
    refreshBatches();
  }, [refreshLibraries, refreshCacheStats, refreshBatches]);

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
            refreshCacheStats();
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
  }, [refreshLibraries, refreshCacheStats]);

  // Global view-mode keyboard shortcuts: 1 (Miniaturas), 2 (Cascada), 3 (Detallada).
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement) {
        return;
      }
      if (images.length === 0) return;
      if (e.key === "1") setViewMode("thumbnails");
      else if (e.key === "2") setViewMode("cascade");
      else if (e.key === "3") setViewMode("detail");
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [images.length]);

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
    setDetailIndex(0);
    refreshImages(selectedVolumeId).catch((e) => setErrorMsg(String(e)));
  }, [selectedVolumeId, refreshImages]);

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
      if (selectedSeriesId !== null) {
        await refreshVolumes(selectedSeriesId);
      }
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

  const handleReorderDrop = async (sourceId: number, targetId: number) => {
    if (
      selectedVolumeId === null ||
      selectedSeriesId === null ||
      selectedLibraryId === null
    ) {
      return;
    }

    const current = [...images];
    const fromIdx = current.findIndex((i) => i.id === sourceId);
    const toIdx = current.findIndex((i) => i.id === targetId);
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

  const handleSetVolumeCover = async (imageId: number | null) => {
    if (selectedVolumeId === null || selectedSeriesId === null) return;
    try {
      await invoke("set_volume_cover", {
        volumeId: selectedVolumeId,
        imageId,
      });
      await refreshVolumes(selectedSeriesId);
    } catch (e) {
      setErrorMsg(String(e));
    }
  };

  const handleSetSeriesCover = async (imageId: number | null) => {
    if (selectedSeriesId === null || selectedLibraryId === null) return;
    try {
      await invoke("set_series_cover", {
        seriesId: selectedSeriesId,
        imageId,
      });
      await refreshSeries(selectedLibraryId);
    } catch (e) {
      setErrorMsg(String(e));
    }
  };

  const handleClearCache = async () => {
    try {
      await invoke("clear_thumb_cache");
      await refreshCacheStats();
    } catch (e) {
      setErrorMsg(String(e));
    }
  };

  const handleAfterFileOps = async () => {
    await refreshBatches();
    if (selectedLibraryId !== null) await refreshLibraries(selectedLibraryId);
    if (selectedSeriesId !== null) await refreshVolumes(selectedSeriesId);
    if (selectedVolumeId !== null) await refreshImages(selectedVolumeId);
  };

  const handleRevertBatch = async (batchId: string) => {
    setErrorMsg(null);
    try {
      await invoke("revert_file_batch", { batchId });
      await handleAfterFileOps();
    } catch (e) {
      setErrorMsg(String(e));
    }
  };

  const interruptedBatch =
    recentBatches.find((b) => b.status === "in_progress") ?? null;

  const activeSeries = seriesList.find((s) => s.id === selectedSeriesId) ?? null;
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
          <span className="badge">v0.1.0 · Local-First</span>
        </div>

        <div className="view-switcher" role="tablist" aria-label="Modos de vista">
          <button
            className={`switch-btn ${viewMode === "thumbnails" ? "active" : ""}`}
            onClick={() => setViewMode("thumbnails")}
            title="Modo Miniaturas (tecla 1)"
          >
            Miniaturas
          </button>
          <button
            className={`switch-btn ${viewMode === "cascade" ? "active" : ""}`}
            onClick={() => setViewMode("cascade")}
            title="Modo Cascada (tecla 2)"
          >
            Cascada
          </button>
          <button
            className={`switch-btn ${viewMode === "detail" ? "active" : ""}`}
            onClick={() => setViewMode("detail")}
            disabled={images.length === 0}
            title="Modo Detallada (tecla 3)"
          >
            Detallada
          </button>
        </div>

        <div className="topbar-actions">
          <label
            className="checkbox-label"
            title="Desactivado por defecto por seguridad"
          >
            <input
              type="checkbox"
              checked={followSymlinks}
              onChange={(e) => setFollowSymlinks(e.target.checked)}
              disabled={isScanning}
            />
            Symlinks
          </label>
          {isScanning ? (
            <button className="btn btn-danger" onClick={handleCancelScan}>
              Cancelar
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

      {interruptedBatch && (
        <div className="banner banner-error">
          <span>
            Se detectó un lote interrumpido (<code>{interruptedBatch.batchId}</code>
            ). Puedes revertirlo para restaurar tus archivos.
          </span>
          <button
            className="btn btn-xs"
            onClick={() => handleRevertBatch(interruptedBatch.batchId)}
          >
            Revertir lote
          </button>
        </div>
      )}

      {progress && isScanning && (
        <div className={`banner banner-progress phase-${progress.phase}`}>
          <div className="progress-header">
            <strong>
              {progress.phase === "discovering" && "Explorando carpetas..."}
              {progress.phase === "indexing" && `Indexando (${pct}%)`}
              {progress.phase === "pruning" && "Actualizando índices..."}
            </strong>
            <span className="progress-stats">
              {progress.scannedFiles}/{progress.totalDiscovered} · Nuevas:{" "}
              {progress.indexedFiles} · Sin cambios: {progress.skippedUnchanged}
            </span>
          </div>
          <div className="progress-bar">
            <div className="progress-fill" style={{ width: `${pct}%` }} />
          </div>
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

          <section className="sidebar-series-section">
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
                <button
                  className="btn btn-primary btn-xs"
                  onClick={handleMergeSelected}
                >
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
                        decoding="async"
                      />
                    )}
                    <div className="nav-text">
                      <span className="nav-title">
                        {s.coverImageId !== null ? "★ " : ""}
                        {s.displayName}
                      </span>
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

          {cacheStats && (
            <div className="sidebar-footer">
              <div className="cache-info">
                <span>
                  Caché: {cacheStats.fileCount} ({formatBytes(cacheStats.totalBytes)})
                </span>
                <button
                  className="btn-tiny"
                  onClick={handleClearCache}
                  title="Limpiar caché de miniaturas en disco"
                >
                  Limpiar
                </button>
              </div>
            </div>
          )}
        </aside>

        <main className="content">
          {activeVolume && viewMode !== "detail" && (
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
                        {v.coverImageId !== null ? "★ " : ""}
                        {v.folderName} ({v.fileCount})
                      </button>
                    ))}
                  </div>
                )}
                {(() => {
                  const tier = confidenceTier(activeVolume.sequenceConfidence);
                  return (
                    <span className={`conf-badge ${tier.cls}`}>
                      Secuencia: {tier.label} (
                      {Math.round(activeVolume.sequenceConfidence * 100)}%)
                    </span>
                  );
                })()}
                {activeVolume.hasCustomOrder && (
                  <span className="conf-badge conf-manual">Orden manual</span>
                )}
              </div>
              <div className="volume-toolbar-right">
                {activeVolume.coverImageId !== null && (
                  <button
                    className="btn btn-xs"
                    onClick={() => handleSetVolumeCover(null)}
                  >
                    Portada carpeta auto
                  </button>
                )}
                {activeSeries?.coverImageId !== null && (
                  <button
                    className="btn btn-xs"
                    onClick={() => handleSetSeriesCover(null)}
                  >
                    Portada serie auto
                  </button>
                )}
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
                <button
                  className="btn btn-xs btn-primary"
                  onClick={() => setShowFileOps(true)}
                >
                  Renombrar / Mover…
                </button>
              </div>
            </div>
          )}

          {images.length === 0 ? (
            <div className="empty-state">
              <h2>Listo para explorar colecciones</h2>
              <p>
                Pulsa <strong>+ Agregar carpeta</strong> para escanear una colección y
                navegar en modo <strong>Miniaturas</strong>, <strong>Cascada</strong>{" "}
                o <strong>Detallada</strong>.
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
          ) : viewMode === "thumbnails" ? (
            <ThumbnailsView
              images={images}
              platform={platform}
              volumeCoverImageId={activeVolume?.coverImageId ?? null}
              seriesCoverImageId={activeSeries?.coverImageId ?? null}
              onOpenDetail={(idx) => {
                setDetailIndex(idx);
                setViewMode("detail");
              }}
              onReorderDrop={handleReorderDrop}
              onSetVolumeCover={handleSetVolumeCover}
              onSetSeriesCover={handleSetSeriesCover}
            />
          ) : viewMode === "cascade" ? (
            <CascadeView
              images={images}
              platform={platform}
              onOpenDetail={(idx) => {
                setDetailIndex(idx);
                setViewMode("detail");
              }}
            />
          ) : (
            <DetailView
              images={images}
              currentIndex={detailIndex}
              platform={platform}
              volumeCoverImageId={activeVolume?.coverImageId ?? null}
              seriesCoverImageId={activeSeries?.coverImageId ?? null}
              onChangeIndex={setDetailIndex}
              onBackToGrid={() => setViewMode("thumbnails")}
              onSetVolumeCover={handleSetVolumeCover}
              onSetSeriesCover={handleSetSeriesCover}
            />
          )}
        </main>
      </div>

      {showFileOps && activeVolume && (
        <FileOpsModal
          volumeId={activeVolume.id}
          volumeName={activeVolume.folderName}
          imageCount={images.length}
          recentBatches={recentBatches}
          onClose={() => setShowFileOps(false)}
          onCompleted={handleAfterFileOps}
          onRevertBatch={handleRevertBatch}
        />
      )}
    </div>
  );
}
