import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { MouseEvent as ReactMouseEvent } from "react";
import type { MediaItem } from "../types/camera";

const MIN_CARD_WIDTH = 168;
const GRID_GAP = 12;
const CARD_CHROME_X = 14; // 6px padding * 2 + 1px border * 2
const CARD_CHROME_Y = 58; // 6px padding * 2 + 1px border * 2 + ~44px meta block
const OVERSCAN_ROWS = 3;
const LOAD_MORE_THRESHOLD_ROWS = 4;

interface MediaGridCardProps {
  item: MediaItem;
  isSelected: boolean;
  isMultiSelected: boolean;
  showMultiBadge: boolean;
  onSelect: (id: string, event: ReactMouseEvent<HTMLButtonElement>) => void;
  onOpenLightbox: (id: string) => void;
}

const MediaGridCard = memo(function MediaGridCard({
  item,
  isSelected,
  isMultiSelected,
  showMultiBadge,
  onSelect,
  onOpenLightbox,
}: MediaGridCardProps) {
  return (
    <button
      type="button"
      className={`media-card ${
        isSelected || isMultiSelected ? "media-card--selected" : ""
      } ${isMultiSelected && showMultiBadge ? "media-card--multi" : ""} ${
        item.rejected ? "media-card--rejected" : ""
      }`}
      onClick={(e) => onSelect(item.id, e)}
      onDoubleClick={() => onOpenLightbox(item.id)}
      title="Click to select · Ctrl+Click or Shift+Click to multi-select · Double-click to enlarge"
    >
      <div className={`media-thumb media-thumb--${item.tone}`}>
        {item.previewUrl && (
          <img
            src={item.previewUrl}
            alt={item.filename}
            className="media-thumb-img"
            loading="lazy"
            decoding="async"
          />
        )}
        {showMultiBadge && isMultiSelected && (
          <span className="media-select-check" aria-hidden="true">
            ✓
          </span>
        )}
        <span className="media-format-badge mono">{item.format}</span>
        {item.flagged && <span className="media-flag-badge">Picked</span>}
        {item.rejected && <span className="media-reject-badge">Rejected</span>}
        {item.rating > 0 && (
          <span
            className="media-card-stars"
            aria-label={`${item.rating} stars`}
          >
            {"★".repeat(item.rating)}
          </span>
        )}
      </div>
      <div className="media-card-meta">
        <span className="media-filename mono">{item.filename}</span>
        <span className="media-sub mono">
          {item.shutterSpeed} · {item.aperture} · {item.capturedDate}
        </span>
      </div>
    </button>
  );
});

interface VirtualizedMediaGridProps {
  items: MediaItem[];
  activeId: string | null;
  selectedIds?: ReadonlySet<string>;
  totalCount: number;
  loadedCount: number;
  hasMore: boolean;
  isLoadingMore: boolean;
  resetScrollKey: string;
  onSelect: (id: string, event: ReactMouseEvent<HTMLButtonElement>) => void;
  onOpenLightbox: (id: string) => void;
  onLoadMore: () => void;
}

