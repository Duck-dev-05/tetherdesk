import { useEffect, useState } from "react";
import type {
  AppSettings,
  BackendInfo,
  CacheStats,
  CaptureSettings,
  SystemCompatibilityReport,
  ThemeMode,
  TransferMode,
} from "../types/camera";
import { clearAppCache, getCacheStats, pickFolder } from "../services/cameraService";
import {
  AlertCircleIcon,
  CheckCircleIcon,
  FolderIcon,
  ShieldIcon,
  TrashIcon,
} from "../components/Icons";

interface SettingsScreenProps {
  settings: AppSettings;
  systemCompatibility?: SystemCompatibilityReport | null;
  captureSettings: CaptureSettings;
  activeBackend: BackendInfo;
  availableBackends: BackendInfo[];
  logCount: number;
  isBusy: boolean;
  onUpdateSettings: (patch: Partial<AppSettings>) => void;
  onUpdateCaptureSettings: (next: CaptureSettings) => Promise<void> | void;
  onOpenCaptureFolder: () => void;
  onSwitchBackend: (backendId: string) => void;
  onRequestClearLogs: () => void;
}

const TRANSFER_MODE_OPTIONS: { id: TransferMode; label: string }[] = [
  { id: "all", label: "RAW + JPEG" },
  { id: "jpegFirst", label: "JPEG First" },
  { id: "jpegOnly", label: "JPEG Only" },
];

