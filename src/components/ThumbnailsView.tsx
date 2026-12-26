import { useEffect, useMemo, useRef, useState } from "react";
import {
  closestCenter,
  DndContext,
  DragOverlay,
  PointerSensor,
  useSensor,
  useSensors,
  type DragEndEvent,
  type DragStartEvent,
} from "@dnd-kit/core";
import {
  arrayMove,
  rectSortingStrategy,
  SortableContext,
  useSortable,
} from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import { useVirtualizer } from "@tanstack/react-virtual";
import { invoke } from "@tauri-apps/api/core";
import { buildMediaUrl, formatBytes } from "../media";
import type { ImageDto } from "../types";

interface ThumbnailsViewProps {
  images: ImageDto[];
  platform?: string;
  volumeCoverImageId: number | null;
  seriesCoverImageId: number | null;
  selectedImageIds: Set<number>;
  selectionMode: boolean;
  onChangeSelection: (next: Set<number>, mode: boolean) => void;
  onRequestDeleteSelected: () => void;
  onOpenDetail: (index: number) => void;
  onReorderImages: (orderedImages: ImageDto[]) => void;
  onSetVolumeCover: (imageId: number | null) => void;
  onSetSeriesCover: (imageId: number | null) => void;
}

const MIN_CARD_WIDTH = 185;
const GAP = 12;
const CARD_BODY_HEIGHT = 68;
const ROW_PADDING = 12;
const LONG_PRESS_MS = 450;
const MOVE_CANCEL_PX = 8;

function ImageCardVisual({
  img,
  idx,
  platform,
  thumbHeight,
  isVolCover,
  isSeriesCover,
  selectionMode,
  isSelected,
  isOverlay = false,
  onClick,
  onSetVolumeCover,
  onSetSeriesCover,
}: {
  img: ImageDto;
  idx: number;
  platform?: string;
  thumbHeight: number;
  isVolCover: boolean;
  isSeriesCover: boolean;
  selectionMode: boolean;
  isSelected: boolean;
  isOverlay?: boolean;
  onClick?: () => void;
  onSetVolumeCover: (imageId: number | null) => void;
  onSetSeriesCover: (imageId: number | null) => void;
}) {
  return (
    <article
      className={`image-card ${isSelected ? "is-selected" : ""} ${
        selectionMode ? "in-selection-mode" : ""
      } ${isOverlay ? "is-drag-overlay" : ""}`}
      onClick={onClick}
    >
      <div className="thumb-frame" style={{ height: `${thumbHeight}px` }}>
        <img
          src={buildMediaUrl("thumb", img.id, platform)}
          alt={img.fileName}
          loading="lazy"
          decoding="async"
          draggable={false}
        />
        <span className="order-badge">#{idx + 1}</span>
        {(isVolCover || isSeriesCover) && (
          <span className="cover-badge" title="Portada manual asignada">
            ★ {isSeriesCover ? "Serie" : "Carpeta"}
          </span>
        )}
        <span className={`status-pill status-${img.formatStatus}`}>
          {img.formatStatus}
        </span>

        {selectionMode && !isOverlay && (
          <span
            className={`thumb-select-check ${isSelected ? "checked" : ""}`}
            aria-hidden="true"
          >
            {isSelected ? "✓" : ""}
          </span>
        )}

        {!selectionMode && !isOverlay && (
          <div
            className="card-hover-actions"
            onClick={(e) => e.stopPropagation()}
            onPointerDown={(e) => e.stopPropagation()}
          >
            <button
              className={`cover-btn ${isVolCover ? "active" : ""}`}
              title={
                isVolCover
                  ? "Restablecer portada de carpeta a automática (1ª imagen)"
                  : "Usar como portada de esta carpeta"
              }
              onClick={() => onSetVolumeCover(isVolCover ? null : img.id)}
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
              onClick={() => onSetSeriesCover(isSeriesCover ? null : img.id)}
            >
              ★ Serie
            </button>
          </div>
        )}
      </div>
      <div className="card-body">
        <div className="card-title" title={img.fileName}>
          {img.fileName}
        </div>
        <div className="card-meta">
          {img.width && img.height ? `${img.width}×${img.height}` : "—"} ·{" "}
          {formatBytes(img.sizeBytes)}
          {img.exifOrientation !== 1 ? ` · EXIF ${img.exifOrientation}` : ""}
        </div>
        <div className="card-fp" title={img.naturalSortKey}>
          {img.customOrder !== null
            ? `orden manual: ${img.customOrder + 1}`
            : `fp: ${img.contentFingerprint.slice(0, 10)}…`}
        </div>
      </div>
    </article>
  );
}

