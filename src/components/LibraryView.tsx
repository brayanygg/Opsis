import { useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { invoke } from "@tauri-apps/api/core";
import { buildMediaUrl, formatBytes } from "../media";
import type { AppInfoDto, CacheStatsDto, LibraryDto, LibraryItemDto } from "../types";

interface LibraryViewProps {
  items: LibraryItemDto[];
  libraries: LibraryDto[];
  startupAutoScanLibraryId: number | null;
  isScanning: boolean;
  followSymlinks: boolean;
  platform?: string;
  appInfo: AppInfoDto | null;
  cacheStats: CacheStatsDto | null;
  mergeSelection: number[];
  onToggleFollowSymlinks: (next: boolean) => void;
  onImportFolder: () => void;
  onRescanLibrary: (lib: LibraryDto) => void;
  onRemoveLibrary: (lib: LibraryDto) => void;
  onRegroupLibrary: (libraryId: number) => void;
  onSetStartupAutoScan: (libraryId: number | null) => void;
  onOpenItem: (item: LibraryItemDto) => void;
  onToggleMergeSelection: (seriesId: number) => void;
  onMergeSelected: () => void;
  onClearMergeSelection: () => void;
  onClearCache: () => void;
}

const MIN_CARD_WIDTH = 190;
const GAP = 16;
const CARD_BODY_HEIGHT = 66;
const ROW_PADDING = 16;

function LibraryCard({
  item,
  platform,
  thumbHeight,
  mergeMode,
  isSelectedForMerge,
  onOpenItem,
  onToggleMergeSelection,
}: {
  item: LibraryItemDto;
  platform?: string;
  thumbHeight: number;
  mergeMode: boolean;
  isSelectedForMerge: boolean;
  onOpenItem: (item: LibraryItemDto) => void;
  onToggleMergeSelection: (seriesId: number) => void;
}) {
  const [imgFailed, setImgFailed] = useState(false);

  useEffect(() => {
    setImgFailed(false);
  }, [item.effectiveCoverImageId]);

  const isSeries = item.volumeCount > 1;
  const badgeText = isSeries
    ? `Serie · ${item.volumeCount} caps`
    : `Carpeta · ${item.totalImages} imgs`;

  return (
    <article
      className={`collection-card ${isSelectedForMerge ? "is-selected" : ""}`}
      onClick={() => {
        if (mergeMode) {
          onToggleMergeSelection(item.seriesId);
        } else {
          onOpenItem(item);
        }
      }}
      role="button"
      tabIndex={0}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          if (mergeMode) {
            onToggleMergeSelection(item.seriesId);
          } else {
            onOpenItem(item);
          }
        }
      }}
    >
      <div
        className="collection-cover"
        style={{ height: `${thumbHeight}px` }}
      >
        {item.effectiveCoverImageId && !imgFailed ? (
          <img
            src={buildMediaUrl("thumb", item.effectiveCoverImageId, platform)}
            alt={item.displayName}
            loading="lazy"
            decoding="async"
            onError={() => setImgFailed(true)}
          />
        ) : (
          <div className="collection-fallback">
            <span className="fallback-icon">{isSeries ? "📚" : "🗂️"}</span>
            <span className="fallback-label">{item.displayName}</span>
          </div>
        )}

        <span className={`collection-badge ${isSeries ? "badge-series" : "badge-folder"}`}>
          {badgeText}
        </span>

        {item.coverImageId !== null && (
          <span className="manual-star" title="Portada manual">
            ★
          </span>
        )}

        {mergeMode && (
          <input
            type="checkbox"
            className="card-merge-check"
            checked={isSelectedForMerge}
            onChange={() => onToggleMergeSelection(item.seriesId)}
            onClick={(e) => e.stopPropagation()}
            aria-label={`Seleccionar ${item.displayName} para fusionar`}
          />
        )}
      </div>

      <div className="collection-body">
        <div className="collection-title" title={item.displayName}>
          {item.displayName}
        </div>
        <div className="collection-meta">
          {isSeries ? `${item.totalImages} imágenes` : item.libraryName}
          {item.isAutoGrouped ? " · Auto" : ""}
          {item.groupingLocked ? " · Manual" : ""}
        </div>
      </div>
    </article>
  );
}

