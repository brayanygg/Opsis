import { useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { invoke } from "@tauri-apps/api/core";
import { buildMediaUrl } from "../media";
import type { LibraryItemDto, VolumeDto } from "../types";

interface SeriesViewProps {
  series: LibraryItemDto;
  volumes: VolumeDto[];
  platform?: string;
  onOpenVolume: (volumeId: number) => void;
  onSplitVolume: (volumeId: number) => void;
  onSetSeriesCover: (imageId: number | null) => void;
}

const MIN_CARD_WIDTH = 180;
const GAP = 16;
const CARD_BODY_HEIGHT = 60;
const ROW_PADDING = 16;

function ChapterCard({
  volume,
  platform,
  thumbHeight,
  seriesCoverImageId,
  canSplit,
  onOpenVolume,
  onSplitVolume,
  onSetSeriesCover,
}: {
  volume: VolumeDto;
  platform?: string;
  thumbHeight: number;
  seriesCoverImageId: number | null;
  canSplit: boolean;
  onOpenVolume: (volumeId: number) => void;
  onSplitVolume: (volumeId: number) => void;
  onSetSeriesCover: (imageId: number | null) => void;
}) {
  const [imgFailed, setImgFailed] = useState(false);

  useEffect(() => {
    setImgFailed(false);
  }, [volume.effectiveCoverImageId]);

  const coverId = volume.effectiveCoverImageId;
  const isSeriesCover = coverId !== null && seriesCoverImageId === coverId;

  return (
    <article
      className="collection-card"
      onClick={() => onOpenVolume(volume.id)}
      role="button"
      tabIndex={0}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          onOpenVolume(volume.id);
        }
      }}
    >
      <div
        className="collection-cover"
        style={{ height: `${thumbHeight}px` }}
      >
        {coverId && !imgFailed ? (
          <img
            src={buildMediaUrl("thumb", coverId, platform)}
            alt={volume.folderName}
            loading="lazy"
            decoding="async"
            onError={() => setImgFailed(true)}
          />
        ) : (
          <div className="collection-fallback">
            <span className="fallback-icon">📄</span>
            <span className="fallback-label">{volume.folderName}</span>
          </div>
        )}

        <span className="collection-badge badge-folder">
          {volume.fileCount} {volume.fileCount === 1 ? "img" : "imgs"}
        </span>

        {isSeriesCover && (
          <span className="manual-star" title="Portada actual de la serie">
            ★
          </span>
        )}

        <div
          className="card-hover-actions"
          onClick={(e) => e.stopPropagation()}
        >
          <button
            className="cover-btn"
            onClick={() => onOpenVolume(volume.id)}
            title="Abrir capítulo en modo Detallada"
          >
            Abrir
          </button>
          {coverId !== null && (
            <button
              className={`cover-btn ${isSeriesCover ? "active" : ""}`}
              onClick={() => onSetSeriesCover(isSeriesCover ? null : coverId)}
              title={
                isSeriesCover
                  ? "Restablecer portada de la serie a automática"
                  : "Usar la portada de este capítulo como portada de la serie"
              }
            >
              ★ Serie
            </button>
          )}
          {canSplit && (
            <button
              className="cover-btn"
              onClick={() => onSplitVolume(volume.id)}
              title="Separar de esta serie como carpeta independiente"
            >
              Separar
            </button>
          )}
        </div>
      </div>

      <div className="collection-body chapter-body">
        <div className="collection-title" title={volume.folderName}>
          {volume.folderName}
        </div>
        <div className="collection-meta">
          #{volume.orderIndex + 1} · {volume.fileCount} imgs
          {volume.hasCustomOrder ? " · Orden manual" : ""}
        </div>
      </div>
    </article>
  );
}

export function SeriesView({
  series,
  volumes,
  platform,
  onOpenVolume,
  onSplitVolume,
  onSetSeriesCover,
}: SeriesViewProps) {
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

  const columns = useMemo(() => {
    const inner = Math.max(containerWidth - 40, MIN_CARD_WIDTH);
    return Math.max(1, Math.floor((inner + GAP) / (MIN_CARD_WIDTH + GAP)));
  }, [containerWidth]);

  const cardWidth = useMemo(() => {
    const inner = Math.max(containerWidth - 40, MIN_CARD_WIDTH);
    return Math.floor((inner - GAP * (columns - 1)) / columns);
  }, [containerWidth, columns]);

  const thumbHeight = Math.round(cardWidth * 1.2);
  const useVirtual = volumes.length > 100;
  const rowHeight = thumbHeight + CARD_BODY_HEIGHT + ROW_PADDING;
  const rowCount = Math.ceil(volumes.length / columns);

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

  useEffect(() => {
    if (volumes.length === 0) return;
    let ids: number[];
    if (useVirtual && virtualRows.length > 0) {
      const startRow = virtualRows[0].index;
      const endRow = Math.min(rowCount - 1, virtualRows[virtualRows.length - 1].index + 1);
      ids = volumes
        .slice(startRow * columns, (endRow + 1) * columns)
        .map((v) => v.effectiveCoverImageId)
        .filter((id): id is number => id !== null);
    } else {
      ids = volumes
        .slice(0, 60)
        .map((v) => v.effectiveCoverImageId)
        .filter((id): id is number => id !== null);
    }
    if (ids.length > 0) {
      invoke("prefetch_thumbnails", { imageIds: ids }).catch(() => {});
    }
  }, [volumes, useVirtual, virtualRows, rowCount, columns]);

  return (
    <div className="series-screen">
      <div className="library-toolbar">
        <div className="library-toolbar-left">
          <h1 className="screen-title">{series.displayName}</h1>
          <span className="screen-count">
            {volumes.length} capítulos · {series.totalImages} imágenes
          </span>
        </div>

        <div className="library-toolbar-right">
          {series.coverImageId !== null && (
            <button
              className="btn btn-xs"
              onClick={() => onSetSeriesCover(null)}
            >
              Portada serie auto
            </button>
          )}
        </div>
      </div>

      {volumes.length === 0 ? (
        <div className="empty-state">
          <h3>Esta serie no tiene capítulos disponibles</h3>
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
                const rowItems = volumes.slice(rowStart, rowStart + columns);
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
                    {rowItems.map((vol) => (
                      <ChapterCard
                        key={vol.id}
                        volume={vol}
                        platform={platform}
                        thumbHeight={thumbHeight}
                        seriesCoverImageId={series.coverImageId}
                        canSplit={volumes.length > 1}
                        onOpenVolume={onOpenVolume}
                        onSplitVolume={onSplitVolume}
                        onSetSeriesCover={onSetSeriesCover}
                      />
                    ))}
                  </div>
                );
              })}
            </div>
          ) : (
            <div className="collection-grid">
              {volumes.map((vol) => (
                <ChapterCard
                  key={vol.id}
                  volume={vol}
                  platform={platform}
                  thumbHeight={220}
                  seriesCoverImageId={series.coverImageId}
                  canSplit={volumes.length > 1}
                  onOpenVolume={onOpenVolume}
                  onSplitVolume={onSplitVolume}
                  onSetSeriesCover={onSetSeriesCover}
                />
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
