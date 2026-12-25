import { useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { invoke } from "@tauri-apps/api/core";
import { buildMediaUrl, formatBytes } from "../media";
import type { ImageDto } from "../types";

interface ThumbnailsViewProps {
  images: ImageDto[];
  platform?: string;
  volumeCoverImageId: number | null;
  seriesCoverImageId: number | null;
  onOpenDetail: (index: number) => void;
  onReorderDrop: (sourceId: number, targetId: number) => void;
  onSetVolumeCover: (imageId: number | null) => void;
  onSetSeriesCover: (imageId: number | null) => void;
}

const MIN_CARD_WIDTH = 185;
const GAP = 12;
const CARD_BODY_HEIGHT = 68;
const ROW_PADDING = 12;

export function ThumbnailsView({
  images,
  platform,
  volumeCoverImageId,
  seriesCoverImageId,
  onOpenDetail,
  onReorderDrop,
  onSetVolumeCover,
  onSetSeriesCover,
}: ThumbnailsViewProps) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const [containerWidth, setContainerWidth] = useState(900);
  const [dragImageId, setDragImageId] = useState<number | null>(null);
  const [dragOverImageId, setDragOverImageId] = useState<number | null>(null);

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
    const inner = Math.max(containerWidth - 32, MIN_CARD_WIDTH);
    return Math.max(1, Math.floor((inner + GAP) / (MIN_CARD_WIDTH + GAP)));
  }, [containerWidth]);

  const cardWidth = useMemo(() => {
    const inner = Math.max(containerWidth - 32, MIN_CARD_WIDTH);
    return Math.floor((inner - GAP * (columns - 1)) / columns);
  }, [containerWidth, columns]);

  const thumbHeight = Math.round(cardWidth * 0.75);
  const rowHeight = thumbHeight + CARD_BODY_HEIGHT + ROW_PADDING;
  const rowCount = Math.ceil(images.length / columns);

  const rowVirtualizer = useVirtualizer({
    count: rowCount,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => rowHeight,
    overscan: 2,
  });

  useEffect(() => {
    rowVirtualizer.measure();
  }, [rowHeight, rowVirtualizer]);

  const virtualRows = rowVirtualizer.getVirtualItems();

  // Prefetch visible + upcoming row thumbnails on the bounded Rust worker pool.
  useEffect(() => {
    if (virtualRows.length === 0 || images.length === 0) return;
    const startRow = virtualRows[0].index;
    const endRow = Math.min(rowCount - 1, virtualRows[virtualRows.length - 1].index + 2);
    const startIdx = startRow * columns;
    const endIdx = Math.min(images.length, (endRow + 1) * columns);
    const ids = images.slice(startIdx, endIdx).map((i) => i.id);
    if (ids.length > 0) {
      invoke("prefetch_thumbnails", { imageIds: ids }).catch(() => {});
    }
  }, [virtualRows, columns, rowCount, images]);

  return (
    <div ref={scrollRef} className="view-scroll thumbnails-scroll">
      <div
        className="virtual-canvas"
        style={{ height: `${rowVirtualizer.getTotalSize()}px` }}
      >
        {virtualRows.map((vRow) => {
          const rowStart = vRow.index * columns;
          const rowItems = images.slice(rowStart, rowStart + columns);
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
              {rowItems.map((img, localIdx) => {
                const idx = rowStart + localIdx;
                const isVolCover = volumeCoverImageId === img.id;
                const isSeriesCover = seriesCoverImageId === img.id;
                return (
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
                      const src = dragImageId;
                      setDragImageId(null);
                      setDragOverImageId(null);
                      if (src !== null && src !== img.id) {
                        onReorderDrop(src, img.id);
                      }
                    }}
                    onDragEnd={() => {
                      setDragImageId(null);
                      setDragOverImageId(null);
                    }}
                    onClick={() => onOpenDetail(idx)}
                  >
                    <div
                      className="thumb-frame"
                      style={{ height: `${thumbHeight}px` }}
                    >
                      <img
                        src={buildMediaUrl("thumb", img.id, platform)}
                        alt={img.fileName}
                        loading="lazy"
                        decoding="async"
                        draggable={false}
                      />
                      <span className="order-badge">#{idx + 1}</span>
                      {(isVolCover || isSeriesCover) && (
                        <span
                          className="cover-badge"
                          title="Portada manual asignada"
                        >
                          ★ {isSeriesCover ? "Serie" : "Carpeta"}
                        </span>
                      )}
                      <span className={`status-pill status-${img.formatStatus}`}>
                        {img.formatStatus}
                      </span>
                      <div
                        className="card-hover-actions"
                        onClick={(e) => e.stopPropagation()}
                      >
                        <button
                          className={`cover-btn ${isVolCover ? "active" : ""}`}
                          title={
                            isVolCover
                              ? "Restablecer portada de carpeta a automática (1ª imagen)"
                              : "Usar como portada de esta carpeta"
                          }
                          onClick={() =>
                            onSetVolumeCover(isVolCover ? null : img.id)
                          }
                        >
                          ★ Carp.
                        </button>
                        <button
                          className={`cover-btn ${isSeriesCover ? "active" : ""}`}
                          title={
                            isSeriesCover
                              ? "Restablecer portada de serie a automática (1ª imagen)"
                              : "Usar como portada de toda la serie"
                          }
                          onClick={() =>
                            onSetSeriesCover(isSeriesCover ? null : img.id)
                          }
                        >
                          ★ Serie
                        </button>
                      </div>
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
                          : `fp: ${img.contentFingerprint.slice(0, 10)}…`}
                      </div>
                    </div>
                  </article>
                );
              })}
            </div>
          );
        })}
      </div>
    </div>
  );
}