function SortableImageCard({
  img,
  idx,
  platform,
  thumbHeight,
  isVolCover,
  isSeriesCover,
  selectionMode,
  isSelected,
  onToggleSelect,
  onLongPressSelect,
  onOpenDetail,
  onSetVolumeCover,
  onSetSeriesCover,
}: {
  img: ImageDto;
  idx: number;
  platform?: string;
  thumbHeight: number;
  isVolCover: boolean;
  isSeriesCover: boolean;
  selectionMode: boolean;
  isSelected: boolean;
  onToggleSelect: (id: number) => void;
  onLongPressSelect: (id: number) => void;
  onOpenDetail: (index: number) => void;
  onSetVolumeCover: (imageId: number | null) => void;
  onSetSeriesCover: (imageId: number | null) => void;
}) {
  const { attributes, listeners, setNodeRef, transform, transition, isDragging } =
    useSortable({
      id: img.id,
      disabled: selectionMode,
    });

  const pressTimerRef = useRef<number | null>(null);
  const startPosRef = useRef<{ x: number; y: number } | null>(null);
  const longPressFiredRef = useRef(false);

  const clearPressTimer = () => {
    if (pressTimerRef.current !== null) {
      window.clearTimeout(pressTimerRef.current);
      pressTimerRef.current = null;
    }
    startPosRef.current = null;
  };

  useEffect(() => {
    return () => clearPressTimer();
  }, []);

  // Cancel any pending long-press once dnd-kit initiates a drag.
  useEffect(() => {
    if (isDragging) {
      clearPressTimer();
    }
  }, [isDragging]);

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    longPressFiredRef.current = false;
    // Ignore right/middle click for drag & long-press.
    if (e.button === 0 && !selectionMode) {
      startPosRef.current = { x: e.clientX, y: e.clientY };
      pressTimerRef.current = window.setTimeout(() => {
        pressTimerRef.current = null;
        startPosRef.current = null;
        longPressFiredRef.current = true;
        onLongPressSelect(img.id);
      }, LONG_PRESS_MS);
    }
    // Forward to dnd-kit's pointer down handler.
    listeners?.onPointerDown?.(e);
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (startPosRef.current) {
      const dx = e.clientX - startPosRef.current.x;
      const dy = e.clientY - startPosRef.current.y;
      if (Math.hypot(dx, dy) > MOVE_CANCEL_PX) {
        clearPressTimer();
      }
    }
  };

  const handlePointerUpOrCancel = () => {
    clearPressTimer();
  };

  const handleClick = () => {
    if (longPressFiredRef.current) {
      longPressFiredRef.current = false;
      return;
    }
    if (selectionMode) {
      onToggleSelect(img.id);
    } else {
      onOpenDetail(idx);
    }
  };

  const style: React.CSSProperties = {
    transform: CSS.Transform.toString(transform),
    transition,
    opacity: isDragging ? 0.3 : 1,
    touchAction: selectionMode ? "auto" : "none",
  };

  return (
    <div
      ref={setNodeRef}
      style={style}
      {...attributes}
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={handlePointerUpOrCancel}
      onPointerCancel={handlePointerUpOrCancel}
      onPointerLeave={handlePointerUpOrCancel}
    >
      <ImageCardVisual
        img={img}
        idx={idx}
        platform={platform}
        thumbHeight={thumbHeight}
        isVolCover={isVolCover}
        isSeriesCover={isSeriesCover}
        selectionMode={selectionMode}
        isSelected={isSelected}
        onClick={handleClick}
        onSetVolumeCover={onSetVolumeCover}
        onSetSeriesCover={onSetSeriesCover}
      />
    </div>
  );
}

