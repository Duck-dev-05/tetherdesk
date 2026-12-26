import { useEffect, useState } from "react";
import { AppHeader } from "./components/AppHeader";
import { Sidebar } from "./components/Sidebar";
import { StatusBar } from "./components/StatusBar";
import { ConfirmDialog, Dialog } from "./components/WorkstationUI";
import { CameraScreen } from "./screens/CameraScreen";
import { CleanFeedWindow } from "./screens/CleanFeedWindow";
import { HomeScreen } from "./screens/HomeScreen";
import { MediaScreen } from "./screens/MediaScreen";
import { SettingsScreen } from "./screens/SettingsScreen";
import { StudioScreen } from "./screens/StudioScreen";
import { WebcamScreen } from "./screens/WebcamScreen";
import { WorkstationProvider, useWorkstation } from "./state/WorkstationContext";
import type { NavDestination } from "./types/camera";
import "./App.css";

const SHORTCUT_NAV_MAP: Record<string, NavDestination> = {
  "1": "home",
  "2": "camera",
  "3": "studio",
  "4": "webcam",
  "5": "media",
  "6": "settings",
};

function ShortcutsReferenceDialog({
  open,
  onClose,
}: {
  open: boolean;
  onClose: () => void;
}) {
  return (
    <Dialog
      open={open}
      title="Keyboard Shortcuts"
      description="Fast darkroom tethering, culling, and workspace navigation shortcuts."
      onClose={onClose}
      size="md"
    >
      <div className="shortcuts-grid">
        <div className="shortcuts-group">
          <h3 className="shortcuts-group-title">Studio &amp; Media Culling</h3>
          <ul className="shortcuts-list">
            <li className="shortcut-row">
              <span>Previous / Next frame</span>
              <span className="shortcut-keys">
                <kbd className="kbd-chip">←</kbd>
                <kbd className="kbd-chip">→</kbd>
              </span>
            </li>
            <li className="shortcut-row">
              <span>Flag as Pick</span>
              <span className="shortcut-keys">
                <kbd className="kbd-chip">P</kbd>
              </span>
            </li>
            <li className="shortcut-row">
              <span>Mark as Rejected</span>
              <span className="shortcut-keys">
                <kbd className="kbd-chip">X</kbd>
              </span>
            </li>
            <li className="shortcut-row">
              <span>Set / Clear star rating</span>
              <span className="shortcut-keys">
                <kbd className="kbd-chip">1</kbd>–<kbd className="kbd-chip">5</kbd>
                <kbd className="kbd-chip">0</kbd>
              </span>
            </li>
            <li className="shortcut-row">
              <span>Select all filtered (Media)</span>
              <span className="shortcut-keys">
                <kbd className="kbd-chip">Ctrl</kbd>
                <kbd className="kbd-chip">A</kbd>
              </span>
            </li>
          </ul>
        </div>

        <div className="shortcuts-group">
          <h3 className="shortcuts-group-title">Studio Loupe &amp; Navigation</h3>
          <ul className="shortcuts-list">
            <li className="shortcut-row">
              <span>2-Up Side-by-Side Compare</span>
              <span className="shortcut-keys">
                <kbd className="kbd-chip">C</kbd>
              </span>
            </li>
            <li className="shortcut-row">
              <span>1:1 Focus-Check Loupe (200%)</span>
              <span className="shortcut-keys">
                <kbd className="kbd-chip">Z</kbd>
              </span>
            </li>
            <li className="shortcut-row">
              <span>Highlight / Shadow Clipping</span>
              <span className="shortcut-keys">
                <kbd className="kbd-chip">J</kbd>
              </span>
            </li>
            <li className="shortcut-row">
              <span>Trigger Remote Shutter</span>
              <span className="shortcut-keys">
                <kbd className="kbd-chip">Space</kbd>
              </span>
            </li>
            <li className="shortcut-row">
              <span>Switch Workspace</span>
              <span className="shortcut-keys">
                <kbd className="kbd-chip">Alt</kbd>
                <kbd className="kbd-chip">1</kbd>–<kbd className="kbd-chip">6</kbd>
              </span>
            </li>
          </ul>
        </div>
      </div>
    </Dialog>
  );
}

