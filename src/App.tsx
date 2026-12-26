import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open } from "@tauri-apps/plugin-dialog";
import { CascadeView } from "./components/CascadeView";
import { ConfirmDeleteModal } from "./components/ConfirmDeleteModal";
import { DetailView } from "./components/DetailView";
import { FileOpsModal } from "./components/FileOpsModal";
import { LibraryView } from "./components/LibraryView";
import { RenameSeriesModal } from "./components/RenameSeriesModal";
import { SeriesView } from "./components/SeriesView";
import { ThumbnailsView } from "./components/ThumbnailsView";
import { useIdleMouse } from "./hooks/useIdleMouse";
import type {
  AppInfoDto,
  AppSettingsDto,
  BatchSummaryDto,
  CacheStatsDto,
  DeleteResultDto,
  ImageDto,
  LibraryDto,
  LibraryItemDto,
  ScanProgressPayload,
  ScanStatusDto,
  ScreenState,
  ViewMode,
  VolumeDto,
} from "./types";

interface AutoScanBanner {
  kind: "scanning" | "ok" | "warn";
  text: string;
}

export default function App() {
  const [appInfo, setAppInfo] = useState<AppInfoDto | null>(null);
  const [cacheStats, setCacheStats] = useState<CacheStatsDto | null>(null);
  const [libraries, setLibraries] = useState<LibraryDto[]>([]);
  const [libraryItems, setLibraryItems] = useState<LibraryItemDto[]>([]);
  const [startupAutoScanLibraryId, setStartupAutoScanLibraryId] = useState<number | null>(
    null
  );

  // Explicit 3-level navigation: library -> series -> viewer
  const [navigation, setNavigation] = useState<ScreenState>({ screen: "library" });
  const [volumes, setVolumes] = useState<VolumeDto[]>([]);
  const [images, setImages] = useState<ImageDto[]>([]);

  // View mode defaults strictly to "detail" (order: Detallada, Cascada, Miniaturas).
  const [viewMode, setViewMode] = useState<ViewMode>("detail");
  const [detailIndex, setDetailIndex] = useState(0);
  const [isFullscreen, setIsFullscreen] = useState(false);
  const showExitFullscreen = useIdleMouse(isFullscreen, 2500);

  const [followSymlinks, setFollowSymlinks] = useState(false);
  const [mergeSelection, setMergeSelection] = useState<number[]>([]);
  const [renameTarget, setRenameTarget] = useState<LibraryItemDto | null>(null);
  const [renameVolumeTarget, setRenameVolumeTarget] = useState<VolumeDto | null>(null);
  const [selectedImageIds, setSelectedImageIds] = useState<Set<number>>(new Set());
  const [selectionMode, setSelectionMode] = useState(false);
  const [showDeleteConfirm, setShowDeleteConfirm] = useState(false);
  const [showFileOps, setShowFileOps] = useState(false);
  const [recentBatches, setRecentBatches] = useState<BatchSummaryDto[]>([]);

  const pendingDetailPageRef = useRef<"first" | "last">("first");

  const [isScanning, setIsScanning] = useState(false);
  const [progress, setProgress] = useState<ScanProgressPayload | null>(null);
  const [scanToast, setScanToast] = useState<string | null>(null);
  const [autoScanStatus, setAutoScanStatus] = useState<AutoScanBanner | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  const autoScanInFlightRef = useRef(false);
  const startupAutoScanCheckedRef = useRef(false);
  const toastTimerRef = useRef<number | null>(null);
  const autoScanTimerRef = useRef<number | null>(null);

  const platform = appInfo?.platform;

  const scheduleToastClear = useCallback((ms = 7000) => {
    if (toastTimerRef.current !== null) window.clearTimeout(toastTimerRef.current);
    toastTimerRef.current = window.setTimeout(() => {
      setScanToast(null);
      toastTimerRef.current = null;
    }, ms);
  }, []);

  const scheduleAutoScanClear = useCallback((ms = 5000) => {
    if (autoScanTimerRef.current !== null) window.clearTimeout(autoScanTimerRef.current);
    autoScanTimerRef.current = window.setTimeout(() => {
      setAutoScanStatus(null);
      autoScanTimerRef.current = null;
    }, ms);
  }, []);

  useEffect(() => {
    return () => {
      if (toastTimerRef.current !== null) window.clearTimeout(toastTimerRef.current);
      if (autoScanTimerRef.current !== null) window.clearTimeout(autoScanTimerRef.current);
    };
  }, []);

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

  const refreshLibraryData = useCallback(async () => {
    const [libs, items] = await Promise.all([
      invoke<LibraryDto[]>("list_libraries"),
      invoke<LibraryItemDto[]>("list_library_items"),
    ]);
    setLibraries(libs);
    setLibraryItems(items);
    return { libs, items };
  }, []);

  const refreshVolumes = useCallback(async (seriesId: number) => {
    const list = await invoke<VolumeDto[]>("list_volumes", { seriesId });
    setVolumes(list);
    return list;
  }, []);

  const refreshImages = useCallback(async (volumeId: number) => {
    const list = await invoke<ImageDto[]>("list_images", { volumeId });
    setImages(list);
    return list;
  }, []);

  // Safe wrapper for Tauri v2 fullscreen window control.
  const applyWindowFullscreen = useCallback(async (next: boolean) => {
    try {
      await getCurrentWindow().setFullscreen(next);
    } catch {
      // Fallback gracefully when running in plain browser preview.
    }
    setIsFullscreen(next);
  }, []);

  const toggleFullscreen = useCallback(() => {
    applyWindowFullscreen(!isFullscreen);
  }, [applyWindowFullscreen, isFullscreen]);

  // Synchronize React fullscreen state if exited via OS shortcut (e.g., Alt+F11 / Win+Shift).
  useEffect(() => {
    const handleResize = async () => {
      try {
        const current = await getCurrentWindow().isFullscreen();
        setIsFullscreen((prev) => (prev !== current ? current : prev));
      } catch {
        // ignore outside Tauri runtime
      }
    };
    window.addEventListener("resize", handleResize);
    return () => window.removeEventListener("resize", handleResize);
  }, []);

  // Initial load: render Biblioteca immediately, then trigger optional startup auto-scan in background.
  useEffect(() => {
    let cancelled = false;

    invoke<AppInfoDto>("get_app_info")
      .then(setAppInfo)
      .catch((e) => setErrorMsg(String(e)));

    refreshCacheStats();
    refreshBatches();

    Promise.all([
      refreshLibraryData(),
      invoke<AppSettingsDto>("get_app_settings"),
      invoke<ScanStatusDto>("get_scan_status"),
    ])
      .then(async ([{ libs }, settings, scanStatus]) => {
        if (cancelled) return;
        setStartupAutoScanLibraryId(settings.startupAutoScanLibraryId);
        setIsScanning(scanStatus.isScanning);
        if (scanStatus.lastProgress) setProgress(scanStatus.lastProgress);

        if (
          !startupAutoScanCheckedRef.current &&
          settings.startupAutoScanLibraryId !== null &&
          !scanStatus.isScanning
        ) {
          startupAutoScanCheckedRef.current = true;
          const targetLib = libs.find((l) => l.id === settings.startupAutoScanLibraryId);
          if (targetLib) {
            autoScanInFlightRef.current = true;
            setAutoScanStatus({ kind: "scanning", text: "Buscando novedades…" });
            try {
              setIsScanning(true);
              await invoke("start_scan", {
                rootPath: targetLib.rootPath,
                followSymlinks: false,
              });
            } catch {
              autoScanInFlightRef.current = false;
              setIsScanning(false);
              setAutoScanStatus({
                kind: "warn",
                text: "Fuente de auto-escaneo no disponible",
              });
            }
          }
        }
      })
      .catch((e) => {
        if (!cancelled) setErrorMsg(String(e));
      });

    return () => {
      cancelled = true;
    };
  }, [refreshLibraryData, refreshCacheStats, refreshBatches]);

  // Listen to backend scan progress events.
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
          const wasAuto = autoScanInFlightRef.current;
          autoScanInFlightRef.current = false;
          setIsScanning(false);

          if (payload.phase === "completed") {
            refreshLibraryData().catch(() => {});
            refreshCacheStats();
            if (wasAuto) {
              const totalNews =
                payload.addedFolders + payload.addedImages + payload.updatedImages;
              if (totalNews > 0) {
                setAutoScanStatus({
                  kind: "ok",
                  text:
                    totalNews === 1
                      ? "1 novedad agregada"
                      : `${totalNews} novedades agregadas`,
                });
              } else {
                setAutoScanStatus({ kind: "ok", text: "Sin novedades" });
              }
              scheduleAutoScanClear(5000);
            } else {
              const msg =
                payload.message ??
                `Escaneo completado: ${payload.addedFolders} carpetas nuevas, ${payload.addedImages} imágenes nuevas, ${payload.skippedUnchanged} ya existentes (omitidas).`;
              setScanToast(msg);
              scheduleToastClear(8000);
            }
          } else if (payload.phase === "cancelled") {
            if (wasAuto) {
              setAutoScanStatus(null);
            } else {
              setScanToast("Escaneo cancelado.");
              scheduleToastClear(4000);
            }
          } else if (payload.phase === "error") {
            if (wasAuto) {
              // Non-intrusive warning when startup root is temporarily disconnected/unmounted.
              setAutoScanStatus({
                kind: "warn",
                text: "Fuente de auto-escaneo no disponible",
              });
            } else if (payload.message) {
              setErrorMsg(payload.message);
            }
          }
        } else {
          setIsScanning(true);
        }
      }
    );
    return () => {
      unlistenPromise.then((unlisten) => unlisten());
    };
  }, [refreshLibraryData, refreshCacheStats, scheduleAutoScanClear, scheduleToastClear]);

  // Derived active series and volume from navigation state.
  const activeSeries = useMemo(() => {
    if (navigation.screen === "library") return null;
    return libraryItems.find((i) => i.seriesId === navigation.seriesId) ?? null;
  }, [navigation, libraryItems]);

  const activeVolume = useMemo(() => {
    if (navigation.screen !== "viewer") return null;
    return volumes.find((v) => v.id === navigation.volumeId) ?? null;
  }, [navigation, volumes]);

  const { prevVolume, nextVolume } = useMemo(() => {
    if (navigation.screen !== "viewer") {
      return { prevVolume: null, nextVolume: null };
    }
    const currentVolumeIdx = volumes.findIndex((v) => v.id === navigation.volumeId);
    return {
      prevVolume: currentVolumeIdx > 0 ? volumes[currentVolumeIdx - 1] : null,
      nextVolume:
        currentVolumeIdx >= 0 && currentVolumeIdx < volumes.length - 1
          ? volumes[currentVolumeIdx + 1]
          : null,
    };
  }, [navigation, volumes]);

  // Load volumes whenever entering series or viewer screen.
  useEffect(() => {
    if (navigation.screen === "library") {
      setVolumes([]);
      setImages([]);
      return;
    }
    refreshVolumes(navigation.seriesId).catch((e) => setErrorMsg(String(e)));
  }, [navigation.screen, navigation.screen === "library" ? null : navigation.seriesId, refreshVolumes]);

  // Load images whenever entering a volume in viewer screen.
  useEffect(() => {
    if (navigation.screen !== "viewer") {
      setImages([]);
      return;
    }
    let cancelled = false;
    refreshImages(navigation.volumeId)
      .then((list) => {
        if (cancelled) return;
        if (pendingDetailPageRef.current === "last") {
          setDetailIndex(Math.max(0, list.length - 1));
          pendingDetailPageRef.current = "first";
        }
      })
      .catch((e) => setErrorMsg(String(e)));
    return () => {
      cancelled = true;
    };
  }, [navigation, refreshImages]);

  // Strict contextual visibility of [Detallada, Cascada, Miniaturas] and Fullscreen button.
  const showViewerControls =
    navigation.screen === "viewer" && activeVolume !== null && images.length > 0;

  // Ensure fullscreen exits if viewer controls disappear.
  useEffect(() => {
    if (isFullscreen && !showViewerControls) {
      applyWindowFullscreen(false);
    }
  }, [isFullscreen, showViewerControls, applyWindowFullscreen]);

  const clearImageSelection = useCallback(() => {
    setSelectedImageIds(new Set());
    setSelectionMode(false);
    setShowDeleteConfirm(false);
  }, []);

  const goToLibrary = useCallback(() => {
    if (isFullscreen) applyWindowFullscreen(false);
    setShowFileOps(false);
    clearImageSelection();
    setNavigation({ screen: "library" });
  }, [isFullscreen, applyWindowFullscreen, clearImageSelection]);

  const goToSeries = useCallback(
    (seriesId: number) => {
      if (isFullscreen) applyWindowFullscreen(false);
      setShowFileOps(false);
      clearImageSelection();
      setNavigation({ screen: "series", seriesId });
    },
    [isFullscreen, applyWindowFullscreen, clearImageSelection]
  );

  const openVolume = useCallback(
    (
      seriesId: number,
      volumeId: number,
      options?: { preserveFullscreen?: boolean; initialPage?: "first" | "last" }
    ) => {
      if (!options?.preserveFullscreen && isFullscreen) {
        applyWindowFullscreen(false);
      }
      clearImageSelection();
      pendingDetailPageRef.current = options?.initialPage ?? "first";
      setViewMode("detail"); // Always default to Detallada when opening a chapter/folder.
      setDetailIndex(0);
      setNavigation({ screen: "viewer", seriesId, volumeId });
    },
    [isFullscreen, applyWindowFullscreen, clearImageSelection]
  );

  const openLibraryItem = useCallback(
    (item: LibraryItemDto) => {
      if (item.volumeCount > 1) {
        goToSeries(item.seriesId);
      } else if (item.singleVolumeId !== null) {
        openVolume(item.seriesId, item.singleVolumeId);
      }
    },
    [goToSeries, openVolume]
  );

  const handleBackFromViewer = useCallback(() => {
    if (activeSeries && activeSeries.volumeCount > 1) {
      goToSeries(activeSeries.seriesId);
    } else {
      goToLibrary();
    }
  }, [activeSeries, goToSeries, goToLibrary]);

  // Unified global keyboard shortcuts & Escape priority:
  // Modal > Fullscreen exit > Viewer back > Series back
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (
        e.target instanceof HTMLInputElement ||
        e.target instanceof HTMLTextAreaElement ||
        e.target instanceof HTMLSelectElement
      ) {
        return;
      }

      if (e.key === "Escape") {
        if (showDeleteConfirm) {
          e.preventDefault();
          setShowDeleteConfirm(false);
        } else if (renameVolumeTarget) {
          e.preventDefault();
          setRenameVolumeTarget(null);
        } else if (renameTarget) {
          e.preventDefault();
          setRenameTarget(null);
        } else if (showFileOps) {
          e.preventDefault();
          setShowFileOps(false);
        } else if (isFullscreen) {
          e.preventDefault();
          applyWindowFullscreen(false);
        } else if (selectionMode) {
          e.preventDefault();
          clearImageSelection();
        } else if (navigation.screen === "viewer") {
          e.preventDefault();
          handleBackFromViewer();
        } else if (navigation.screen === "series") {
          e.preventDefault();
          goToLibrary();
        }
        return;
      }

      if (!showViewerControls || showDeleteConfirm || renameTarget || renameVolumeTarget || showFileOps) return;

      if (e.key === "F11" || (e.key.toLowerCase() === "f" && !e.ctrlKey && !e.metaKey && !e.altKey)) {
        e.preventDefault();
        toggleFullscreen();
      } else if (e.key === "1") {
        setViewMode("detail");
      } else if (e.key === "2") {
        setViewMode("cascade");
      } else if (e.key === "3") {
        setViewMode("thumbnails");
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    showDeleteConfirm,
    renameTarget,
    renameVolumeTarget,
    showFileOps,
    isFullscreen,
    selectionMode,
    navigation.screen,
    showViewerControls,
    applyWindowFullscreen,
    clearImageSelection,
    handleBackFromViewer,
    goToLibrary,
    toggleFullscreen,
  ]);

  const handleImportFolder = async () => {
    setErrorMsg(null);
    setScanToast(null);
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: "Seleccionar carpeta para importar",
      });
      if (!selected || typeof selected !== "string") return;
      autoScanInFlightRef.current = false;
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
    setScanToast(null);
    try {
      autoScanInFlightRef.current = false;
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
      if (startupAutoScanLibraryId === lib.id) {
        setStartupAutoScanLibraryId(null);
      }
      await refreshLibraryData();
      setMergeSelection([]);
    } catch (e) {
      setErrorMsg(String(e));
    }
  };

  const handleSetStartupAutoScan = async (libraryId: number | null) => {
    try {
      await invoke("set_startup_auto_scan_root", { libraryId });
      setStartupAutoScanLibraryId(libraryId);
      setAutoScanStatus(null);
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
    if (mergeSelection.length < 2) return;
    const [targetId, ...sourceIds] = mergeSelection;
    try {
      await invoke("merge_series", {
        targetSeriesId: targetId,
        sourceSeriesIds: sourceIds,
      });
      setMergeSelection([]);
      await refreshLibraryData();
    } catch (e) {
      setErrorMsg(String(e));
    }
  };

  const handleRegroupLibrary = async (libraryId: number) => {
    try {
      await invoke("regroup_library", { libraryId });
      await refreshLibraryData();
      if (navigation.screen !== "library") {
        await refreshVolumes(navigation.seriesId);
      }
    } catch (e) {
      setErrorMsg(String(e));
    }
  };

  const handleSplitVolume = async (volumeId: number) => {
    try {
      await invoke("split_volume", { volumeId });
      const { items } = await refreshLibraryData();
      if (navigation.screen === "series") {
        const updatedVols = await refreshVolumes(navigation.seriesId);
        if (updatedVols.length <= 1) {
          const updatedSeries = items.find((i) => i.seriesId === navigation.seriesId);
          if (!updatedSeries) goToLibrary();
          else if (updatedSeries.volumeCount === 1 && updatedSeries.singleVolumeId !== null) {
            goToLibrary();
          }
        }
      } else if (navigation.screen === "viewer") {
        goToLibrary();
      }
    } catch (e) {
      setErrorMsg(String(e));
    }
  };

  const handleReorderSeries = async (orderedItems: LibraryItemDto[]) => {
    setLibraryItems(orderedItems);
    try {
      await invoke("reorder_series", {
        orderedSeriesIds: orderedItems.map((i) => i.seriesId),
      });
    } catch (e) {
      setErrorMsg(String(e));
      await refreshLibraryData();
    }
  };

  const handleConfirmRenameSeries = async (newName: string) => {
    if (!renameTarget) return;
    await invoke("rename_series", {
      seriesId: renameTarget.seriesId,
      newName,
    });
    setRenameTarget(null);
    await refreshLibraryData();
  };

  const handleConfirmRenameVolume = async (newName: string) => {
    if (!renameVolumeTarget) return;
    const saved = await invoke<string>("rename_volume", {
      volumeId: renameVolumeTarget.id,
      newName,
    });
    const seriesId = renameVolumeTarget.seriesId;
    setVolumes((prev) =>
      prev.map((v) =>
        v.id === renameVolumeTarget.id ? { ...v, folderName: saved } : v
      )
    );
    setRenameVolumeTarget(null);
    await refreshVolumes(seriesId);
    await refreshLibraryData();
  };

  const handleReorderVolumes = async (orderedVolumes: VolumeDto[]) => {
    if (navigation.screen === "library") return;
    setVolumes(orderedVolumes);
    try {
      await invoke("reorder_volumes", {
        seriesId: navigation.seriesId,
        orderedVolumeIds: orderedVolumes.map((v) => v.id),
      });
      await refreshLibraryData();
    } catch (e) {
      setErrorMsg(String(e));
      await refreshVolumes(navigation.seriesId);
    }
  };

  const handleReorderImages = async (orderedImages: ImageDto[]) => {
    if (navigation.screen !== "viewer") return;
    setImages(orderedImages);
    try {
      await invoke("reorder_images", {
        volumeId: navigation.volumeId,
        orderedImageIds: orderedImages.map((i) => i.id),
      });
      await refreshVolumes(navigation.seriesId);
      await refreshLibraryData();
    } catch (e) {
      setErrorMsg(String(e));
      await refreshImages(navigation.volumeId);
    }
  };

  const handleConfirmDeleteSelected = async () => {
    if (navigation.screen !== "viewer" || selectedImageIds.size === 0) return;
    const ids = Array.from(selectedImageIds);
    try {
      const result = await invoke<DeleteResultDto>("delete_images_permanently", {
        imageIds: ids,
      });
      clearImageSelection();
      const updatedImages = await refreshImages(navigation.volumeId);
      await refreshVolumes(navigation.seriesId);
      await refreshLibraryData();
      if (updatedImages.length > 0 && detailIndex >= updatedImages.length) {
        setDetailIndex(updatedImages.length - 1);
      } else if (updatedImages.length === 0) {
        setDetailIndex(0);
      }
      if (result.failedCount > 0) {
        setErrorMsg(
          `Se eliminaron ${result.deletedCount} imágenes y fallaron ${result.failedCount}: ${result.errors.join(" ")}`
        );
      } else {
        setScanToast(
          result.deletedCount === 1
            ? "1 imagen eliminada permanentemente."
            : `${result.deletedCount} imágenes eliminadas permanentemente.`
        );
        scheduleToastClear(6000);
      }
      if (result.errors.length > 0 && result.failedCount === 0) {
        setScanToast(result.errors.join(" "));
        scheduleToastClear(7000);
      }
    } catch (e) {
      setShowDeleteConfirm(false);
      setErrorMsg(String(e));
    }
  };

  const handleResetOrder = async () => {
    if (navigation.screen !== "viewer") return;
    try {
      await invoke("reset_volume_custom_order", { volumeId: navigation.volumeId });
      await refreshImages(navigation.volumeId);
      await refreshVolumes(navigation.seriesId);
      await refreshLibraryData();
    } catch (e) {
      setErrorMsg(String(e));
    }
  };

  const handleSetVolumeCover = async (imageId: number | null) => {
    if (navigation.screen !== "viewer") return;
    try {
      await invoke("set_volume_cover", {
        volumeId: navigation.volumeId,
        imageId,
      });
      await refreshVolumes(navigation.seriesId);
    } catch (e) {
      setErrorMsg(String(e));
    }
  };

  const handleSetSeriesCover = async (imageId: number | null) => {
    if (navigation.screen === "library") return;
    try {
      await invoke("set_series_cover", {
        seriesId: navigation.seriesId,
        imageId,
      });
      await refreshLibraryData();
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
    await refreshLibraryData();
    if (navigation.screen !== "library") {
      await refreshVolumes(navigation.seriesId);
    }
    if (navigation.screen === "viewer") {
      await refreshImages(navigation.volumeId);
    }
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

  const pct =
    progress && progress.totalDiscovered > 0
      ? Math.min(
          100,
          Math.round((progress.scannedFiles / progress.totalDiscovered) * 100)
        )
      : 0;

  return (
    <div className={`app-shell ${isFullscreen ? "is-fullscreen" : ""}`}>
      {!isFullscreen && (
        <header className="topbar">
          <div className="topbar-left">
            <button
              className="brand-btn"
              onClick={goToLibrary}
              title="Ir a la Biblioteca"
            >
              <span className="brand-dot" />
              <strong>Opsis</strong>
            </button>

            <nav className="breadcrumbs" aria-label="Ruta de navegación">
              <button
                className={`crumb ${navigation.screen === "library" ? "is-current" : ""}`}
                onClick={goToLibrary}
              >
                Biblioteca
              </button>

              {activeSeries &&
                (navigation.screen === "series" || activeSeries.volumeCount > 1) && (
                  <>
                    <span className="crumb-sep">/</span>
                    <button
                      className={`crumb ${navigation.screen === "series" ? "is-current" : ""}`}
                      onClick={() => goToSeries(activeSeries.seriesId)}
                    >
                      {activeSeries.displayName}
                    </button>
                  </>
                )}

              {navigation.screen === "viewer" && activeVolume && (
                <>
                  <span className="crumb-sep">/</span>
                  <span className="crumb is-current">{activeVolume.folderName}</span>
                  <button
                    className="btn-tiny"
                    onClick={() => setRenameVolumeTarget(activeVolume)}
                    title="Renombrar capítulo (solo en Opsis)"
                    aria-label={`Renombrar capítulo ${activeVolume.folderName}`}
                  >
                    ✎
                  </button>
                </>
              )}
            </nav>
          </div>

          {showViewerControls && (
            <div className="topbar-center">
              <div className="view-switcher" role="group" aria-label="Modos de vista">
                <button
                  className={`switch-btn ${viewMode === "detail" ? "active" : ""}`}
                  aria-pressed={viewMode === "detail"}
                  onClick={() => setViewMode("detail")}
                  title="Modo Detallada (tecla 1)"
                >
                  Detallada
                </button>
                <button
                  className={`switch-btn ${viewMode === "cascade" ? "active" : ""}`}
                  aria-pressed={viewMode === "cascade"}
                  onClick={() => setViewMode("cascade")}
                  title="Modo Cascada (tecla 2)"
                >
                  Cascada
                </button>
                <button
                  className={`switch-btn ${viewMode === "thumbnails" ? "active" : ""}`}
                  aria-pressed={viewMode === "thumbnails"}
                  onClick={() => setViewMode("thumbnails")}
                  title="Modo Miniaturas (tecla 3)"
                >
                  Miniaturas
                </button>
              </div>
              <button
                className="btn btn-xs fullscreen-btn"
                onClick={toggleFullscreen}
                title="Pantalla completa (F o F11)"
                aria-label="Pantalla completa"
              >
                ⛶ Pantalla completa
              </button>
            </div>
          )}

          <div className="topbar-actions">
            {autoScanStatus && (
              <button
                className={`autoscan-pill pill-${autoScanStatus.kind}`}
                onClick={() => setAutoScanStatus(null)}
                title="Estado de auto-escaneo al iniciar"
              >
                {autoScanStatus.text}
              </button>
            )}
            {isScanning && !autoScanInFlightRef.current && (
              <button className="btn btn-danger btn-xs" onClick={handleCancelScan}>
                Cancelar escaneo
              </button>
            )}
          </div>
        </header>
      )}

      {!isFullscreen && errorMsg && (
        <div className="banner banner-error">
          <span>{errorMsg}</span>
          <button className="btn-link" onClick={() => setErrorMsg(null)}>
            Cerrar
          </button>
        </div>
      )}

      {!isFullscreen && scanToast && (
        <div className="banner banner-ok">
          <span>{scanToast}</span>
          <button className="btn-link" onClick={() => setScanToast(null)}>
            Cerrar
          </button>
        </div>
      )}

      {!isFullscreen && interruptedBatch && (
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

      {!isFullscreen && progress && isScanning && !autoScanInFlightRef.current && (
        <div className={`banner banner-progress phase-${progress.phase}`}>
          <div className="progress-header">
            <strong>
              {progress.phase === "discovering" && "Explorando carpetas..."}
              {progress.phase === "indexing" && `Indexando (${pct}%)`}
              {progress.phase === "pruning" && "Actualizando índices..."}
            </strong>
            <span className="progress-stats">
              {progress.scannedFiles}/{progress.totalDiscovered} · Carpetas nuevas:{" "}
              {progress.addedFolders} · Nuevas: {progress.addedImages} · Omitidas:{" "}
              {progress.skippedUnchanged}
            </span>
          </div>
          <div className="progress-bar">
            <div className="progress-fill" style={{ width: `${pct}%` }} />
          </div>
        </div>
      )}

      <main className={`content ${isFullscreen ? "is-fullscreen" : ""}`}>
        {navigation.screen === "library" && (
          <LibraryView
            items={libraryItems}
            libraries={libraries}
            startupAutoScanLibraryId={startupAutoScanLibraryId}
            isScanning={isScanning}
            followSymlinks={followSymlinks}
            platform={platform}
            appInfo={appInfo}
            cacheStats={cacheStats}
            mergeSelection={mergeSelection}
            onToggleFollowSymlinks={setFollowSymlinks}
            onImportFolder={handleImportFolder}
            onRescanLibrary={handleRescanLibrary}
            onRemoveLibrary={handleRemoveLibrary}
            onRegroupLibrary={handleRegroupLibrary}
            onSetStartupAutoScan={handleSetStartupAutoScan}
            onOpenItem={openLibraryItem}
            onRenameSeries={setRenameTarget}
            onReorderSeries={handleReorderSeries}
            onToggleMergeSelection={toggleMergeSelection}
            onMergeSelected={handleMergeSelected}
            onClearMergeSelection={() => setMergeSelection([])}
            onClearCache={handleClearCache}
          />
        )}

        {navigation.screen === "series" && activeSeries && (
          <SeriesView
            series={activeSeries}
            volumes={volumes}
            platform={platform}
            onOpenVolume={(volumeId) => openVolume(activeSeries.seriesId, volumeId)}
            onSplitVolume={handleSplitVolume}
            onSetSeriesCover={handleSetSeriesCover}
            onRenameSeries={setRenameTarget}
            onRenameVolume={setRenameVolumeTarget}
            onReorderVolumes={handleReorderVolumes}
          />
        )}

        {navigation.screen === "viewer" && (
          <>
            {!isFullscreen && activeVolume && viewMode !== "detail" && (
              <div className="volume-toolbar">
                <div className="volume-toolbar-left">
                  <button className="btn btn-xs" onClick={handleBackFromViewer}>
                    {activeSeries && activeSeries.volumeCount > 1
                      ? "← Capítulos"
                      : "← Biblioteca"}
                  </button>
                  <span className="conf-badge">
                    {images.length} {images.length === 1 ? "imagen" : "imágenes"}
                  </span>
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
                <h3>Esta carpeta no contiene imágenes disponibles</h3>
                <button className="btn btn-xs" onClick={handleBackFromViewer}>
                  ← Volver
                </button>
              </div>
            ) : viewMode === "detail" ? (
              <DetailView
                images={images}
                currentIndex={detailIndex}
                platform={platform}
                isFullscreen={isFullscreen}
                backLabel={
                  activeSeries && activeSeries.volumeCount > 1
                    ? "← Capítulos"
                    : "← Biblioteca"
                }
                volumeCoverImageId={activeVolume?.coverImageId ?? null}
                seriesCoverImageId={activeSeries?.coverImageId ?? null}
                prevVolumeName={prevVolume?.folderName ?? null}
                onPrevVolume={
                  prevVolume
                    ? () =>
                        openVolume(navigation.seriesId, prevVolume.id, {
                          preserveFullscreen: true,
                          initialPage: "last",
                        })
                    : undefined
                }
                nextVolumeName={nextVolume?.folderName ?? null}
                onNextVolume={
                  nextVolume
                    ? () =>
                        openVolume(navigation.seriesId, nextVolume.id, {
                          preserveFullscreen: true,
                          initialPage: "first",
                        })
                    : undefined
                }
                onChangeIndex={setDetailIndex}
                onBack={handleBackFromViewer}
                onSetVolumeCover={handleSetVolumeCover}
                onSetSeriesCover={handleSetSeriesCover}
              />
            ) : viewMode === "cascade" ? (
              <CascadeView
                images={images}
                platform={platform}
                isFullscreen={isFullscreen}
                onOpenDetail={(idx) => {
                  setDetailIndex(idx);
                  setViewMode("detail");
                }}
              />
            ) : (
              <ThumbnailsView
                images={images}
                platform={platform}
                volumeCoverImageId={activeVolume?.coverImageId ?? null}
                seriesCoverImageId={activeSeries?.coverImageId ?? null}
                selectedImageIds={selectedImageIds}
                selectionMode={selectionMode}
                onChangeSelection={(nextIds, mode) => {
                  setSelectedImageIds(nextIds);
                  setSelectionMode(mode);
                }}
                onRequestDeleteSelected={() => setShowDeleteConfirm(true)}
                onOpenDetail={(idx) => {
                  setDetailIndex(idx);
                  setViewMode("detail");
                }}
                onReorderImages={handleReorderImages}
                onSetVolumeCover={handleSetVolumeCover}
                onSetSeriesCover={handleSetSeriesCover}
              />
            )}
          </>
        )}
      </main>

      {isFullscreen && (
        <button
          className={`fullscreen-exit-btn ${showExitFullscreen ? "is-visible" : ""}`}
          onClick={() => applyWindowFullscreen(false)}
          aria-label="Salir de pantalla completa"
          title="Salir de pantalla completa (Esc)"
        >
          × Salir
        </button>
      )}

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

      {renameTarget && (
        <RenameSeriesModal
          currentName={renameTarget.displayName}
          onCancel={() => setRenameTarget(null)}
          onConfirm={handleConfirmRenameSeries}
        />
      )}

      {renameVolumeTarget && (
        <RenameSeriesModal
          currentName={renameVolumeTarget.folderName}
          title="Renombrar capítulo"
          subtitle="Solo cambia el nombre visible en Opsis; no modifica la carpeta en disco."
          placeholder="Nombre del capítulo"
          emptyError="El nombre del capítulo no puede estar vacío."
          onCancel={() => setRenameVolumeTarget(null)}
          onConfirm={handleConfirmRenameVolume}
        />
      )}

      {showDeleteConfirm && (
        <ConfirmDeleteModal
          count={selectedImageIds.size}
          onCancel={() => setShowDeleteConfirm(false)}
          onConfirm={handleConfirmDeleteSelected}
        />
      )}
    </div>
  );
}
