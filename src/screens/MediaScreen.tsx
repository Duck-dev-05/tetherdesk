import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { MouseEvent as ReactMouseEvent } from "react";
import type {
  MediaCatalogSummary,
  MediaItem,
  NavDestination,
} from "../types/camera";
import { isRawMediaFormat } from "../services/cameraSelection";
import { pickFolder } from "../services/cameraService";
import { VirtualizedMediaGrid } from "../components/VirtualizedMediaGrid";
import {
  CollapsibleSection,
  ConfirmDialog,
  Dialog,
  EmptyState,
} from "../components/WorkstationUI";
import {
  ArrowRightIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  DownloadIcon,
  FlagIcon,
  FolderIcon,
  ImageIcon,
  MaximizeIcon,
  PanelRightIcon,
  RefreshIcon,
  SearchIcon,
  TrashIcon,
} from "../components/Icons";

interface MediaScreenProps {
  items: MediaItem[];
  totalCount?: number;
  summary?: MediaCatalogSummary | null;
  hasMore?: boolean;
  isRefreshing?: boolean;
  isLoadingMore?: boolean;
  onLoadMore?: () => void;
  onToggleFlag: (id: string) => void;
  onToggleReject: (id: string) => void;
  onSetRating: (id: string, rating: number) => void;
  onSetFlagBatch: (ids: string[], flagged: boolean) => void;
  onSetRejectBatch: (ids: string[], rejected: boolean) => void;
  onSetRatingBatch: (ids: string[], rating: number) => void;
  onDeleteItem: (id: string, deleteFromDisk?: boolean) => void;
  onDeleteBatch: (ids: string[], deleteFromDisk?: boolean) => Promise<void>;
  onMoveToFolder: (filePaths: string[], folderName: string) => Promise<void>;
  onOpenInExplorer: (filePath: string) => void;
  onExportPhotos: (
    filePaths: string[],
    destinationDir?: string,
    criteria?: string
  ) => Promise<void>;
  onRefreshLibrary: () => void;
  onNavigate: (destination: NavDestination) => void;
}

type FormatFilter = "ALL" | "RAW" | "JPEG";
type SortOrder = "newest" | "oldest" | "name" | "rating";
type ExportCriteria = "picked_or_4plus" | "picked" | "four_plus";

function parseSizeMb(sizeStr: string): number {
  const num = parseFloat(sizeStr);
  return Number.isNaN(num) ? 0 : num;
}

