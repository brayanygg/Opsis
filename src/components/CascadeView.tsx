import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { invoke } from "@tauri-apps/api/core";
import { buildMediaUrl } from "../media";
import type { ImageDto } from "../types";

interface CascadeViewProps {
  images: ImageDto[];
  platform?: string;
  isFullscreen?: boolean;
  onOpenDetail: (index: number) => void;
}

const DEFAULT_ASPECT = 1.4; // height / width fallback when dimensions are missing
const ITEM_GAP = 10;
const MAX_READ_WIDTH = 1040;

interface CascadeItemProps {
  img: ImageDto;
  index: number;
  width: number;
  height: number;
  platform?: string;
  useDisplayRes: boolean;
  onOpenDetail: (index: number) => void;
}

function CascadeItem({
  img,
  index,
  width,
  height,
  platform,
  useDisplayRes,
  onOpenDetail,
}: CascadeItemProps) {
  const [fullLoaded, setFullLoaded] = useState(false);

  useEffect(() => {
    setFullLoaded(false);
  }, [img.id, useDisplayRes]);

  const targetSrc = useDisplayRes
    ? buildMediaUrl("thumb", img.id, platform, "display")
    : buildMediaUrl("img", img.id, platform);

  return (
    <div
      className="cascade-item"
      style={{ width: `${width}px`, height: `${height}px` }}
      onDoubleClick={() => onOpenDetail(index)}
      title={`${img.fileName} — doble clic para vista detallada`}
    >
      {/* Progressive placeholder: lightweight EXIF-oriented JPEG thumbnail */}
      {!fullLoaded && (
        <img
          className="cascade-img cascade-placeholder"
          src={buildMediaUrl("thumb", img.id, platform)}
          alt=""
          aria-hidden="true"
          decoding="async"
        />
      )}
      {/* Primary reading image (1600px optimized JPEG or original full-res) */}
      <img
        className={`cascade-img cascade-full ${fullLoaded ? "is-loaded" : ""}`}
        src={targetSrc}
        alt={img.fileName}
        decoding="async"
        onLoad={() => setFullLoaded(true)}
      />
      <span className="cascade-index">
        {index + 1} · {img.fileName}
      </span>
    </div>
  );
}

export function CascadeView({
  images,
  platform,
  isFullscreen = false,
  onOpenDetail,
}: CascadeViewProps) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const [containerWidth, setContainerWidth] = useState(900);
  const [useDisplayRes, setUseDisplayRes] = useState(true);
  const prevRenderWidthRef = useRef<number>(900);

  const renderWidth = useMemo(
    () => Math.max(240, Math.min(containerWidth - 32, MAX_READ_WIDTH)),
    [containerWidth]
  );

  const estimateItemHeight = useCallback(
    (idx: number, targetWidth: number) => {
      const img = images[idx];
      if (!img || !img.width || !img.height || img.width <= 0) {
        return Math.round(targetWidth * DEFAULT_ASPECT) + ITEM_GAP;
      }
      return Math.round((img.height / img.width) * targetWidth) + ITEM_GAP;
    },
    [images]
  );

  const virtualizer = useVirtualizer({
    count: images.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: (idx) => estimateItemHeight(idx, renderWidth),
    overscan: 2,
  });

  // Scroll anchoring when window/container resizes so the reading position never jumps.
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;

    const observer = new ResizeObserver((entries) => {
      for (const entry of entries) {
        const nextWidth = Math.floor(entry.contentRect.width);
        if (nextWidth <= 0) continue;

        const nextRenderWidth = Math.max(240, Math.min(nextWidth - 32, MAX_READ_WIDTH));
        const prevRenderWidth = prevRenderWidthRef.current;

        if (nextRenderWidth !== prevRenderWidth && images.length > 0) {
          const items = virtualizer.getVirtualItems();
          const currentTop = el.scrollTop;
          const anchor =
            items.find((item) => item.end > currentTop) ?? items[0] ?? null;

          let anchorIdx = 0;
          let anchorFrac = 0;
          if (anchor && anchor.size > 0) {
            anchorIdx = anchor.index;
            anchorFrac = Math.max(0, (currentTop - anchor.start) / anchor.size);
          }

          prevRenderWidthRef.current = nextRenderWidth;
          setContainerWidth(nextWidth);

          requestAnimationFrame(() => {
            virtualizer.measure();
            const estHeight = estimateItemHeight(anchorIdx, nextRenderWidth);
            let newOffset = 0;
            for (let i = 0; i < anchorIdx; i++) {
              newOffset += estimateItemHeight(i, nextRenderWidth);
            }
            newOffset += Math.round(anchorFrac * estHeight);
            if (scrollRef.current) {
              scrollRef.current.scrollTop = newOffset;
            }
          });
        } else {
          setContainerWidth(nextWidth);
        }
      }
    });

    observer.observe(el);
    return () => observer.disconnect();
  }, [images.length, virtualizer, estimateItemHeight]);

  // Reset scroll to the first image whenever the image list changes.
  useEffect(() => {
    if (scrollRef.current) {
      scrollRef.current.scrollTop = 0;
    }
    virtualizer.measure();
  }, [images, virtualizer]);

  const virtualItems = virtualizer.getVirtualItems();
  const currentVisibleIndex =
    virtualItems.length > 0 ? virtualItems[0].index + 1 : 0;

  // Prefetch thumbnails for nearby upcoming items during scroll.
  useEffect(() => {
    if (virtualItems.length === 0 || images.length === 0) return;
    const start = virtualItems[0].index;
    const end = Math.min(images.length, virtualItems[virtualItems.length - 1].index + 5);
    const ids = images.slice(start, end).map((i) => i.id);
    if (ids.length > 0) {
      invoke("prefetch_thumbnails", { imageIds: ids }).catch(() => {});
    }
  }, [virtualItems, images]);

  return (
    <div className="cascade-wrapper">
      <div ref={scrollRef} className="view-scroll cascade-scroll">
        <div
          className="virtual-canvas cascade-canvas"
          style={{ height: `${virtualizer.getTotalSize()}px` }}
        >
          {virtualItems.map((vItem) => {
            const img = images[vItem.index];
            const itemHeight = Math.max(40, vItem.size - ITEM_GAP);
            return (
              <div
                key={img.id}
                className="cascade-row"
                style={{
                  transform: `translateY(${vItem.start}px)`,
                  height: `${vItem.size}px`,
                }}
              >
                <CascadeItem
                  img={img}
                  index={vItem.index}
                  width={renderWidth}
                  height={itemHeight}
                  platform={platform}
                  useDisplayRes={useDisplayRes}
                  onOpenDetail={onOpenDetail}
                />
              </div>
            );
          })}
        </div>
      </div>

      {images.length > 0 && !isFullscreen && (
        <div className="cascade-hud">
          <span>
            {currentVisibleIndex} / {images.length}
          </span>
          <button
            className="btn btn-xs"
            title="Alterna entre resolución intermedia de 1600px (menor RAM en WebKitGTK) y archivo original"
            onClick={() => setUseDisplayRes((prev) => !prev)}
          >
            {useDisplayRes ? "1600px (Fluido)" : "Original"}
          </button>
          <button
            className="btn btn-xs"
            onClick={() => {
              if (scrollRef.current) scrollRef.current.scrollTop = 0;
            }}
          >
            ↑ Inicio
          </button>
        </div>
      )}
    </div>
  );
}
