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
import { buildMediaUrl } from "../media";
import type { LibraryItemDto, VolumeDto } from "../types";

interface SeriesViewProps {
  series: LibraryItemDto;
  volumes: VolumeDto[];
  platform?: string;
  onOpenVolume: (volumeId: number) => void;
  onSplitVolume: (volumeId: number) => void;
  onSetSeriesCover: (imageId: number | null) => void;
  onRenameSeries: (series: LibraryItemDto) => void;
  onRenameVolume: (volume: VolumeDto) => void;
  onReorderVolumes: (orderedVolumes: VolumeDto[]) => void;
}

const MIN_CARD_WIDTH = 180;
const GAP = 16;
const CARD_BODY_HEIGHT = 60;
const ROW_PADDING = 16;

function ChapterCardVisual({
  volume,
  platform,
  thumbHeight,
  seriesCoverImageId,
  canSplit,
  isOverlay = false,
  onOpenVolume,
  onSplitVolume,
  onSetSeriesCover,
  onRenameVolume,
}: {
  volume: VolumeDto;
  platform?: string;
  thumbHeight: number;
  seriesCoverImageId: number | null;
  canSplit: boolean;
  isOverlay?: boolean;
  onOpenVolume: (volumeId: number) => void;
  onSplitVolume: (volumeId: number) => void;
  onSetSeriesCover: (imageId: number | null) => void;
  onRenameVolume: (volume: VolumeDto) => void;
}) {
  const [imgFailed, setImgFailed] = useState(false);

  useEffect(() => {
    setImgFailed(false);
  }, [volume.effectiveCoverImageId]);

  const coverId = volume.effectiveCoverImageId;
  const isSeriesCover = coverId !== null && seriesCoverImageId === coverId;

  return (
    <article
      className={`collection-card ${isOverlay ? "is-drag-overlay" : ""}`}
      onClick={() => {
        if (!isOverlay) onOpenVolume(volume.id);
      }}
      role="button"
      tabIndex={isOverlay ? -1 : 0}
      onKeyDown={(e) => {
        if (isOverlay) return;
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          onOpenVolume(volume.id);
        }
      }}
    >
      <div className="collection-cover" style={{ height: `${thumbHeight}px` }}>
        {coverId && !imgFailed ? (
          <img
            src={buildMediaUrl("thumb", coverId, platform)}
            alt={volume.folderName}
            loading="lazy"
            decoding="async"
            draggable={false}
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

        {!isOverlay && (
          <div
            className="card-hover-actions"
            onClick={(e) => e.stopPropagation()}
            onPointerDown={(e) => e.stopPropagation()}
          >
            <button
              className="cover-btn"
              onClick={() => onOpenVolume(volume.id)}
              title="Abrir capítulo en modo Detallada"
            >
              Abrir
            </button>
            <button
              className="cover-btn"
              onClick={() => onRenameVolume(volume)}
              title="Renombrar capítulo (solo en Opsis)"
              aria-label={`Renombrar ${volume.folderName}`}
            >
              ✎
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
        )}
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

function SortableChapterCard({
  volume,
  ...rest
}: {
  volume: VolumeDto;
  platform?: string;
  thumbHeight: number;
  seriesCoverImageId: number | null;
  canSplit: boolean;
  onOpenVolume: (volumeId: number) => void;
  onSplitVolume: (volumeId: number) => void;
  onSetSeriesCover: (imageId: number | null) => void;
  onRenameVolume: (volume: VolumeDto) => void;
}) {
  const { attributes, listeners, setNodeRef, transform, transition, isDragging } =
    useSortable({ id: volume.id });

  const style: React.CSSProperties = {
    transform: CSS.Transform.toString(transform),
    transition,
    opacity: isDragging ? 0.35 : 1,
    touchAction: "none",
  };

  return (
    <div ref={setNodeRef} style={style} {...attributes} {...listeners}>
      <ChapterCardVisual volume={volume} {...rest} />
    </div>
  );
}

export function SeriesView({
  series,
  volumes,
  platform,
  onOpenVolume,
  onSplitVolume,
  onSetSeriesCover,
  onRenameSeries,
  onRenameVolume,
  onReorderVolumes,
}: SeriesViewProps) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const [containerWidth, setContainerWidth] = useState(1000);
  const [activeDragId, setActiveDragId] = useState<number | null>(null);

  const sensors = useSensors(
    useSensor(PointerSensor, {
      activationConstraint: { distance: 8 },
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

  const sortableIds = useMemo(() => volumes.map((v) => v.id), [volumes]);

  const activeDragVolume = useMemo(
    () =>
      activeDragId !== null
        ? volumes.find((v) => v.id === activeDragId) ?? null
        : null,
    [activeDragId, volumes]
  );

  const handleDragStart = (event: DragStartEvent) => {
    setActiveDragId(Number(event.active.id));
  };

  const handleDragEnd = (event: DragEndEvent) => {
    const { active, over } = event;
    setActiveDragId(null);
    if (!over || active.id === over.id) return;

    const oldIndex = volumes.findIndex((v) => v.id === Number(active.id));
    const newIndex = volumes.findIndex((v) => v.id === Number(over.id));
    if (oldIndex === -1 || newIndex === -1 || oldIndex === newIndex) return;

    const reordered = arrayMove(volumes, oldIndex, newIndex).map((v, idx) => ({
      ...v,
      orderIndex: idx,
    }));
    onReorderVolumes(reordered);
  };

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
          <button
            className="btn btn-xs"
            onClick={() => onRenameSeries(series)}
            title="Renombrar serie (solo en Opsis)"
          >
            ✎ Renombrar
          </button>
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
        <DndContext
          sensors={sensors}
          collisionDetection={closestCenter}
          onDragStart={handleDragStart}
          onDragEnd={handleDragEnd}
          onDragCancel={() => setActiveDragId(null)}
        >
          <SortableContext items={sortableIds} strategy={rectSortingStrategy}>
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
                          <SortableChapterCard
                            key={vol.id}
                            volume={vol}
                            platform={platform}
                            thumbHeight={thumbHeight}
                            seriesCoverImageId={series.coverImageId}
                            canSplit={volumes.length > 1}
                            onOpenVolume={onOpenVolume}
                            onSplitVolume={onSplitVolume}
                            onSetSeriesCover={onSetSeriesCover}
                            onRenameVolume={onRenameVolume}
                          />
                        ))}
                      </div>
                    );
                  })}
                </div>
              ) : (
                <div className="collection-grid">
                  {volumes.map((vol) => (
                    <SortableChapterCard
                      key={vol.id}
                      volume={vol}
                      platform={platform}
                      thumbHeight={220}
                      seriesCoverImageId={series.coverImageId}
                      canSplit={volumes.length > 1}
                      onOpenVolume={onOpenVolume}
                      onSplitVolume={onSplitVolume}
                      onSetSeriesCover={onSetSeriesCover}
                      onRenameVolume={onRenameVolume}
                    />
                  ))}
                </div>
              )}
            </div>
          </SortableContext>

          <DragOverlay>
            {activeDragVolume ? (
              <div style={{ width: useVirtual ? `${cardWidth}px` : "210px" }}>
                <ChapterCardVisual
                  volume={activeDragVolume}
                  platform={platform}
                  thumbHeight={useVirtual ? thumbHeight : 220}
                  seriesCoverImageId={series.coverImageId}
                  canSplit={false}
                  isOverlay
                  onOpenVolume={() => {}}
                  onSplitVolume={() => {}}
                  onSetSeriesCover={() => {}}
                  onRenameVolume={() => {}}
                />
              </div>
            ) : null}
          </DragOverlay>
        </DndContext>
      )}
    </div>
  );
}
