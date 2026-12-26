import { useEffect, useRef } from "react";
import { buildMediaUrl, formatBytes } from "../media";
import type { ImageDto } from "../types";

interface DetailViewProps {
  images: ImageDto[];
  currentIndex: number;
  platform?: string;
  isFullscreen?: boolean;
  backLabel?: string;
  volumeCoverImageId: number | null;
  seriesCoverImageId: number | null;
  prevVolumeName?: string | null;
  onPrevVolume?: () => void;
  nextVolumeName?: string | null;
  onNextVolume?: () => void;
  onChangeIndex: (index: number) => void;
  onBack: () => void;
  onSetVolumeCover: (imageId: number | null) => void;
  onSetSeriesCover: (imageId: number | null) => void;
}

export function DetailView({
  images,
  currentIndex,
  platform,
  isFullscreen = false,
  backLabel = "← Volver",
  volumeCoverImageId,
  seriesCoverImageId,
  prevVolumeName = null,
  onPrevVolume,
  nextVolumeName = null,
  onNextVolume,
  onChangeIndex,
  onBack,
  onSetVolumeCover,
  onSetSeriesCover,
}: DetailViewProps) {
  const safeIndex = Math.max(0, Math.min(currentIndex, images.length - 1));
  const current = images[safeIndex];
  const prefetchRefs = useRef<HTMLImageElement[]>([]);
  const isFirstPage = safeIndex <= 0;
  const isLastPage = safeIndex >= images.length - 1;
  const canGoPrevVolume = isFirstPage && prevVolumeName !== null && Boolean(onPrevVolume);
  const canGoNextVolume = isLastPage && nextVolumeName !== null && Boolean(onNextVolume);

  const goPrev = () => {
    if (safeIndex > 0) {
      onChangeIndex(safeIndex - 1);
    } else if (canGoPrevVolume && onPrevVolume) {
      onPrevVolume();
    }
  };
  const goNext = () => {
    if (safeIndex < images.length - 1) {
      onChangeIndex(safeIndex + 1);
    } else if (canGoNextVolume && onNextVolume) {
      onNextVolume();
    }
  };

  // Keyboard navigation (arrows, Home, End). Escape is handled globally in App.tsx for priority.
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement) {
        return;
      }
      if (e.key === "ArrowLeft") {
        e.preventDefault();
        if (safeIndex > 0) {
          onChangeIndex(safeIndex - 1);
        } else if (canGoPrevVolume && onPrevVolume) {
          onPrevVolume();
        }
      } else if (e.key === "ArrowRight") {
        e.preventDefault();
        if (safeIndex < images.length - 1) {
          onChangeIndex(safeIndex + 1);
        } else if (canGoNextVolume && onNextVolume) {
          onNextVolume();
        }
      } else if (e.key === "Home") {
        e.preventDefault();
        onChangeIndex(0);
      } else if (e.key === "End") {
        e.preventDefault();
        onChangeIndex(images.length - 1);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    safeIndex,
    images.length,
    canGoPrevVolume,
    onPrevVolume,
    canGoNextVolume,
    onNextVolume,
    onChangeIndex,
  ]);

  // Prefetch n-1 and n+1, cancelling stale preloads when navigating rapidly.
  useEffect(() => {
    for (const stale of prefetchRefs.current) {
      stale.src = "";
    }
    prefetchRefs.current = [];

    const targets = [safeIndex - 1, safeIndex + 1].filter(
      (i) => i >= 0 && i < images.length
    );
    for (const idx of targets) {
      const preloader = new Image();
      preloader.decoding = "async";
      preloader.src = buildMediaUrl("img", images[idx].id, platform);
      prefetchRefs.current.push(preloader);
    }

    return () => {
      for (const stale of prefetchRefs.current) {
        stale.src = "";
      }
      prefetchRefs.current = [];
    };
  }, [safeIndex, images, platform]);

  if (!current) return null;

  const isVolCover = volumeCoverImageId === current.id;
  const isSeriesCover = seriesCoverImageId === current.id;

  return (
    <div className={`detail-view ${isFullscreen ? "is-fullscreen" : ""}`}>
      {!isFullscreen && (
        <div className="detail-toolbar">
          <div className="detail-info">
            <button className="btn btn-xs" onClick={onBack}>
              {backLabel}
            </button>
            <strong className="detail-name" title={current.fileName}>
              {current.fileName}
            </strong>
            <span className="detail-meta">
              {safeIndex + 1} / {images.length} ·{" "}
              {current.width && current.height
                ? `${current.width}×${current.height}`
                : "—"}{" "}
              · {formatBytes(current.sizeBytes)}
              {current.exifOrientation !== 1
                ? ` · EXIF ${current.exifOrientation}`
                : ""}
            </span>
          </div>

          <div className="detail-actions">
            <button
              className={`btn btn-xs ${isVolCover ? "btn-primary" : ""}`}
              onClick={() => onSetVolumeCover(isVolCover ? null : current.id)}
            >
              {isVolCover ? "★ Portada de carpeta (quitar)" : "Usar como portada de carpeta"}
            </button>
            <button
              className={`btn btn-xs ${isSeriesCover ? "btn-primary" : ""}`}
              onClick={() => onSetSeriesCover(isSeriesCover ? null : current.id)}
            >
              {isSeriesCover ? "★ Portada de serie (quitar)" : "Usar como portada de serie"}
            </button>
          </div>
        </div>
      )}

      <div className="detail-stage">
        {canGoPrevVolume ? (
          <button
            className="nav-chapter-btn nav-prev-chapter"
            onClick={onPrevVolume}
            aria-label={`Ir al capítulo anterior: ${prevVolumeName}`}
            title={`Ir a ${prevVolumeName} (←)`}
          >
            <span className="nav-next-chapter-label">← Capítulo anterior</span>
            <span className="nav-next-chapter-sub">{prevVolumeName}</span>
          </button>
        ) : (
          <button
            className="nav-arrow nav-arrow-left"
            onClick={goPrev}
            disabled={isFirstPage}
            aria-label="Imagen anterior"
            title="Anterior (←)"
          >
            ‹
          </button>
        )}

        <img
          key={current.id}
          className="detail-image"
          src={buildMediaUrl("img", current.id, platform)}
          alt={current.fileName}
          decoding="async"
        />

        {canGoNextVolume ? (
          <button
            className="nav-chapter-btn nav-next-chapter"
            onClick={onNextVolume}
            aria-label={`Ir al capítulo siguiente: ${nextVolumeName}`}
            title={`Ir a ${nextVolumeName} (→)`}
          >
            <span className="nav-next-chapter-label">Capítulo siguiente →</span>
            <span className="nav-next-chapter-sub">{nextVolumeName}</span>
          </button>
        ) : (
          <button
            className="nav-arrow nav-arrow-right"
            onClick={goNext}
            disabled={isLastPage}
            aria-label="Imagen siguiente"
            title="Siguiente (→)"
          >
            ›
          </button>
        )}
      </div>
    </div>
  );
}