export function ThumbnailsView({
  images,
  platform,
  volumeCoverImageId,
  seriesCoverImageId,
  selectedImageIds,
  selectionMode,
  onChangeSelection,
  onRequestDeleteSelected,
  onOpenDetail,
  onReorderImages,
  onSetVolumeCover,
  onSetSeriesCover,
}: ThumbnailsViewProps) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const [containerWidth, setContainerWidth] = useState(900);
  const [activeDragId, setActiveDragId] = useState<number | null>(null);

  const sensors = useSensors(
    useSensor(PointerSensor, {
      activationConstraint: { distance: MOVE_CANCEL_PX },
    })
  );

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

  const sortableIds = useMemo(() => images.map((i) => i.id), [images]);

  const activeDragMeta = useMemo(() => {
    if (activeDragId === null) return null;
    const idx = images.findIndex((i) => i.id === activeDragId);
    if (idx === -1) return null;
    return { img: images[idx], idx };
  }, [activeDragId, images]);

  const handleDragStart = (event: DragStartEvent) => {
    if (selectionMode) return;
    setActiveDragId(Number(event.active.id));
  };

  const handleDragEnd = (event: DragEndEvent) => {
    const { active, over } = event;
    setActiveDragId(null);
    if (selectionMode || !over || active.id === over.id) return;

    const oldIndex = images.findIndex((i) => i.id === Number(active.id));
    const newIndex = images.findIndex((i) => i.id === Number(over.id));
    if (oldIndex === -1 || newIndex === -1 || oldIndex === newIndex) return;

    const reordered = arrayMove(images, oldIndex, newIndex);
    onReorderImages(reordered);
  };

  const handleLongPressSelect = (id: number) => {
    setActiveDragId(null);
    const next = new Set(selectedImageIds);
    next.add(id);
    onChangeSelection(next, true);
  };

  const handleToggleSelect = (id: number) => {
    const next = new Set(selectedImageIds);
    if (next.has(id)) {
      next.delete(id);
    } else {
      next.add(id);
    }
    onChangeSelection(next, next.size > 0);
  };

  const handleClearSelection = () => {
    onChangeSelection(new Set(), false);
  };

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
    <div className="thumbnails-container">
      {selectionMode && (
        <div className="selection-floating-bar" role="region" aria-label="Acciones de selección">
          <span className="selection-count">
            {selectedImageIds.size}{" "}
            {selectedImageIds.size === 1 ? "seleccionada" : "seleccionadas"}
          </span>
          <button className="btn btn-xs" onClick={handleClearSelection}>
            Cancelar
          </button>
          <button
            className="btn btn-xs btn-danger"
            disabled={selectedImageIds.size === 0}
            onClick={onRequestDeleteSelected}
          >
            Eliminar seleccionados ({selectedImageIds.size})
          </button>
        </div>
      )}

      <DndContext
        sensors={sensors}
        collisionDetection={closestCenter}
        onDragStart={handleDragStart}
        onDragEnd={handleDragEnd}
        onDragCancel={() => setActiveDragId(null)}
      >
        <SortableContext items={sortableIds} strategy={rectSortingStrategy}>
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
                      return (
                        <SortableImageCard
                          key={img.id}
                          img={img}
                          idx={idx}
                          platform={platform}
                          thumbHeight={thumbHeight}
                          isVolCover={volumeCoverImageId === img.id}
                          isSeriesCover={seriesCoverImageId === img.id}
                          selectionMode={selectionMode}
                          isSelected={selectedImageIds.has(img.id)}
                          onToggleSelect={handleToggleSelect}
                          onLongPressSelect={handleLongPressSelect}
                          onOpenDetail={onOpenDetail}
                          onSetVolumeCover={onSetVolumeCover}
                          onSetSeriesCover={onSetSeriesCover}
                        />
                      );
                    })}
                  </div>
                );
              })}
            </div>
          </div>
        </SortableContext>

        <DragOverlay>
          {activeDragMeta ? (
            <div style={{ width: `${cardWidth}px` }}>
              <ImageCardVisual
                img={activeDragMeta.img}
                idx={activeDragMeta.idx}
                platform={platform}
                thumbHeight={thumbHeight}
                isVolCover={volumeCoverImageId === activeDragMeta.img.id}
                isSeriesCover={seriesCoverImageId === activeDragMeta.img.id}
                selectionMode={false}
                isSelected={false}
                isOverlay
                onSetVolumeCover={() => {}}
                onSetSeriesCover={() => {}}
              />
            </div>
          ) : null}
        </DragOverlay>
      </DndContext>
    </div>
  );
}