function ActiveWorkspace() {
  const ws = useWorkstation();

  switch (ws.activeNav) {
    case "home":
      return (
        <HomeScreen
          snapshot={ws.snapshot}
          selectedDevice={ws.selectedDevice}
          activities={ws.activities}
          mediaItems={ws.mediaItems}
          mediaTotalCount={ws.mediaTotalCount}
          captureDir={ws.captureSettings.captureDir}
          sessionName={ws.captureSettings.sessionName ?? null}
          isBusy={ws.isBusy}
          transferState={ws.transferState}
          webcamStatus={ws.webcamStatus}
          onConnectCamera={ws.onConnectCamera}
          onOpenCaptureFolder={() => void ws.onOpenCaptureFolder()}
          onNavigate={ws.onNavigate}
        />
      );
    case "camera":
      return (
        <CameraScreen
          snapshot={ws.snapshot}
          selectedDeviceId={ws.selectedDevice?.id ?? null}
          isAmbiguous={ws.inventory.isAmbiguous}
          hasIdentityAmbiguity={ws.inventory.hasIdentityAmbiguity}
          logs={ws.logs}
          showTechnicalDetails={ws.settings.showTechnicalDetails}
          isBusy={ws.isBusy}
          onRefreshDevices={ws.onRefreshDevices}
          onSelectDevice={ws.onSelectCamera}
          onConnectDevice={ws.onConnectCamera}
          onDisconnectDevice={ws.onDisconnectCamera}
          onCancelOperation={() => void ws.onCancelOperation()}
          onReadDeviceInfo={ws.onReadDeviceInfo}
          onRequestClearLogs={() => ws.setConfirmClearLogsOpen(true)}
          onNavigate={ws.onNavigate}
        />
      );
    case "studio":
      return (
        <StudioScreen
          snapshot={ws.snapshot}
          selectedDevice={ws.selectedDevice}
          isAmbiguous={ws.inventory.isAmbiguous}
          isBusy={ws.isBusy}
          items={ws.mediaItems}
          captureDir={ws.captureSettings.captureDir}
          capturePathStatus={ws.capturePathStatus}
          sessionName={ws.captureSettings.sessionName ?? ""}
          transferState={ws.transferState}
          transferProgress={ws.transferProgress}
          onConnectDevice={ws.onConnectCamera}
          onDisconnect={ws.onDisconnectCamera}
          onCancelOperation={() => void ws.onCancelOperation()}
          onTriggerShutter={ws.onTriggerShutter}
          onSetFlagBatch={ws.onSetFlagBatch}
          onSetRejectBatch={ws.onSetRejectBatch}
          onSetRatingBatch={ws.onSetRatingBatch}
          onNotify={ws.onNotify}
          onChangeCaptureDir={(dir) =>
            ws.onUpdateCaptureSettings({
              ...ws.captureSettings,
              captureDir: dir,
            })
          }
          onOpenCaptureFolder={() => void ws.onOpenCaptureFolder()}
          onChangeSessionName={(name) =>
            void ws
              .onUpdateCaptureSettings({
                ...ws.captureSettings,
                sessionName: name.trim() || null,
              })
              .catch(() => {})
          }
          onNavigate={ws.onNavigate}
        />
      );
    case "webcam":
      return (
        <WebcamScreen
          snapshot={ws.snapshot}
          webcamStatus={ws.webcamStatus}
          onWebcamStatusChange={ws.setWebcamStatus}
          onNavigate={ws.onNavigate}
        />
      );
    case "media":
      return (
        <MediaScreen
          items={ws.mediaItems}
          totalCount={ws.mediaTotalCount}
          summary={ws.mediaSummary}
          hasMore={ws.mediaHasMore}
          isRefreshing={ws.isRefreshingMedia}
          isLoadingMore={ws.isLoadingMoreMedia}
          onLoadMore={() => void ws.onLoadMoreMedia()}
          onToggleFlag={ws.onToggleFlag}
          onToggleReject={ws.onToggleReject}
          onSetRating={ws.onSetRating}
          onSetFlagBatch={ws.onSetFlagBatch}
          onSetRejectBatch={ws.onSetRejectBatch}
          onSetRatingBatch={ws.onSetRatingBatch}
          onDeleteItem={(id, deleteFromDisk) =>
            void ws.onDeleteMedia(id, deleteFromDisk)
          }
          onDeleteBatch={(ids, deleteFromDisk) =>
            ws.onDeleteMediaBatch(ids, deleteFromDisk)
          }
          onMoveToFolder={(filePaths, folderName) =>
            ws.onMovePhotosToFolder(filePaths, folderName)
          }
          onOpenInExplorer={(filePath) => void ws.onOpenPhotoFolder(filePath)}
          onExportPhotos={(filePaths, destDir, criteria) =>
            ws.onExportPhotos(filePaths, destDir, criteria)
          }
          onRefreshLibrary={() => void ws.onRefreshMedia()}
          onNavigate={ws.onNavigate}
        />
      );
    case "settings":
      return (
        <SettingsScreen
          settings={ws.settings}
          systemCompatibility={ws.systemCompatibility}
          captureSettings={ws.captureSettings}
          activeBackend={ws.snapshot.activeBackend}
          availableBackends={ws.snapshot.availableBackends}
          logCount={ws.logs.length}
          isBusy={ws.isBusy}
          onUpdateSettings={ws.onUpdateSettings}
          onUpdateCaptureSettings={ws.onUpdateCaptureSettings}
          onOpenCaptureFolder={() => void ws.onOpenCaptureFolder()}
          onSwitchBackend={ws.onSwitchBackend}
          onRequestClearLogs={() => ws.setConfirmClearLogsOpen(true)}
        />
      );
  }
}