export function VirtualizedMediaGrid({
  items,
  activeId,
  selectedIds,
  totalCount,
  loadedCount,
  hasMore,
  isLoadingMore,
  resetScrollKey,
  onSelect,
  onOpenLightbox,
  onLoadMore,
}: VirtualizedMediaGridProps) {
  const scrollContainerRef = useRef<HTMLDivElement | null>(null);
  const rafRef = useRef<number | null>(null);

  const [viewport, setViewport] = useState({ width: 720, height: 600 });
  const [scrollTop, setScrollTop] = useState(0);

  // Measure the scroll viewport with ResizeObserver for responsive column counts.
  useEffect(() => {
    const el = scrollContainerRef.current;
    if (!el) return;

    const updateSize = () => {
      const nextWidth = Math.max(168, el.clientWidth);
      const nextHeight = Math.max(240, el.clientHeight);
      setViewport((prev) =>
        prev.width === nextWidth && prev.height === nextHeight
          ? prev
          : { width: nextWidth, height: nextHeight }
      );
    };

    updateSize();

    if (typeof ResizeObserver === "undefined") {
      window.addEventListener("resize", updateSize);
      return () => window.removeEventListener("resize", updateSize);
    }

    const observer = new ResizeObserver(updateSize);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  // Reset scroll position when folder, search, format, or sort order changes.
  useEffect(() => {
    const el = scrollContainerRef.current;
    if (el) {
      el.scrollTop = 0;
    }
    setScrollTop(0);
  }, [resetScrollKey]);

  useEffect(() => {
    return () => {
      if (rafRef.current !== null) {
        window.cancelAnimationFrame(rafRef.current);
      }
    };
  }, []);

  const handleScroll = useCallback(() => {
    const el = scrollContainerRef.current;
    if (!el) return;
    if (rafRef.current !== null) return;
    rafRef.current = window.requestAnimationFrame(() => {
      rafRef.current = null;
      const current = scrollContainerRef.current;
      if (current) {
        setScrollTop(current.scrollTop);
      }
    });
  }, []);

  const layout = useMemo(() => {
    const usableWidth = Math.max(MIN_CARD_WIDTH, viewport.width);
    const columnCount = Math.max(
      1,
      Math.floor((usableWidth + GRID_GAP) / (MIN_CARD_WIDTH + GRID_GAP))
    );
    const cardWidth = (usableWidth - GRID_GAP * (columnCount - 1)) / columnCount;
    const thumbWidth = Math.max(60, cardWidth - CARD_CHROME_X);
    const thumbHeight = thumbWidth * (2 / 3);
    const cardHeight = Math.ceil(thumbHeight + CARD_CHROME_Y);
    const rowStride = cardHeight + GRID_GAP;
    const rowCount = Math.ceil(items.length / columnCount);
    const totalHeight = rowCount > 0 ? rowCount * rowStride - GRID_GAP : 0;

    return {
      columnCount,
      cardHeight,
      rowStride,
      rowCount,
      totalHeight,
    };
  }, [viewport.width, items.length]);

  const { startRow, endRow } = useMemo(() => {
    if (layout.rowCount === 0) {
      return { startRow: 0, endRow: -1 };
    }
    const visibleStart = Math.floor(scrollTop / layout.rowStride);
    const visibleEnd = Math.ceil(
      (scrollTop + viewport.height) / layout.rowStride
    );
    return {
      startRow: Math.max(0, visibleStart - OVERSCAN_ROWS),
      endRow: Math.min(layout.rowCount - 1, visibleEnd + OVERSCAN_ROWS),
    };
  }, [layout.rowCount, layout.rowStride, scrollTop, viewport.height]);

  // Trigger incremental loading when approaching the bottom of the virtualized grid.
  useEffect(() => {
    if (!hasMore || isLoadingMore) return;
    const thresholdPx = layout.rowStride * LOAD_MORE_THRESHOLD_ROWS;
    const distanceFromBottom =
      layout.totalHeight - (scrollTop + viewport.height);
    if (distanceFromBottom <= thresholdPx) {
      onLoadMore();
    }
  }, [
    hasMore,
    isLoadingMore,
    layout.rowStride,
    layout.totalHeight,
    scrollTop,
    viewport.height,
    onLoadMore,
  ]);

  const visibleRows = useMemo(() => {
    const rows: { rowIndex: number; items: MediaItem[] }[] = [];
    for (let rowIndex = startRow; rowIndex <= endRow; rowIndex++) {
      const sliceStart = rowIndex * layout.columnCount;
      const rowItems = items.slice(sliceStart, sliceStart + layout.columnCount);
      if (rowItems.length > 0) {
        rows.push({ rowIndex, items: rowItems });
      }
    }
    return rows;
  }, [items, startRow, endRow, layout.columnCount]);

  return (
    <div
      ref={scrollContainerRef}
      className="media-grid-scroll"
      onScroll={handleScroll}
    >
      <div
        className="media-grid-spacer"
        style={{ height: `${layout.totalHeight}px` }}
      >
        {visibleRows.map(({ rowIndex, items: rowItems }) => (
          <div
            key={rowIndex}
            className="media-grid-row"
            style={{
              height: `${layout.cardHeight}px`,
              gridTemplateColumns: `repeat(${layout.columnCount}, minmax(0, 1fr))`,
              gap: `${GRID_GAP}px`,
              transform: `translate3d(0, ${rowIndex * layout.rowStride}px, 0)`,
            }}
          >
            {rowItems.map((item) => (
              <MediaGridCard
                key={item.id}
                item={item}
                isSelected={activeId === item.id}
                isMultiSelected={Boolean(selectedIds?.has(item.id))}
                showMultiBadge={Boolean(selectedIds && selectedIds.size > 1)}
                onSelect={onSelect}
                onOpenLightbox={onOpenLightbox}
              />
            ))}
          </div>
        ))}
      </div>

      {(hasMore || isLoadingMore || totalCount > loadedCount) && (
        <div className="media-grid-footer">
          <span className="media-grid-footer-status mono">
            {isLoadingMore
              ? `Loading more photos… (${loadedCount.toLocaleString()} of ${totalCount.toLocaleString()})`
              : `Loaded ${loadedCount.toLocaleString()} of ${totalCount.toLocaleString()} photos`}
          </span>
          {hasMore && !isLoadingMore && (
            <button
              type="button"
              className="btn btn--secondary btn--xs"
              onClick={onLoadMore}
            >
              Load More
            </button>
          )}
        </div>
      )}
    </div>
  );
}