export function SettingsScreen({
  settings,
  systemCompatibility = null,
  captureSettings,
  activeBackend,
  availableBackends,
  logCount,
  isBusy,
  onUpdateSettings,
  onUpdateCaptureSettings,
  onOpenCaptureFolder,
  onSwitchBackend,
  onRequestClearLogs,
}: SettingsScreenProps) {
  const [folderDraft, setFolderDraft] = useState(captureSettings.captureDir);
  const [folderError, setFolderError] = useState<string | null>(null);
  const [isSavingFolder, setIsSavingFolder] = useState(false);
  const [cacheStats, setCacheStats] = useState<CacheStats | null>(null);
  const [isClearingCache, setIsClearingCache] = useState(false);

  useEffect(() => {
    let cancelled = false;
    void getCacheStats()
      .then((stats) => {
        if (!cancelled) setCacheStats(stats);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  async function handleClearMokaCache() {
    setIsClearingCache(true);
    try {
      const next = await clearAppCache();
      setCacheStats(next);
    } finally {
      setIsClearingCache(false);
    }
  }

  useEffect(() => {
    setFolderDraft(captureSettings.captureDir);
    setFolderError(null);
  }, [captureSettings.captureDir]);

  const trimmedDraft = folderDraft.trim();
  const folderDirty = trimmedDraft !== captureSettings.captureDir.trim();

  async function applyCaptureFolder(nextDir: string) {
    setFolderError(null);
    setIsSavingFolder(true);
    try {
      await onUpdateCaptureSettings({
        ...captureSettings,
        captureDir: nextDir,
      });
    } catch (err) {
      setFolderError(err instanceof Error ? err.message : String(err));
    } finally {
      setIsSavingFolder(false);
    }
  }

  function handleSaveFolder() {
    if (!trimmedDraft) {
      setFolderError("Capture folder path cannot be empty. Choose a folder or click Default.");
      return;
    }
    void applyCaptureFolder(trimmedDraft);
  }

  function handleResetFolder() {
    void applyCaptureFolder("");
  }

  async function handleBrowseFolder() {
    setFolderError(null);
    const picked = await pickFolder(
      "Select Capture Save Folder",
      trimmedDraft || captureSettings.captureDir
    ).catch(() => null);
    if (picked) {
      setFolderDraft(picked);
      await applyCaptureFolder(picked);
    }
  }

  return (
    <div className="screen">
      <header className="page-header">
        <div>
          <span className="page-eyebrow">Application</span>
          <h1 className="page-title">Preferences</h1>
          <p className="page-description">
            Configure appearance, capture storage, camera discovery, and diagnostic preferences.
          </p>
        </div>
      </header>

      <section className="surface-section settings-group" aria-label="Appearance">
        <h3 className="settings-group-title">Appearance</h3>
        <div className="setting-row">
          <div className="setting-copy">
            <div className="setting-label">Interface Theme</div>
            <div className="setting-desc">
              Choose between Light mode (default) and neutral Dark mode for color-critical photo review.
            </div>
          </div>
          <div className="segmented-control" role="group" aria-label="Interface Theme">
            {(["light", "dark"] as ThemeMode[]).map((mode) => (
              <button
                key={mode}
                type="button"
                className={`segmented-btn ${
                  settings.theme === mode ? "segmented-btn--active" : ""
                }`}
                aria-pressed={settings.theme === mode}
                onClick={() => onUpdateSettings({ theme: mode })}
              >
                {mode === "dark" ? "Dark" : "Light"}
              </button>
            ))}
          </div>
        </div>
      </section>

      <section className="surface-section settings-group" aria-label="Capture save location">
        <h3 className="settings-group-title">Capture Save Location</h3>

        <div className="setting-row setting-row--stacked">
          <div className="setting-copy">
            <div className="setting-label">Capture Save Folder</div>
            <div className="setting-desc">
              Tethered photographs and your Media library index are stored here. Changing the folder never moves previously captured photos.
            </div>
          </div>
          <div className="setting-folder-controls">
            <input
              type="text"
              className="text-input mono setting-folder-input"
              value={folderDraft}
              onChange={(e) => {
                setFolderDraft(e.currentTarget.value);
                if (folderError) setFolderError(null);
              }}
              placeholder="C:\\Users\\...\\Pictures\\TetherDesk\\Captures"
              aria-label="Capture save folder path"
            />
            <button
              type="button"
              className="btn btn--secondary btn--sm"
              disabled={isSavingFolder}
              onClick={() => void handleBrowseFolder()}
              title="Browse for a folder using Windows Explorer"
            >
              <FolderIcon size={13} />
              <span>Browse Folder</span>
            </button>
            <button
              type="button"
              className="btn btn--primary btn--sm"
              disabled={!folderDirty || !trimmedDraft || isSavingFolder}
              onClick={handleSaveFolder}
            >
              {isSavingFolder ? "Validating…" : "Save Path"}
            </button>
            <button
              type="button"
              className="btn btn--secondary btn--sm"
              onClick={onOpenCaptureFolder}
              title="Open capture folder in Windows Explorer"
            >
              <span>Open Folder</span>
            </button>
            <button
              type="button"
              className="btn btn--secondary btn--sm"
              disabled={isSavingFolder}
              onClick={handleResetFolder}
              title="Reset to default Pictures\\TetherDesk\\Captures folder"
            >
              Default
            </button>
          </div>
          {folderError && (
            <p className="side-note text-error" role="alert">
              {folderError}
            </p>
          )}
        </div>

        <div className="setting-row">
          <div className="setting-copy">
            <div className="setting-label">RAW + JPEG Transfer Mode</div>
            <div className="setting-desc">
              Choose whether to transfer both RAW and JPEG files, prioritize JPEG for instant preview, or skip RAW files.
            </div>
          </div>
          <div
            className="segmented-control"
            role="group"
            aria-label="RAW and JPEG transfer mode"
          >
            {TRANSFER_MODE_OPTIONS.map((opt) => (
              <button
                key={opt.id}
                type="button"
                className={`segmented-btn ${
                  captureSettings.transferMode === opt.id
                    ? "segmented-btn--active"
                    : ""
                }`}
                aria-pressed={captureSettings.transferMode === opt.id}
                onClick={() =>
                  onUpdateCaptureSettings({
                    ...captureSettings,
                    transferMode: opt.id,
                  })
                }
              >
                {opt.label}
              </button>
            ))}
          </div>
        </div>
      </section>

      <section className="surface-section settings-group" aria-label="Camera discovery">
        <h3 className="settings-group-title">Camera Discovery</h3>

        <div className="setting-row">
          <div className="setting-copy">
            <div className="setting-label">Detect camera on startup</div>
            <div className="setting-desc">
              Automatically scan USB ports once when TetherDesk opens.
            </div>
          </div>
          <label className="toggle">
            <input
              type="checkbox"
              checked={settings.autoDiscoverOnStart}
              onChange={(e) =>
                onUpdateSettings({ autoDiscoverOnStart: e.currentTarget.checked })
              }
            />
            <span className="toggle-track" aria-hidden="true" />
            <span className="sr-only">Detect camera on startup</span>
          </label>
        </div>

        {availableBackends.length > 1 && (
          <div className="setting-row">
            <div className="setting-copy">
              <div className="setting-label">Camera Backend</div>
              <div className="setting-desc">
                {activeBackend.description ||
                  "Select the camera engine backend used for device discovery and sessions."}
              </div>
            </div>
            <div
              className="segmented-control"
              role="group"
              aria-label="Camera Backend"
            >
              {availableBackends.map((backend) => (
                <button
                  key={backend.id}
                  type="button"
                  className={`segmented-btn ${
                    activeBackend.id === backend.id ? "segmented-btn--active" : ""
                  }`}
                  aria-pressed={activeBackend.id === backend.id}
                  disabled={isBusy}
                  onClick={() => onSwitchBackend(backend.id)}
                >
                  {backend.displayName}
                </button>
              ))}
            </div>
          </div>
        )}
      </section>

      <section className="surface-section settings-group" aria-label="Diagnostics">
        <h3 className="settings-group-title">Diagnostics</h3>

        <div className="setting-row">
          <div className="setting-copy">
            <div className="setting-label">Include protocol details in logs</div>
            <div className="setting-desc">
              Show transport diagnostics and low-level error details inside Advanced Details on the Camera page.
            </div>
          </div>
          <label className="toggle">
            <input
              type="checkbox"
              checked={settings.showTechnicalDetails}
              onChange={(e) =>
                onUpdateSettings({
                  showTechnicalDetails: e.currentTarget.checked,
                })
              }
            />
            <span className="toggle-track" aria-hidden="true" />
            <span className="sr-only">Include protocol details in logs</span>
          </label>
        </div>

        <div className="setting-row">
          <div className="setting-copy">
            <div className="setting-label">Moka In-Memory Cache</div>
            <div className="setting-desc">
              {cacheStats
                ? `${cacheStats.photoEntries.toLocaleString()} photos · ${cacheStats.dirScanEntries} folder index${cacheStats.dirScanEntries === 1 ? "" : "es"} · ${cacheStats.hitRatePercent}% hit rate (${cacheStats.hits.toLocaleString()} hits)`
                : "L1 W-TinyLFU cache for instant paginated browsing and EXIF lookups."}
            </div>
          </div>
          <button
            type="button"
            className="btn btn--secondary btn--sm"
            onClick={() => void handleClearMokaCache()}
            disabled={isClearingCache}
          >
            <TrashIcon size={13} />
            <span>{isClearingCache ? "Clearing…" : "Clear Cache"}</span>
          </button>
        </div>

        <div className="setting-row">
          <div className="setting-copy">
            <div className="setting-label">Diagnostic Log</div>
            <div className="setting-desc">
              {logCount} event{logCount === 1 ? "" : "s"} recorded in this session.
            </div>
          </div>
          <button
            type="button"
            className="btn btn--secondary btn--sm"
            onClick={onRequestClearLogs}
            disabled={logCount === 0}
          >
            <TrashIcon size={13} />
            <span>Clear Logs</span>
          </button>
        </div>
      </section>

      <section
        className="surface-section settings-group"
        aria-label="Windows compatibility"
      >
        <h3 className="settings-group-title">Windows Compatibility &amp; Subsystems</h3>

        <div className="setting-row">
          <div className="setting-copy">
            <div className="setting-label">
              {systemCompatibility
                ? `${systemCompatibility.releaseLabel} · Build ${systemCompatibility.buildNumber}`
                : "Supported Windows Versions"}
            </div>
            <div className="setting-desc">
              {systemCompatibility
                ? `${systemCompatibility.architecture} · Minimum required: ${systemCompatibility.minimumRequirement}`
                : "Requires 64-bit Windows 10 (Version 1809, Build 17763+) or Windows 11 (x64 / ARM64)."}
            </div>
          </div>
          {systemCompatibility && (
            <span
              className="mono"
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 5,
                padding: "3px 9px",
                borderRadius: "var(--radius-full)",
                fontSize: "var(--text-xs)",
                fontWeight: 600,
                background:
                  !systemCompatibility.isSupported ||
                  systemCompatibility.missingMediaFeaturePack
                    ? "var(--warning-soft)"
                    : "var(--success-soft)",
                color:
                  !systemCompatibility.isSupported ||
                  systemCompatibility.missingMediaFeaturePack
                    ? "var(--warning)"
                    : "var(--success)",
                border: `1px solid ${
                  !systemCompatibility.isSupported ||
                  systemCompatibility.missingMediaFeaturePack
                    ? "var(--warning-border)"
                    : "var(--success-border)"
                }`,
              }}
            >
              {!systemCompatibility.isSupported ||
              systemCompatibility.missingMediaFeaturePack ? (
                <AlertCircleIcon size={12} />
              ) : (
                <CheckCircleIcon size={12} />
              )}
              <span>
                {!systemCompatibility.isSupported
                  ? "Unsupported OS"
                  : systemCompatibility.missingMediaFeaturePack
                    ? "Media Pack Needed"
                    : systemCompatibility.supportTier === "recommended"
                      ? "Recommended"
                      : "Supported"}
              </span>
            </span>
          )}
        </div>

        {systemCompatibility && (
          <div className="setting-row">
            <div className="setting-copy">
              <div className="setting-label">Windows Media &amp; Camera Drivers</div>
              <div className="setting-desc">
                WPD USB Tethering:{" "}
                <strong
                  className={
                    systemCompatibility.wpdAvailable ? "text-success" : "text-error"
                  }
                >
                  {systemCompatibility.wpdAvailable ? "Available" : "Missing"}
                </strong>
                {" · "}Media Foundation Video:{" "}
                <strong
                  className={
                    systemCompatibility.mediaFoundationAvailable
                      ? "text-success"
                      : "text-error"
                  }
                >
                  {systemCompatibility.mediaFoundationAvailable
                    ? "Available"
                    : "Missing"}
                </strong>
                {" · "}Virtual Camera API:{" "}
                <strong
                  className={
                    systemCompatibility.nativeVirtualCameraApiAvailable
                      ? "text-success"
                      : "text-muted"
                  }
                >
                  {systemCompatibility.nativeVirtualCameraApiAvailable
                    ? "Win10 21H2+ / Win11 Ready"
                    : "Clean-Feed Fallback"}
                </strong>
              </div>
            </div>
          </div>
        )}

        {systemCompatibility &&
          systemCompatibility.warnings.map((warn, idx) => (
            <div key={idx} className="setting-row">
              <p className="side-note text-warning" role="status">
                {warn}
              </p>
            </div>
          ))}
      </section>

      <div className="about-policy">
        <ShieldIcon size={15} className="text-accent" />
        <span>
          TetherDesk v0.1.0 · Requires 64-bit Windows 10 (v1809+) or Windows 11 · Hardware-safe DSLR workstation.
        </span>
      </div>
    </div>
  );
}