export function MediaScreen({
  items,
  totalCount,
  summary = null,
  hasMore = false,
  isRefreshing = false,
  isLoadingMore = false,
  onLoadMore,
  onToggleFlag,
  onToggleReject,
  onSetRating,
  onSetFlagBatch,
  onSetRejectBatch,
  onSetRatingBatch,
  onDeleteItem,
  onDeleteBatch,
  onMoveToFolder,
  onOpenInExplorer,
  onExportPhotos,
  onRefreshLibrary,
  onNavigate,
}: MediaScreenProps) {
  const [activeFolder, setActiveFolder] = useState<string>("all");
  const [search, setSearch] = useState("");
  const [formatFilter, setFormatFilter] = useState<FormatFilter>("ALL");
  const [sortOrder, setSortOrder] = useState<SortOrder>("newest");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => new Set());
  const anchorIdRef = useRef<string | null>(null);
  const [lightboxId, setLightboxId] = useState<string | null>(null);
  const [pendingDelete, setPendingDelete] = useState<{
    item: MediaItem;
    deleteFromDisk: boolean;
  } | null>(null);
  const [pendingBatchDelete, setPendingBatchDelete] = useState<boolean>(false);
  const [moveFolderOpen, setMoveFolderOpen] = useState<boolean>(false);
  const [moveFolderDraft, setMoveFolderDraft] = useState<string>("");
  const [moveFolderError, setMoveFolderError] = useState<string | null>(null);
  const [isMovingBatch, setIsMovingBatch] = useState<boolean>(false);
  const [exportOpen, setExportOpen] = useState(false);
  const [exportCriteria, setExportCriteria] =
    useState<ExportCriteria>("picked_or_4plus");
  const [exportDestDir, setExportDestDir] = useState("");
  const [isExporting, setIsExporting] = useState(false);
  const [inspectorOpen, setInspectorOpen] = useState(true);

  const exportableRealItems = useMemo(
    () => items.filter((i) => Boolean(i.filePath) && !i.isSimulated),
    [items]
  );

  const exportCandidates = useMemo(() => {
    return exportableRealItems.filter((item) => {
      if (exportCriteria === "picked") return item.flagged;
      if (exportCriteria === "four_plus") return item.rating >= 4;
      return item.flagged || item.rating >= 4;
    });
  }, [exportableRealItems, exportCriteria]);

  const exportCandidatesCount = useMemo(() => {
    const loadedCount = exportCandidates.length;
    if (!hasMore || !summary) {
      return loadedCount;
    }
    const catalogCount =
      exportCriteria === "picked"
        ? summary.pickedCount
        : exportCriteria === "four_plus"
          ? summary.fourPlusCount
          : summary.pickedOrFourPlusCount;
    return Math.max(catalogCount, loadedCount);
  }, [exportCandidates.length, hasMore, summary, exportCriteria]);

  const pickedOrHighRatedCount = useMemo(() => {
    const loadedCount = exportableRealItems.filter(
      (item) => item.flagged || item.rating >= 4
    ).length;
    if (!hasMore || !summary) {
      return loadedCount;
    }
    return Math.max(summary.pickedOrFourPlusCount, loadedCount);
  }, [exportableRealItems, hasMore, summary]);

  async function handleConfirmExport() {
    const paths = exportCandidates
      .map((i) => i.filePath)
      .filter((p): p is string => Boolean(p));
    if (exportCandidatesCount === 0 && paths.length === 0) return;
    setIsExporting(true);
    try {
      await onExportPhotos(
        paths,
        exportDestDir.trim() || undefined,
        exportCriteria
      );
      setExportOpen(false);
    } finally {
      setIsExporting(false);
    }
  }

  const effectiveTotalCount = Math.max(
    summary?.totalCount ?? 0,
    totalCount ?? items.length,
    items.length
  );

  // When a filter, search query, or non-default sort is active on a paginated
  // 120+ photo library, automatically load remaining cached pages so filtering
  // and sorting cover 100% of photos on disk.
  const hasActiveFilterOrSort =
    activeFolder !== "all" ||
    formatFilter !== "ALL" ||
    search.trim().length > 0 ||
    sortOrder !== "newest";

  useEffect(() => {
    if (hasActiveFilterOrSort && hasMore && !isLoadingMore && !isRefreshing) {
      onLoadMore?.();
    }
  }, [hasActiveFilterOrSort, hasMore, isLoadingMore, isRefreshing, onLoadMore]);

  const handleOpenLightbox = useCallback((id: string) => {
    setLightboxId(id);
  }, []);

  const handleLoadMore = useCallback(() => {
    onLoadMore?.();
  }, [onLoadMore]);

  const folders = useMemo(() => {
    const loadedPicked = items.filter((i) => i.flagged).length;
    const loadedRejected = items.filter((i) => Boolean(i.rejected)).length;
    const pickedCount =
      hasMore && summary
        ? Math.max(summary.pickedCount, loadedPicked)
        : loadedPicked;
    const rejectedCount =
      hasMore && summary
        ? Math.max(summary.rejectedCount, loadedRejected)
        : loadedRejected;

    const folderNamesSet = new Set<string>(items.map((i) => i.folder));
    if (summary?.folderCounts) {
      for (const name of Object.keys(summary.folderCounts)) {
        folderNamesSet.add(name);
      }
    }
    const customNames = Array.from(folderNamesSet).sort();

    return [
      { id: "all", label: "All Photos", count: effectiveTotalCount },
      {
        id: "picked",
        label: "Picked",
        count: pickedCount,
      },
      {
        id: "rejected",
        label: "Rejected",
        count: rejectedCount,
      },
      ...customNames.map((name) => {
        const loadedInFolder = items.filter((i) => i.folder === name).length;
        const count =
          hasMore && summary?.folderCounts?.[name] !== undefined
            ? Math.max(summary.folderCounts[name], loadedInFolder)
            : loadedInFolder;
        return {
          id: `folder:${name}`,
          label: name,
          count,
        };
      }),
    ];
  }, [items, effectiveTotalCount, hasMore, summary]);

  const filtered = useMemo(() => {
    const base = items.filter((item) => {
      if (activeFolder === "picked" && !item.flagged) return false;
      if (activeFolder === "rejected" && !item.rejected) return false;
      if (
        activeFolder.startsWith("folder:") &&
        item.folder !== activeFolder.slice("folder:".length)
      ) {
        return false;
      }
      if (formatFilter === "RAW" && !isRawMediaFormat(item.format)) return false;
      if (formatFilter === "JPEG" && item.format !== "JPEG") return false;
      if (
        search.trim() &&
        !item.filename.toLowerCase().includes(search.trim().toLowerCase())
      ) {
        return false;
      }
      return true;
    });

    const sorted = [...base];
    switch (sortOrder) {
      case "name":
        sorted.sort((a, b) => a.filename.localeCompare(b.filename));
        break;
      case "rating":
        sorted.sort((a, b) => b.rating - a.rating);
        break;
      case "oldest":
        sorted.reverse();
        break;
      case "newest":
      default:
        break;
    }
    return sorted;
  }, [items, activeFolder, formatFilter, search, sortOrder]);

  const activeItem =
    filtered.find((item) => item.id === selectedId) ?? filtered[0] ?? null;

  const filteredIdSet = useMemo(
    () => new Set(filtered.map((item) => item.id)),
    [filtered]
  );

  // Keep multi-selection scoped to currently visible filtered items
  const activeSelectedIds = useMemo(() => {
    const next = new Set<string>();
    for (const id of selectedIds) {
      if (filteredIdSet.has(id)) {
        next.add(id);
      }
    }
    return next;
  }, [selectedIds, filteredIdSet]);

  const multiSelectedItems = useMemo(
    () => filtered.filter((item) => activeSelectedIds.has(item.id)),
    [filtered, activeSelectedIds]
  );

  const isMultiSelectActive = multiSelectedItems.length > 1;

  const handleSelectCard = useCallback(
    (id: string, event: ReactMouseEvent<HTMLButtonElement>) => {
      const isCtrl = event.ctrlKey || event.metaKey;
      const isShift = event.shiftKey;

      if (isShift) {
        const anchor = anchorIdRef.current ?? activeItem?.id ?? id;
        const startIdx = filtered.findIndex((item) => item.id === anchor);
        const endIdx = filtered.findIndex((item) => item.id === id);
        if (startIdx >= 0 && endIdx >= 0) {
          const [lo, hi] =
            startIdx <= endIdx ? [startIdx, endIdx] : [endIdx, startIdx];
          const range = new Set<string>(isCtrl ? activeSelectedIds : []);
          for (let i = lo; i <= hi; i++) {
            range.add(filtered[i].id);
          }
          setSelectedIds(range);
          setSelectedId(id);
          return;
        }
      }

      if (isCtrl) {
        setSelectedIds((prev) => {
          const next = new Set(prev);
          if (next.size === 0 && activeItem && activeItem.id !== id) {
            next.add(activeItem.id);
          }
          if (next.has(id)) {
            next.delete(id);
          } else {
            next.add(id);
          }
          return next;
        });
        anchorIdRef.current = id;
        setSelectedId(id);
        return;
      }

      // Plain click: single selection
      anchorIdRef.current = id;
      setSelectedIds(new Set([id]));
      setSelectedId(id);
    },
    [filtered, activeItem, activeSelectedIds]
  );

  // Keyboard shortcuts for multi-selection (Ctrl+A select all filtered, Esc clear multi-selection)
  useEffect(() => {
    if (lightboxId !== null) return;
    function onKeyDown(e: KeyboardEvent) {
      const target = e.target as HTMLElement | null;
      if (
        target instanceof HTMLInputElement ||
        target instanceof HTMLSelectElement ||
        target instanceof HTMLTextAreaElement ||
        target?.isContentEditable
      ) {
        return;
      }
      if ((e.ctrlKey || e.metaKey) && (e.key === "a" || e.key === "A")) {
        if (filtered.length > 0) {
          e.preventDefault();
          setSelectedIds(new Set(filtered.map((item) => item.id)));
        }
      } else if (e.key === "Escape" && activeSelectedIds.size > 1) {
        setSelectedIds(activeItem ? new Set([activeItem.id]) : new Set());
      }
    }
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [lightboxId, filtered, activeSelectedIds.size, activeItem]);

  async function handleConfirmMoveFolder() {
    const trimmed = moveFolderDraft.trim();
    if (!trimmed) {
      setMoveFolderError("Please enter a session folder name.");
      return;
    }
    const paths = multiSelectedItems
      .map((item) => item.filePath)
      .filter((p): p is string => Boolean(p));
    if (paths.length === 0) {
      setMoveFolderError("None of the selected photos are local files on disk.");
      return;
    }
    setIsMovingBatch(true);
    setMoveFolderError(null);
    try {
      await onMoveToFolder(paths, trimmed);
      setMoveFolderOpen(false);
      setMoveFolderDraft("");
      setSelectedIds(new Set());
    } catch (err) {
      setMoveFolderError(err instanceof Error ? err.message : String(err));
    } finally {
      setIsMovingBatch(false);
    }
  }

  const lightboxIndex = lightboxId
    ? filtered.findIndex((item) => item.id === lightboxId)
    : -1;
  const lightboxItem = lightboxIndex >= 0 ? filtered[lightboxIndex] : null;

  useEffect(() => {
    if (!lightboxItem) return;
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === "ArrowLeft" && lightboxIndex > 0) {
        setLightboxId(filtered[lightboxIndex - 1].id);
      } else if (
        e.key === "ArrowRight" &&
        lightboxIndex < filtered.length - 1
      ) {
        setLightboxId(filtered[lightboxIndex + 1].id);
      }
    }
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [lightboxItem, lightboxIndex, filtered]);

  const totalSizeMb = filtered
    .reduce((acc, item) => acc + parseSizeMb(item.fileSize), 0)
    .toFixed(1);

  return (
    <div className="screen screen--workspace">
      <header className="page-header page-header--compact">
        <div>
          <span className="page-eyebrow">Offline Archive</span>
          <h1 className="page-title">Media</h1>
          <p className="page-description">
            Browse, rate, and inspect your local photographs anytime — no camera required.
          </p>
        </div>

        <div className="page-header-actions">
          <button
            type="button"
            className="btn btn--primary btn--sm"
            onClick={() => setExportOpen(true)}
            disabled={pickedOrHighRatedCount === 0}
            title="Copy all Picked or 4★+ photographs to a delivery folder"
          >
            <DownloadIcon size={14} />
            <span>
              Export Picks
              {pickedOrHighRatedCount > 0 ? ` (${pickedOrHighRatedCount})` : ""}
            </span>
          </button>
          <button
            type="button"
            className="btn btn--secondary btn--sm"
            onClick={onRefreshLibrary}
            disabled={isRefreshing}
            title="Rescan local capture folder"
          >
            <RefreshIcon size={14} />
            <span>{isRefreshing ? "Scanning…" : "Refresh"}</span>
          </button>
          <button
            type="button"
            className={`btn btn--sm ${
              inspectorOpen ? "btn--secondary" : "btn--primary"
            }`}
            onClick={() => setInspectorOpen((v) => !v)}
            aria-pressed={inspectorOpen}
          >
            <PanelRightIcon size={14} />
            <span>{inspectorOpen ? "Hide Inspector" : "Show Inspector"}</span>
          </button>
        </div>
      </header>

      <div
        className={`media-three-pane ${
          inspectorOpen ? "" : "media-three-pane--no-inspector"
        }`}
      >
        {/* Left Sidebar: Folder Navigation & Library Locations */}
        <aside className="surface-section media-folders" aria-label="Library folders">
          <div className="side-block-header">
            <h2 className="section-title">Library</h2>
          </div>

          <ul className="folder-list">
            {folders.map((folder) => {
              const isCurrent = activeFolder === folder.id;
              return (
                <li key={folder.id}>
                  <button
                    type="button"
                    className={`folder-item ${
                      isCurrent ? "folder-item--active" : ""
                    }`}
                    aria-current={isCurrent ? "true" : undefined}
                    onClick={() => setActiveFolder(folder.id)}
                  >
                    {folder.id === "all" ? (
                      <ImageIcon size={14} />
                    ) : folder.id === "picked" ? (
                      <FlagIcon size={14} />
                    ) : (
                      <FolderIcon size={14} />
                    )}
                    <span className="folder-label">{folder.label}</span>
                    <span className="folder-count mono">{folder.count}</span>
                  </button>
                </li>
              );
            })}
          </ul>

          <div className="folder-summary">
            {hasMore && (
              <div className="folder-summary-row">
                <span>Loaded</span>
                <span className="mono">
                  {items.length.toLocaleString()} /{" "}
                  {effectiveTotalCount.toLocaleString()}
                </span>
              </div>
            )}
            <div className="folder-summary-row">
              <span>Showing</span>
              <span className="mono">{filtered.length.toLocaleString()} files</span>
            </div>
            <div className="folder-summary-row">
              <span>Total Size</span>
              <span className="mono">{totalSizeMb} MB</span>
            </div>
          </div>
        </aside>

        {/* Main Area: Filter Bar + Clean Photo Grid */}
        <section className="media-main-column" aria-label="Photo library">
          <div className="surface-section media-toolbar">
            <div className="search-input-wrap">
              <SearchIcon size={14} className="search-input-icon" />
              <input
                type="search"
                className="text-input media-search"
                placeholder="Filter by filename…"
                value={search}
                onChange={(e) => setSearch(e.currentTarget.value)}
              />
            </div>

            <div className="media-filter-group">
              <div
                className="segmented-control"
                role="group"
                aria-label="Format filter"
              >
                {(["ALL", "RAW", "JPEG"] as FormatFilter[]).map((fmt) => (
                  <button
                    key={fmt}
                    type="button"
                    className={`segmented-btn ${
                      formatFilter === fmt ? "segmented-btn--active" : ""
                    }`}
                    onClick={() => setFormatFilter(fmt)}
                  >
                    {fmt === "ALL" ? "All" : fmt}
                  </button>
                ))}
              </div>

              <select
                className="select-input media-sort-select"
                aria-label="Sort photos"
                value={sortOrder}
                onChange={(e) => setSortOrder(e.currentTarget.value as SortOrder)}
              >
                <option value="newest">Newest first</option>
                <option value="oldest">Oldest first</option>
                <option value="name">Filename A–Z</option>
                <option value="rating">Highest rated</option>
              </select>
            </div>
          </div>

          {isMultiSelectActive && (
            <div
              className="surface-section media-batch-bar"
              role="region"
              aria-label="Batch actions for selected photos"
            >
              <div className="media-batch-left">
                <span className="media-batch-count mono">
                  {multiSelectedItems.length} selected
                </span>
                <button
                  type="button"
                  className="btn btn--secondary btn--xs"
                  onClick={() =>
                    setSelectedIds(
                      activeItem ? new Set([activeItem.id]) : new Set()
                    )
                  }
                >
                  Clear
                </button>
              </div>

              <div className="media-batch-actions">
                <button
                  type="button"
                  className="btn btn--primary btn--xs"
                  onClick={() =>
                    onSetFlagBatch(
                      multiSelectedItems.map((i) => i.id),
                      true
                    )
                  }
                >
                  <FlagIcon size={11} />
                  <span>Pick</span>
                </button>
                <button
                  type="button"
                  className="btn btn--secondary btn--xs"
                  onClick={() =>
                    onSetRejectBatch(
                      multiSelectedItems.map((i) => i.id),
                      true
                    )
                  }
                >
                  <span>Reject</span>
                </button>
                <div
                  className="rating-group"
                  role="group"
                  aria-label="Batch star rating"
                >
                  {[1, 2, 3, 4, 5].map((star) => (
                    <button
                      key={star}
                      type="button"
                      className="star-btn"
                      title={`Rate selected ${star} star${star === 1 ? "" : "s"}`}
                      aria-label={`Rate selected ${star} star${
                        star === 1 ? "" : "s"
                      }`}
                      onClick={() =>
                        onSetRatingBatch(
                          multiSelectedItems.map((i) => i.id),
                          star
                        )
                      }
                    >
                      ★
                    </button>
                  ))}
                </div>
                <button
                  type="button"
                  className="btn btn--secondary btn--xs"
                  onClick={() => {
                    setMoveFolderError(null);
                    setMoveFolderOpen(true);
                  }}
                >
                  <FolderIcon size={12} />
                  <span>Move to Folder…</span>
                </button>
                <button
                  type="button"
                  className="btn btn--ghost-danger btn--xs"
                  onClick={() => setPendingBatchDelete(true)}
                >
                  <TrashIcon size={12} />
                  <span>Recycle Bin</span>
                </button>
              </div>
            </div>
          )}

          <div className="surface-section media-grid-panel">
            {items.length === 0 ? (
              <EmptyState
                icon={<ImageIcon size={24} className="text-muted" />}
                title="Your library is empty"
                description="Photographs transferred in Studio or saved in your capture folder appear here automatically."
                actions={
                  <div className="media-empty-actions">
                    <button
                      type="button"
                      className="btn btn--primary btn--sm"
                      onClick={() => onNavigate("studio")}
                    >
                      <span>Open Studio</span>
                      <ArrowRightIcon size={14} />
                    </button>
                    <button
                      type="button"
                      className="btn btn--secondary btn--sm"
                      onClick={onRefreshLibrary}
                      disabled={isRefreshing}
                    >
                      <RefreshIcon size={14} />
                      <span>Scan Capture Folder</span>
                    </button>
                  </div>
                }
              />
            ) : filtered.length === 0 ? (
              <EmptyState
                compact
                icon={<FolderIcon size={20} className="text-muted" />}
                title="No photos in this view"
                description={
                  hasMore
                    ? `No matches in the ${items.length.toLocaleString()} loaded photos (${effectiveTotalCount.toLocaleString()} total on disk).`
                    : "Try another folder or clear your search and format filters."
                }
                actions={
                  hasMore && onLoadMore ? (
                    <button
                      type="button"
                      className="btn btn--secondary btn--sm"
                      onClick={handleLoadMore}
                      disabled={isLoadingMore}
                    >
                      <span>
                        {isLoadingMore ? "Loading more…" : "Load More Photos"}
                      </span>
                    </button>
                  ) : undefined
                }
              />
            ) : (
              <VirtualizedMediaGrid
                items={filtered}
                activeId={activeItem?.id ?? null}
                selectedIds={activeSelectedIds}
                totalCount={effectiveTotalCount}
                loadedCount={items.length}
                hasMore={hasMore}
                isLoadingMore={isLoadingMore}
                resetScrollKey={`${activeFolder}|${formatFilter}|${sortOrder}|${search}`}
                onSelect={handleSelectCard}
                onOpenLightbox={handleOpenLightbox}
                onLoadMore={handleLoadMore}
              />
            )}
          </div>
        </section>

        {/* Right Information Panel */}
        {inspectorOpen && (
          <aside
            className="surface-section media-inspector"
            aria-label="Selected photo information"
          >
            {activeItem ? (
              <>
                <div className="section-header">
                  <h2 className="section-title mono">{activeItem.filename}</h2>
                  <button
                    type="button"
                    className="icon-btn-subtle"
                    onClick={() => setLightboxId(activeItem.id)}
                    title="Open large preview"
                    aria-label="Open large preview"
                  >
                    <MaximizeIcon size={14} />
                  </button>
                </div>

                <button
                  type="button"
                  className={`inspector-preview media-thumb--${activeItem.tone}`}
                  onClick={() => setLightboxId(activeItem.id)}
                  title="Click to open large preview"
                >
                  {activeItem.previewUrl && (
                    <img
                      src={activeItem.previewUrl}
                      alt={activeItem.filename}
                      className="inspector-preview-img"
                    />
                  )}
                  <span className="media-format-badge mono">
                    {activeItem.format}
                  </span>
                </button>

                <div className="inspector-cull-row">
                  <button
                    type="button"
                    className={`btn btn--xs ${
                      activeItem.flagged ? "btn--primary" : "btn--secondary"
                    }`}
                    onClick={() => onToggleFlag(activeItem.id)}
                  >
                    <FlagIcon size={12} />
                    <span>{activeItem.flagged ? "Picked" : "Pick"}</span>
                  </button>

                  <button
                    type="button"
                    className={`btn btn--xs ${
                      activeItem.rejected
                        ? "btn--ghost-danger btn--reject-active"
                        : "btn--secondary"
                    }`}
                    onClick={() => onToggleReject(activeItem.id)}
                  >
                    <span>{activeItem.rejected ? "Rejected" : "Reject"}</span>
                  </button>

                  <div
                    className="rating-group"
                    role="group"
                    aria-label="Star rating"
                  >
                    {[1, 2, 3, 4, 5].map((star) => (
                      <button
                        key={star}
                        type="button"
                        className={`star-btn ${
                          activeItem.rating >= star ? "star-btn--active" : ""
                        }`}
                        aria-label={`Rate ${star} star${star === 1 ? "" : "s"}`}
                        onClick={() =>
                          onSetRating(
                            activeItem.id,
                            activeItem.rating === star ? 0 : star
                          )
                        }
                      >
                        ★
                      </button>
                    ))}
                  </div>
                </div>

                <div className="exposure-strip" aria-label="Exposure settings">
                  <div className="exposure-chip">
                    <span className="exposure-chip-label">Shutter</span>
                    <span className="exposure-chip-val">
                      {activeItem.shutterSpeed}
                    </span>
                  </div>
                  <div className="exposure-chip">
                    <span className="exposure-chip-label">Aperture</span>
                    <span className="exposure-chip-val">
                      {activeItem.aperture}
                    </span>
                  </div>
                  <div className="exposure-chip">
                    <span className="exposure-chip-label">ISO</span>
                    <span className="exposure-chip-val">
                      {activeItem.iso.replace(/^ISO\s*/i, "")}
                    </span>
                  </div>
                </div>

                <dl className="inspector-exif">
                  <div className="exif-row">
                    <dt>Format</dt>
                    <dd className="mono">{activeItem.format}</dd>
                  </div>
                  <div className="exif-row">
                    <dt>Dimensions</dt>
                    <dd className="mono">{activeItem.dimensions}</dd>
                  </div>
                  <div className="exif-row">
                    <dt>File Size</dt>
                    <dd className="mono">{activeItem.fileSize}</dd>
                  </div>
                  <div className="exif-row">
                    <dt>Captured</dt>
                    <dd className="mono">
                      {activeItem.capturedDate} {activeItem.capturedAt}
                    </dd>
                  </div>
                </dl>

                <CollapsibleSection title="Advanced EXIF" compact>
                  <dl className="inspector-exif inspector-exif--compact">
                    <div className="exif-row">
                      <dt>Camera</dt>
                      <dd>{activeItem.cameraModel}</dd>
                    </div>
                    <div className="exif-row">
                      <dt>Lens</dt>
                      <dd>{activeItem.lens}</dd>
                    </div>
                    <div className="exif-row">
                      <dt>Focal Length</dt>
                      <dd className="mono">{activeItem.focalLength}</dd>
                    </div>
                    <div className="exif-row">
                      <dt>Folder</dt>
                      <dd>{activeItem.folder}</dd>
                    </div>
                  </dl>
                </CollapsibleSection>

                <div className="inspector-footer inspector-footer--stack">
                  {activeItem.filePath && !activeItem.isSimulated && (
                    <button
                      type="button"
                      className="btn btn--secondary btn--xs btn--full"
                      onClick={() => onOpenInExplorer(activeItem.filePath!)}
                    >
                      <FolderIcon size={13} />
                      <span>Open in Explorer</span>
                    </button>
                  )}
                  {activeItem.filePath && !activeItem.isSimulated ? (
                    <div className="inspector-danger-row">
                      <button
                        type="button"
                        className="btn btn--ghost-danger btn--xs btn--full"
                        onClick={() =>
                          setPendingDelete({
                            item: activeItem,
                            deleteFromDisk: true,
                          })
                        }
                      >
                        <TrashIcon size={13} />
                        <span>Move to Recycle Bin</span>
                      </button>
                      <button
                        type="button"
                        className="btn btn--secondary btn--xs btn--full"
                        onClick={() =>
                          setPendingDelete({
                            item: activeItem,
                            deleteFromDisk: false,
                          })
                        }
                      >
                        <span>Hide from View</span>
                      </button>
                    </div>
                  ) : (
                    <button
                      type="button"
                      className="btn btn--ghost-danger btn--xs btn--full"
                      onClick={() =>
                        setPendingDelete({
                          item: activeItem,
                          deleteFromDisk: false,
                        })
                      }
                    >
                      <TrashIcon size={13} />
                      <span>Remove from Library</span>
                    </button>
                  )}
                </div>
              </>
            ) : (
              <EmptyState
                compact
                icon={<ImageIcon size={18} className="text-muted" />}
                title="No photo selected"
                description="Click a thumbnail to view file details and EXIF metadata."
              />
            )}
          </aside>
        )}
      </div>

      {/* Double-Click Large Preview Lightbox with Prev / Next Navigation */}
      <Dialog
        open={lightboxItem !== null}
        title={lightboxItem?.filename ?? "Photo Preview"}
        description={
          lightboxItem
            ? `${lightboxItem.format} · ${lightboxItem.dimensions} · ${lightboxItem.shutterSpeed} · ${lightboxItem.aperture} · ${lightboxItem.iso}`
            : undefined
        }
        onClose={() => setLightboxId(null)}
        size="lg"
      >
        {lightboxItem && (
          <div className={`lightbox-canvas media-thumb--${lightboxItem.tone}`}>
            {lightboxItem.previewUrl ? (
              <img
                src={lightboxItem.previewUrl}
                alt={lightboxItem.filename}
                className="lightbox-img"
              />
            ) : (
              <div className="optical-reticle" aria-hidden="true">
                <span className="optical-reticle-dot" />
              </div>
            )}
            <span className="media-format-badge mono">
              {lightboxItem.format}
            </span>

            {filtered.length > 1 && (
              <>
                <button
                  type="button"
                  className="lightbox-nav-btn lightbox-nav-btn--prev"
                  disabled={lightboxIndex <= 0}
                  onClick={() => setLightboxId(filtered[lightboxIndex - 1].id)}
                  aria-label="Previous photo"
                >
                  <ChevronLeftIcon size={18} />
                </button>
                <button
                  type="button"
                  className="lightbox-nav-btn lightbox-nav-btn--next"
                  disabled={lightboxIndex >= filtered.length - 1}
                  onClick={() => setLightboxId(filtered[lightboxIndex + 1].id)}
                  aria-label="Next photo"
                >
                  <ChevronRightIcon size={18} />
                </button>
              </>
            )}

            <div className="photo-frame-exif mono">
              <span>{lightboxItem.cameraModel}</span>
              <span>{lightboxItem.lens}</span>
              <span>{lightboxItem.fileSize}</span>
            </div>
          </div>
        )}
      </Dialog>

      {/* Export Picked / High-Rated Delivery Dialog */}
      <Dialog
        open={exportOpen}
        title="Export Selected Picks"
        description="Copy your selected photographs to a clean delivery folder without modifying originals."
        onClose={() => setExportOpen(false)}
        size="sm"
      >
        <div className="settings-modal-content">
          <div className="control-block">
            <span className="control-label">Selection Criteria</span>
            <div
              className="segmented-control"
              role="group"
              aria-label="Export selection criteria"
            >
              <button
                type="button"
                className={`segmented-btn ${
                  exportCriteria === "picked_or_4plus"
                    ? "segmented-btn--active"
                    : ""
                }`}
                onClick={() => setExportCriteria("picked_or_4plus")}
              >
                Picked or ≥4★
              </button>
              <button
                type="button"
                className={`segmented-btn ${
                  exportCriteria === "picked" ? "segmented-btn--active" : ""
                }`}
                onClick={() => setExportCriteria("picked")}
              >
                Picked only
              </button>
              <button
                type="button"
                className={`segmented-btn ${
                  exportCriteria === "four_plus" ? "segmented-btn--active" : ""
                }`}
                onClick={() => setExportCriteria("four_plus")}
              >
                ≥4 Stars
              </button>
            </div>
          </div>

          <div className="control-block">
            <label className="control-label" htmlFor="export-dest-dir">
              Delivery Folder (optional)
            </label>
            <div className="setting-folder-controls">
              <input
                id="export-dest-dir"
                type="text"
                className="text-input mono setting-folder-input"
                value={exportDestDir}
                onChange={(e) => setExportDestDir(e.currentTarget.value)}
                placeholder="Default: <Capture Folder>\\Exports\\Picked_YYYY-MM-DD"
              />
              <button
                type="button"
                className="btn btn--secondary btn--sm"
                onClick={async () => {
                  const picked = await pickFolder(
                    "Select Export Delivery Folder",
                    exportDestDir.trim() || undefined
                  ).catch(() => null);
                  if (picked) {
                    setExportDestDir(picked);
                  }
                }}
              >
                <FolderIcon size={13} />
                <span>Browse…</span>
              </button>
            </div>
          </div>

          <p className="side-note">
            {exportCandidatesCount} photograph
            {exportCandidatesCount === 1 ? "" : "s"} will be copied and the
            delivery folder will open in Explorer.
          </p>

          <div className="dialog-actions">
            <button
              type="button"
              className="btn btn--secondary btn--sm"
              onClick={() => setExportOpen(false)}
              disabled={isExporting}
            >
              Cancel
            </button>
            <button
              type="button"
              className="btn btn--primary btn--sm"
              disabled={exportCandidatesCount === 0 || isExporting}
              onClick={() => void handleConfirmExport()}
            >
              <DownloadIcon size={14} />
              <span>
                {isExporting
                  ? "Exporting…"
                  : `Export ${exportCandidatesCount} Photo${
                      exportCandidatesCount === 1 ? "" : "s"
                    }`}
              </span>
            </button>
          </div>
        </div>
      </Dialog>

      {/* Batch Move to Session Folder Dialog */}
      <Dialog
        open={moveFolderOpen}
        title="Move Selected Photos to Session Folder"
        description={`Move ${multiSelectedItems.length} selected photograph${
          multiSelectedItems.length === 1 ? "" : "s"
        } into a session subfolder inside your capture directory.`}
        onClose={() => setMoveFolderOpen(false)}
        size="sm"
      >
        <div className="settings-modal-content">
          <div className="control-block">
            <label className="control-label" htmlFor="batch-move-folder">
              Session Folder Name
            </label>
            <input
              id="batch-move-folder"
              type="text"
              className="text-input"
              value={moveFolderDraft}
              onChange={(e) => {
                setMoveFolderDraft(e.currentTarget.value);
                if (moveFolderError) setMoveFolderError(null);
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  void handleConfirmMoveFolder();
                }
              }}
              placeholder="e.g. Portraits, Selects, Ceremony"
            />
          </div>
          {moveFolderError && (
            <p className="side-note text-error" role="alert">
              {moveFolderError}
            </p>
          )}
          <div className="dialog-actions">
            <button
              type="button"
              className="btn btn--secondary btn--sm"
              onClick={() => setMoveFolderOpen(false)}
              disabled={isMovingBatch}
            >
              Cancel
            </button>
            <button
              type="button"
              className="btn btn--primary btn--sm"
              disabled={!moveFolderDraft.trim() || isMovingBatch}
              onClick={() => void handleConfirmMoveFolder()}
            >
              <FolderIcon size={13} />
              <span>
                {isMovingBatch
                  ? "Moving…"
                  : `Move ${multiSelectedItems.length} Photo${
                      multiSelectedItems.length === 1 ? "" : "s"
                    }`}
              </span>
            </button>
          </div>
        </div>
      </Dialog>

      {/* Batch Recycle Bin Confirmation */}
      <ConfirmDialog
        open={pendingBatchDelete}
        title={`Move ${multiSelectedItems.length} photographs to Recycle Bin?`}
        message={`Move ${multiSelectedItems.length} selected photographs to the Windows Recycle Bin? You can restore them from the Recycle Bin later.`}
        confirmLabel={`Move ${multiSelectedItems.length} to Recycle Bin`}
        destructive
        onCancel={() => setPendingBatchDelete(false)}
        onConfirm={() => {
          const ids = multiSelectedItems.map((i) => i.id);
          setPendingBatchDelete(false);
          setSelectedIds(new Set());
          void onDeleteBatch(ids, true);
        }}
      />

      {/* Safe Destructive Confirmation */}
      <ConfirmDialog
        open={pendingDelete !== null}
        title={
          pendingDelete?.deleteFromDisk
            ? "Move photograph to Recycle Bin?"
            : "Remove photograph from view?"
        }
        message={
          pendingDelete?.deleteFromDisk
            ? `Move ${pendingDelete.item.filename} to the Windows Recycle Bin? You can restore it from the Recycle Bin later.`
            : `Remove ${pendingDelete?.item.filename ?? "this photograph"} from the current TetherDesk view? The file on disk will not be deleted.`
        }
        confirmLabel={
          pendingDelete?.deleteFromDisk ? "Move to Recycle Bin" : "Remove"
        }
        destructive
        onCancel={() => setPendingDelete(null)}
        onConfirm={() => {
          if (pendingDelete) {
            onDeleteItem(pendingDelete.item.id, pendingDelete.deleteFromDisk);
          }
          setPendingDelete(null);
        }}
      />
    </div>
  );
}