function AppShell() {
  const ws = useWorkstation();
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const isLockedWorkspace =
    ws.activeNav === "studio" || ws.activeNav === "media";

  useEffect(() => {
    function handleGlobalKeyDown(e: KeyboardEvent) {
      const target = e.target as HTMLElement | null;
      const inField =
        target instanceof HTMLInputElement ||
        target instanceof HTMLSelectElement ||
        target instanceof HTMLTextAreaElement ||
        Boolean(target?.isContentEditable);

      if (e.altKey && !e.ctrlKey && !e.metaKey && SHORTCUT_NAV_MAP[e.key]) {
        e.preventDefault();
        ws.onNavigate(SHORTCUT_NAV_MAP[e.key]);
        return;
      }

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "b") {
        e.preventDefault();
        ws.onToggleSidebar();
        return;
      }

      if (!inField && !e.ctrlKey && !e.metaKey && !e.altKey && e.key === "?") {
        e.preventDefault();
        setShortcutsOpen((prev) => !prev);
      }
    }

    window.addEventListener("keydown", handleGlobalKeyDown);
    return () => window.removeEventListener("keydown", handleGlobalKeyDown);
  }, [ws]);

  return (
    <div className="app-shell">
      <AppHeader
        activeNav={ws.activeNav}
        cameraStatus={ws.cameraStatus}
        deviceName={ws.activeDeviceName}
        captureDir={ws.captureSettings.captureDir}
        sessionName={ws.captureSettings.sessionName ?? null}
        theme={ws.settings.theme}
        sidebarCollapsed={ws.sidebarCollapsed}
        notifications={ws.notifications}
        onToggleSidebar={ws.onToggleSidebar}
        onToggleTheme={() =>
          ws.onUpdateSettings({
            theme: ws.settings.theme === "dark" ? "light" : "dark",
          })
        }
        onOpenShortcuts={() => setShortcutsOpen(true)}
        onNavigate={ws.onNavigate}
        onMarkAllRead={ws.onMarkAllRead}
        onClearNotifications={ws.onClearNotifications}
      />

      <div
        className={`app-body ${
          ws.sidebarCollapsed ? "app-body--sidebar-collapsed" : ""
        }`}
      >
        <Sidebar
          active={ws.activeNav}
          collapsed={ws.sidebarCollapsed}
          cameraStatus={ws.cameraStatus}
          deviceName={ws.activeDeviceName}
          telemetry={ws.snapshot.connection.telemetry ?? null}
          mediaCount={ws.mediaTotalCount}
          transferState={ws.transferState}
          webcamStatus={ws.webcamStatus}
          onNavigate={ws.onNavigate}
        />

        <main
          className={`main-content ${
            isLockedWorkspace ? "main-content--workspace" : ""
          }`}
          id="main-content"
        >
          <ActiveWorkspace />
        </main>
      </div>

      <StatusBar
        cameraStatus={ws.cameraStatus}
        telemetry={ws.snapshot.connection.telemetry ?? null}
        transferState={ws.transferState}
        transferProgress={ws.transferProgress}
        webcamStatus={ws.webcamStatus}
        onOpenShortcuts={() => setShortcutsOpen(true)}
        onNavigate={ws.onNavigate}
      />

      <ShortcutsReferenceDialog
        open={shortcutsOpen}
        onClose={() => setShortcutsOpen(false)}
      />

      <ConfirmDialog
        open={ws.confirmClearLogsOpen}
        title="Clear diagnostic logs?"
        message="This will remove all diagnostic entries stored in memory for the current session."
        confirmLabel="Clear Logs"
        destructive
        onCancel={() => ws.setConfirmClearLogsOpen(false)}
        onConfirm={() => void ws.onConfirmClearLogs()}
      />
    </div>
  );
}

function App() {
  const isCleanFeedPopout =
    typeof window !== "undefined" &&
    new URLSearchParams(window.location.search).get("mode") === "cleanfeed";

  if (isCleanFeedPopout) {
    return <CleanFeedWindow />;
  }

  return (
    <WorkstationProvider>
      <AppShell />
    </WorkstationProvider>
  );
}

export default App;