export function LibraryView({
  items,
  libraries,
  startupAutoScanLibraryId,
  isScanning,
  followSymlinks,
  platform,
  appInfo,
  cacheStats,
  mergeSelection,
  onToggleFollowSymlinks,
  onImportFolder,
  onRescanLibrary,
  onRemoveLibrary,
  onRegroupLibrary,
  onSetStartupAutoScan,
  onOpenItem,
  onToggleMergeSelection,
  onMergeSelected,
  onClearMergeSelection,
  onClearCache,
}: LibraryViewProps) {
  const [searchQuery, setSearchQuery] = useState("");
  const [showManageDrawer, setShowManageDrawer] = useState(false);
  const [mergeMode, setMergeMode] = useState(false);
  const scrollRef = useRef<HTMLDivElement>(null);
  const [containerWidth, setContainerWidth] = useState(1000);

  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const observer = new ResizeObserver((entries) => {
      for (const entry of entries) {
        const w = Math.floor(entry.contentRect.width);
        if (w > 0) setContainerWidth(w);
      }
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  const filteredItems = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) return items;
    return items.filter(
      (item) =>
        item.displayName.toLowerCase().includes(q) ||
        item.libraryName.toLowerCase().includes(q) ||
        item.parentContext.toLowerCase().includes(q)
    );
  }, [items, searchQuery]);

  const columns = useMemo(() => {
    const inner = Math.max(containerWidth - 40, MIN_CARD_WIDTH);
    return Math.max(1, Math.floor((inner + GAP) / (MIN_CARD_WIDTH + GAP)));
  }, [containerWidth]);

  const cardWidth = useMemo(() => {
    const inner = Math.max(containerWidth - 40, MIN_CARD_WIDTH);
    return Math.floor((inner - GAP * (columns - 1)) / columns);
  }, [containerWidth, columns]);

  const thumbHeight = Math.round(cardWidth * 1.15);
  const useVirtual = filteredItems.length > 100;
  const rowHeight = thumbHeight + CARD_BODY_HEIGHT + ROW_PADDING;
  const rowCount = Math.ceil(filteredItems.length / columns);

  const rowVirtualizer = useVirtualizer({
    count: useVirtual ? rowCount : 0,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => rowHeight,
    overscan: 2,
  });

  useEffect(() => {
    if (useVirtual) rowVirtualizer.measure();
  }, [rowHeight, useVirtual, rowVirtualizer]);

  const virtualRows = useVirtual ? rowVirtualizer.getVirtualItems() : [];

  // Prefetch thumbnails for visible library covers.
  useEffect(() => {
    if (filteredItems.length === 0) return;
    let ids: number[];
    if (useVirtual && virtualRows.length > 0) {
      const startRow = virtualRows[0].index;
      const endRow = Math.min(rowCount - 1, virtualRows[virtualRows.length - 1].index + 1);
      ids = filteredItems
        .slice(startRow * columns, (endRow + 1) * columns)
        .map((i) => i.effectiveCoverImageId)
        .filter((id): id is number => id !== null);
    } else {
      ids = filteredItems
        .slice(0, 60)
        .map((i) => i.effectiveCoverImageId)
        .filter((id): id is number => id !== null);
    }
    if (ids.length > 0) {
      invoke("prefetch_thumbnails", { imageIds: ids }).catch(() => {});
    }
  }, [filteredItems, useVirtual, virtualRows, rowCount, columns]);

  const selectedSameLibrary = useMemo(() => {
    if (mergeSelection.length < 2) return false;
    const libs = new Set(
      items
        .filter((i) => mergeSelection.includes(i.seriesId))
        .map((i) => i.libraryId)
    );
    return libs.size === 1;
  }, [mergeSelection, items]);

  return (
    <div className="library-screen">
      <div className="library-toolbar">
        <div className="library-toolbar-left">
          <h1 className="screen-title">Biblioteca</h1>
          <span className="screen-count">
            {filteredItems.length}
            {searchQuery.trim() ? ` / ${items.length}` : ""}{" "}
            {filteredItems.length === 1 ? "colección" : "colecciones"}
          </span>
        </div>

        <div className="library-toolbar-right">
          {items.length > 0 && (
            <input
              type="search"
              className="search-input"
              placeholder="Buscar serie o carpeta…"
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              aria-label="Buscar en la biblioteca"
            />
          )}

          {libraries.length > 0 && (
            <label
              className="autoscan-select-wrap"
              title="Escanea automáticamente esta carpeta raíz al iniciar Opsis"
            >
              <span className="autoscan-label">Auto-escaneo:</span>
              <select
                className="autoscan-select"
                value={startupAutoScanLibraryId ?? ""}
                onChange={(e) => {
                  const val = e.target.value;
                  onSetStartupAutoScan(val === "" ? null : Number(val));
                }}
              >
                <option value="">Desactivado</option>
                {libraries.map((lib) => (
                  <option key={lib.id} value={lib.id}>
                    {lib.name}
                  </option>
                ))}
              </select>
            </label>
          )}

          {items.length > 1 && (
            <button
              className={`btn btn-xs ${mergeMode ? "btn-primary" : ""}`}
              onClick={() => {
                if (mergeMode) {
                  setMergeMode(false);
                  onClearMergeSelection();
                } else {
                  setMergeMode(true);
                }
              }}
            >
              {mergeMode ? "Listo" : "Fusionar"}
            </button>
          )}

          {libraries.length > 0 && (
            <button
              className={`btn btn-xs ${showManageDrawer ? "btn-primary" : ""}`}
              onClick={() => setShowManageDrawer((prev) => !prev)}
            >
              Raíces ({libraries.length})
            </button>
          )}

          <button
            className="btn btn-primary"
            onClick={onImportFolder}
            disabled={isScanning}
          >
            + Importar carpeta (Bulk)
          </button>
        </div>
      </div>

      {mergeMode && (
        <div className="merge-banner">
          <span>
            Selecciona 2 o más series/carpetas de la <strong>misma raíz</strong> para fusionarlas.
            ({mergeSelection.length} seleccionadas)
          </span>
          <div className="merge-banner-actions">
            {mergeSelection.length >= 2 && !selectedSameLibrary && (
              <span className="text-warn">Deben pertenecer a la misma carpeta raíz.</span>
            )}
            <button
              className="btn btn-primary btn-xs"
              disabled={!selectedSameLibrary}
              onClick={async () => {
                await onMergeSelected();
                setMergeMode(false);
              }}
            >
              Fusionar seleccionadas
            </button>
            <button
              className="btn btn-xs"
              onClick={() => {
                setMergeMode(false);
                onClearMergeSelection();
              }}
            >
              Cancelar
            </button>
          </div>
        </div>
      )}

      {showManageDrawer && libraries.length > 0 && (
        <div className="roots-panel">
          <div className="roots-panel-head">
            <strong>Carpetas raíz importadas</strong>
            <div className="roots-panel-meta">
              <label
                className="checkbox-label"
                title="Desactivado por defecto por seguridad"
              >
                <input
                  type="checkbox"
                  checked={followSymlinks}
                  onChange={(e) => onToggleFollowSymlinks(e.target.checked)}
                  disabled={isScanning}
                />
                Seguir symlinks
              </label>
              {cacheStats && (
                <span className="cache-inline">
                  Caché: {cacheStats.fileCount} ({formatBytes(cacheStats.totalBytes)})
                  <button className="btn-tiny" onClick={onClearCache}>
                    Limpiar
                  </button>
                </span>
              )}
            </div>
          </div>
          <ul className="roots-list">
            {libraries.map((lib) => {
              const isAuto = startupAutoScanLibraryId === lib.id;
              return (
                <li key={lib.id}>
                  <div className="root-info">
                    <span className="root-name">
                      {isAuto ? "⚡ " : ""}
                      {lib.name}
                    </span>
                    <span className="root-path" title={lib.rootPath}>
                      {lib.rootPath} · {lib.volumeCount} carpetas · {lib.imageCount} imgs
                    </span>
                  </div>
                  <div className="root-actions">
                    <button
                      className={`btn btn-xs ${isAuto ? "btn-primary" : ""}`}
                      onClick={() => onSetStartupAutoScan(isAuto ? null : lib.id)}
                      title="Activar/desactivar auto-escaneo al iniciar la app"
                    >
                      {isAuto ? "Auto al iniciar ✓" : "Auto al iniciar"}
                    </button>
                    <button
                      className="btn btn-xs"
                      onClick={() => onRegroupLibrary(lib.id)}
                      title="Re-agrupar carpetas secuenciales (respeta series manuales)"
                    >
                      Re-agrupar
                    </button>
                    <button
                      className="btn btn-xs"
                      onClick={() => onRescanLibrary(lib)}
                      disabled={isScanning}
                      title="Re-escanear incrementalmente sin duplicar"
                    >
                      ↻ Re-escanear
                    </button>
                    <button
                      className="btn btn-xs btn-danger-ghost"
                      onClick={() => onRemoveLibrary(lib)}
                      disabled={isScanning}
                      title="Quitar de la biblioteca (no borra archivos del disco)"
                    >
                      Quitar
                    </button>
                  </div>
                </li>
              );
            })}
          </ul>
        </div>
      )}

      {items.length === 0 ? (
        <div className="empty-state library-empty">
          <div className="empty-hero-icon">🖼️</div>
          <h2>Tu biblioteca de Opsis está vacía</h2>
          <p>
            Selecciona una <strong>carpeta madre</strong> y Opsis importará automáticamente
            todas sus subcarpetas con imágenes en un solo proceso incremental y sin duplicados.
          </p>
          <button
            className="btn btn-primary btn-lg"
            onClick={onImportFolder}
            disabled={isScanning}
          >
            + Importar carpeta madre (Bulk)
          </button>
          {appInfo && (
            <div className="info-box">
              <div>
                <strong>BD SQLite:</strong> <code>{appInfo.dbPath}</code>
              </div>
              <div>
                <strong>Caché miniaturas:</strong> <code>{appInfo.thumbCacheDir}</code>
              </div>
              <div>
                <strong>Plataforma:</strong> {appInfo.platform} · v{appInfo.version}
              </div>
            </div>
          )}
        </div>
      ) : filteredItems.length === 0 ? (
        <div className="empty-state">
          <h3>Sin resultados para “{searchQuery}”</h3>
          <button className="btn btn-xs" onClick={() => setSearchQuery("")}>
            Limpiar búsqueda
          </button>
        </div>
      ) : (
        <div ref={scrollRef} className="view-scroll collection-scroll">
          {useVirtual ? (
            <div
              className="virtual-canvas"
              style={{ height: `${rowVirtualizer.getTotalSize()}px` }}
            >
              {virtualRows.map((vRow) => {
                const rowStart = vRow.index * columns;
                const rowItems = filteredItems.slice(rowStart, rowStart + columns);
                return (
                  <div
                    key={vRow.key}
                    className="virtual-row"
                    style={{
                      transform: `translateY(${vRow.start}px)`,
                      gridTemplateColumns: `repeat(${columns}, ${cardWidth}px)`,
                      gap: `${GAP}px`,
                    }}
                  >
                    {rowItems.map((item) => (
                      <LibraryCard
                        key={item.seriesId}
                        item={item}
                        platform={platform}
                        thumbHeight={thumbHeight}
                        mergeMode={mergeMode}
                        isSelectedForMerge={mergeSelection.includes(item.seriesId)}
                        onOpenItem={onOpenItem}
                        onToggleMergeSelection={onToggleMergeSelection}
                      />
                    ))}
                  </div>
                );
              })}
            </div>
          ) : (
            <div className="collection-grid">
              {filteredItems.map((item) => (
                <LibraryCard
                  key={item.seriesId}
                  item={item}
                  platform={platform}
                  thumbHeight={220}
                  mergeMode={mergeMode}
                  isSelectedForMerge={mergeSelection.includes(item.seriesId)}
                  onOpenItem={onOpenItem}
                  onToggleMergeSelection={onToggleMergeSelection}
                />
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
