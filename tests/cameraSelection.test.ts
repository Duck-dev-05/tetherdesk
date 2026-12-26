import { describe, it } from "node:test";
import assert from "node:assert/strict";
import {
  INACTIVE_COMPARE_STATE,
  appendTransferredMediaItem,
  applyPointerDeltaToNormalizedPan,
  canSelectCameraDevice,
  computeMaxPanPixels,
  deriveCameraStatus,
  deriveHomeViewModel,
  enterCompareMode,
  evaluateCameraInventory,
  exitCompareMode,
  filterMeaningfulActivities,
  formatUserFacingError,
  getCleanDeviceDisplayName,
  getDeviceDisambiguator,
  normalizedPanToPixels,
  reconcileCameraSelection,
  reconcileCompareMode,
  resolveSelectedDevice,
  selectCompareCandidate,
  setCompareReference,
  shouldAutoNavigateToStudio,
  stackRawJpegMediaItems,
  stepCompareCandidate,
  transferredPhotoToMediaItem,
} from "../src/services/cameraSelection.ts";
import {
  INITIAL_CORE_SNAPSHOT,
  UNKNOWN_CAPABILITIES,
  applyCoreEvent,
} from "../src/services/cameraService.ts";
import type {
  ActivityEvent,
  CameraDevice,
  CameraError,
  CoreEventEnvelope,
  CoreSnapshot,
} from "../src/types/camera.ts";

function makeSnapshot(overrides: Partial<CoreSnapshot> = {}): CoreSnapshot {
  return {
    ...INITIAL_CORE_SNAPSHOT,
    sequence: 1,
    connection: {
      ...INITIAL_CORE_SNAPSHOT.connection,
      capabilities: { ...UNKNOWN_CAPABILITIES },
      ...(overrides.connection ?? {}),
    },
    ...overrides,
  };
}

function makeError(overrides: Partial<CameraError> = {}): CameraError {
  return {
    scope: "connection",
    code: "CONNECTION_FAILED",
    title: "Connection failed",
    whatHappened: "Could not connect to camera.",
    userActionNeeded: true,
    recoverable: true,
    recommendedAction: "Check the USB cable and try again.",
    technicalDetail: "raw diagnostic trace",
    ...overrides,
  };
}

function makeDevice(overrides: Partial<CameraDevice> = {}): CameraDevice {
  return {
    id: "usb:04B0:0423:sn:D5000-001",
    displayName: "Nikon D5000",
    manufacturer: "Nikon Corporation",
    model: "Nikon D5000",
    serialNumber: "D5000-001",
    connectionInterface: "USB",
    identificationStatus: "Identified as Nikon D5000 (USB)",
    compatibility: "supported",
    compatibilityReason: "Supported target camera (Nikon D5000).",
    transportDiagnostics: {
      transportKind: "usb",
      endpointSummary: "Bus 1, Addr 2 (0x04B0:0x0423)",
      metadata: {
        busNumber: "1",
        deviceAddress: "2",
        vendorId: "0x04B0",
        productId: "0x0423",
      },
    },
    ...overrides,
  };
}

const d5000A = makeDevice({
  id: "usb:04B0:0423:sn:D5000-A",
  displayName: "Nikon D5000 A",
  serialNumber: "D5000-A",
});

const d5000B = makeDevice({
  id: "usb:04B0:0423:sn:D5000-B",
  displayName: "Nikon D5000 B",
  serialNumber: "D5000-B",
});

const unsupportedCanon = makeDevice({
  id: "usb:04A9:3210:sn:EOS-1",
  displayName: "Canon EOS 80D",
  manufacturer: "Canon Inc.",
  model: "Canon EOS 80D",
  serialNumber: "EOS-1",
  compatibility: "unsupported",
  compatibilityReason: "Canon EOS 80D is not supported.",
  transportDiagnostics: {
    transportKind: "usb",
    endpointSummary: "Bus 1, Addr 4 (0x04A9:0x3210)",
    metadata: { vendorId: "0x04A9", productId: "0x3210" },
  },
});

const unknownImaging = makeDevice({
  id: "usb:001:005:1234:9999",
  displayName: "Unknown Imaging Device",
  manufacturer: null,
  model: null,
  serialNumber: null,
  compatibility: "unknown",
  compatibilityReason: "Could not identify camera model.",
  transportDiagnostics: {
    transportKind: "usb",
    endpointSummary: "Bus 1, Addr 5 (0x1234:0x9999)",
    metadata: { vendorId: "0x1234", productId: "0x9999" },
  },
});

describe("Multi-Camera Inventory & Ambiguity Rules (Section 5)", () => {
  it("Case 1: Exactly one supported camera is unambiguous", () => {
    const inv = evaluateCameraInventory([d5000A]);
    assert.equal(inv.isUnambiguousSingleSupported, true);
    assert.equal(inv.soleSupportedCandidate?.id, d5000A.id);
    assert.equal(inv.isAmbiguous, false);
  });

  it("Case 2: Multiple supported cameras are ambiguous regardless of discovery order", () => {
    const invAB = evaluateCameraInventory([d5000A, d5000B]);
    const invBA = evaluateCameraInventory([d5000B, d5000A]);
    for (const inv of [invAB, invBA]) {
      assert.equal(inv.isUnambiguousSingleSupported, false);
      assert.equal(inv.soleSupportedCandidate, null);
      assert.equal(inv.isAmbiguous, true);
      assert.equal(inv.supported.length, 2);
    }
  });

  it("Case 3: One supported + one unsupported is ambiguous", () => {
    const inv = evaluateCameraInventory([d5000A, unsupportedCanon]);
    assert.equal(inv.isUnambiguousSingleSupported, false);
    assert.equal(inv.isAmbiguous, true);
    assert.equal(inv.supported.length, 1);
    assert.equal(inv.unsupported.length, 1);
  });

  it("Case 4: One supported + one unknown is ambiguous", () => {
    const inv = evaluateCameraInventory([d5000A, unknownImaging]);
    assert.equal(inv.isUnambiguousSingleSupported, false);
    assert.equal(inv.isAmbiguous, true);
    assert.equal(inv.unknown.length, 1);
  });

  it("Cases 5, 6, 8: Unsupported-only, unknown-only, or empty have no sole supported candidate", () => {
    for (const list of [[unsupportedCanon], [unknownImaging], []]) {
      const inv = evaluateCameraInventory(list);
      assert.equal(inv.isUnambiguousSingleSupported, false);
      assert.equal(inv.soleSupportedCandidate, null);
    }
  });

  it("Flags identity ambiguity when two devices share VID/PID without serial numbers", () => {
    const noSn1 = makeDevice({ id: "usb:001:002:04B0:0423", serialNumber: null });
    const noSn2 = makeDevice({ id: "usb:001:003:04B0:0423", serialNumber: null });
    const inv = evaluateCameraInventory([noSn1, noSn2]);
    assert.equal(inv.hasIdentityAmbiguity, true);
    assert.equal(inv.isAmbiguous, true);
  });
});

describe("Camera Selection Management (Section 6)", () => {
  it("Allows selecting supported devices and forbids unsupported/unknown devices", () => {
    assert.equal(canSelectCameraDevice(d5000A), true);
    assert.equal(canSelectCameraDevice(unsupportedCanon), false);
    assert.equal(canSelectCameraDevice(unknownImaging), false);
  });

  it("Preserves explicit selection when another camera is plugged in", () => {
    const res = reconcileCameraSelection(d5000A.id, [d5000A, d5000B]);
    assert.equal(res.nextSelectedId, d5000A.id);
    assert.equal(res.invalidated, false);
  });

  it("Invalidates selection and NEVER silently switches when selected camera is unplugged", () => {
    const res = reconcileCameraSelection(d5000A.id, [d5000B]);
    assert.equal(res.nextSelectedId, null);
    assert.equal(res.invalidated, true);
  });

  it("Never auto-selects when multiple cameras are present and nothing was selected", () => {
    const res = reconcileCameraSelection(null, [d5000A, d5000B]);
    assert.equal(res.nextSelectedId, null);
    assert.equal(res.autoSelectedSoleCandidate, false);
  });

  it("Auto-sets sole supported candidate when exactly one supported camera is present", () => {
    const res = reconcileCameraSelection(null, [d5000A]);
    assert.equal(res.nextSelectedId, d5000A.id);
    assert.equal(res.autoSelectedSoleCandidate, true);
  });

  it("Resolves active connected device first, then selected device", () => {
    assert.equal(resolveSelectedDevice(d5000A.id, [d5000A, d5000B], d5000B)?.id, d5000B.id);
    assert.equal(resolveSelectedDevice(d5000A.id, [d5000A, d5000B], null)?.id, d5000A.id);
    assert.equal(resolveSelectedDevice(null, [d5000A, d5000B], null), null);
  });
});

describe("Automatic Default Studio Navigation Rules (Section 7)", () => {
  it("Auto-navigates to Studio from Home or Camera on genuine arrival of sole supported camera", () => {
    for (const activeNav of ["home", "camera"] as const) {
      const target = shouldAutoNavigateToStudio({
        addedIds: [d5000A.id],
        devices: [d5000A],
        activeNav,
        settingsOpen: false,
        isBusy: false,
        lastAutoNavigatedDeviceId: null,
        dismissedAutoStudioDeviceId: null,
      });
      assert.equal(target, d5000A.id);
    }
  });

  it("Does NOT navigate when Studio is already open, or when Webcam or Media is active", () => {
    for (const activeNav of ["studio", "webcam", "media"] as const) {
      const target = shouldAutoNavigateToStudio({
        addedIds: [d5000A.id],
        devices: [d5000A],
        activeNav,
        settingsOpen: false,
        isBusy: false,
        lastAutoNavigatedDeviceId: null,
        dismissedAutoStudioDeviceId: null,
      });
      assert.equal(target, null);
    }
  });

  it("Does NOT navigate when Preferences is open or another operation is in progress", () => {
    assert.equal(
      shouldAutoNavigateToStudio({
        addedIds: [d5000A.id],
        devices: [d5000A],
        activeNav: "home",
        settingsOpen: true,
        isBusy: false,
        lastAutoNavigatedDeviceId: null,
        dismissedAutoStudioDeviceId: null,
      }),
      null
    );
    assert.equal(
      shouldAutoNavigateToStudio({
        addedIds: [d5000A.id],
        devices: [d5000A],
        activeNav: "home",
        settingsOpen: false,
        isBusy: true,
        lastAutoNavigatedDeviceId: null,
        dismissedAutoStudioDeviceId: null,
      }),
      null
    );
  });

  it("Does NOT navigate on duplicate arrival, snapshot refresh (no addedIds), or manual dismissal", () => {
    // Snapshot refresh / no addedIds
    assert.equal(
      shouldAutoNavigateToStudio({
        addedIds: [],
        devices: [d5000A],
        activeNav: "home",
        settingsOpen: false,
        isBusy: false,
        lastAutoNavigatedDeviceId: null,
        dismissedAutoStudioDeviceId: null,
      }),
      null
    );
    // Already auto-navigated for this device
    assert.equal(
      shouldAutoNavigateToStudio({
        addedIds: [d5000A.id],
        devices: [d5000A],
        activeNav: "home",
        settingsOpen: false,
        isBusy: false,
        lastAutoNavigatedDeviceId: d5000A.id,
        dismissedAutoStudioDeviceId: null,
      }),
      null
    );
    // User manually navigated away from Studio
    assert.equal(
      shouldAutoNavigateToStudio({
        addedIds: [d5000A.id],
        devices: [d5000A],
        activeNav: "home",
        settingsOpen: false,
        isBusy: false,
        lastAutoNavigatedDeviceId: null,
        dismissedAutoStudioDeviceId: d5000A.id,
      }),
      null
    );
  });

  it("Does NOT navigate when multiple cameras, unsupported, or unknown cameras are present", () => {
    for (const devices of [
      [d5000A, d5000B],
      [d5000A, unsupportedCanon],
      [d5000A, unknownImaging],
      [unsupportedCanon],
      [unknownImaging],
    ]) {
      const target = shouldAutoNavigateToStudio({
        addedIds: [devices[0].id],
        devices,
        activeNav: "home",
        settingsOpen: false,
        isBusy: false,
        lastAutoNavigatedDeviceId: null,
        dismissedAutoStudioDeviceId: null,
      });
      assert.equal(target, null);
    }
  });

  it("Does NOT navigate away from Camera when the user is actively managing devices", () => {
    const target = shouldAutoNavigateToStudio({
      addedIds: [d5000A.id],
      devices: [d5000A],
      activeNav: "camera",
      settingsOpen: false,
      isBusy: false,
      isManagingDevices: true,
      lastAutoNavigatedDeviceId: null,
      dismissedAutoStudioDeviceId: null,
    });
    assert.equal(target, null);
  });
});

describe("Home Page UX & Context-Aware Actions (Part A)", () => {
  it("1. No camera detected shows calm empty state and offline Media access", () => {
    const snap = makeSnapshot({ devices: [] });
    const view = deriveHomeViewModel(snap, null, "no_source", 0);
    assert.equal(view.caseKind, "no_camera");
    assert.equal(view.statusLabel, "No camera detected");
    assert.equal(view.primaryAction, null);
    assert.equal(view.mediaCard.badgeLabel, "Available offline");
    assert.equal(view.webcamCard.badgeLabel, "No video source");
  });

  it("2 & 3. One supported camera detected over USB (PTP disconnected) shows Ready to connect, NOT Connected", () => {
    const snap = makeSnapshot({ devices: [d5000A] });
    const view = deriveHomeViewModel(snap, d5000A, "no_source", 0);
    assert.equal(view.caseKind, "single_supported_ready");
    assert.equal(view.statusLabel, "Ready to connect");
    assert.equal(view.compatibilityLabel, "Supported");
    assert.equal(view.ptpStatusLabel, "Not connected");
    assert.equal(view.primaryAction?.label, "Open Studio");
    assert.equal(view.primaryAction?.destination, "studio");
    assert.notEqual(view.statusLabel, "Connected");
  });

  it("4. One supported camera with verified PTP connection shows Connected", () => {
    const snap = makeSnapshot({
      devices: [d5000A],
      connection: {
        state: "connected",
        activeDevice: d5000A,
        session: {
          sessionId: "ptp-1",
          backendId: "hardware",
          deviceId: d5000A.id,
          openedAtMs: 1000,
          statusSummary: "Active",
        },
        deviceInfo: null,
        capabilities: {
          ...UNKNOWN_CAPABILITIES,
          tetheredTransfer: "supported",
        },
        lastError: null,
        unexpectedDisconnect: false,
      },
    });
    const view = deriveHomeViewModel(snap, d5000A, "no_source", 2);
    assert.equal(view.caseKind, "single_supported_connected");
    assert.equal(view.statusLabel, "Connected");
    assert.equal(view.ptpStatusLabel, "Connected");
    assert.equal(view.primaryAction?.destination, "studio");
    assert.equal(view.webcamCard.badgeLabel, "No video source");
    assert.equal(view.mediaCard.badgeLabel, "2 photos");
  });

  it("5. Unsupported camera shows Not supported and directs to Camera details, not Studio", () => {
    const snap = makeSnapshot({ devices: [unsupportedCanon] });
    const view = deriveHomeViewModel(snap, null, "no_source", 0);
    assert.equal(view.caseKind, "unsupported");
    assert.equal(view.statusLabel, "Not supported");
    assert.equal(view.primaryAction?.destination, "camera");
  });

  it("6. Unknown camera shows Compatibility unknown and never assumes support", () => {
    const snap = makeSnapshot({ devices: [unknownImaging] });
    const view = deriveHomeViewModel(snap, null, "no_source", 0);
    assert.equal(view.caseKind, "unknown");
    assert.equal(view.statusLabel, "Compatibility unknown");
    assert.equal(view.primaryAction?.destination, "camera");
  });

  it("7, 8, 9. Multiple cameras (supported+supported, supported+unsupported, supported+unknown) require explicit selection", () => {
    for (const devices of [
      [d5000A, d5000B],
      [d5000A, unsupportedCanon],
      [d5000A, unknownImaging],
    ]) {
      const snap = makeSnapshot({ devices });
      const view = deriveHomeViewModel(snap, null, "no_source", 0);
      assert.equal(view.caseKind, "multiple_cameras");
      assert.equal(view.statusLabel, "Select a camera");
      assert.equal(view.primaryAction?.destination, "camera");
    }
  });

  it("10 & 11. Camera disconnected while Home is open, then reconnected without auto-PTP", () => {
    const disconnectedSnap = makeSnapshot({
      devices: [],
      connection: {
        ...INITIAL_CORE_SNAPSHOT.connection,
        state: "disconnected",
        unexpectedDisconnect: true,
      },
    });
    const disconnectedView = deriveHomeViewModel(
      disconnectedSnap,
      null,
      "no_source",
      0
    );
    assert.equal(disconnectedView.caseKind, "disconnected");
    assert.equal(disconnectedView.statusLabel, "Camera disconnected");

    const reconnectedSnap = makeSnapshot({
      sequence: 2,
      devices: [d5000A],
      connection: {
        ...INITIAL_CORE_SNAPSHOT.connection,
        state: "disconnected",
        unexpectedDisconnect: false,
      },
    });
    const reconnectedView = deriveHomeViewModel(
      reconnectedSnap,
      d5000A,
      "no_source",
      0
    );
    assert.equal(reconnectedView.caseKind, "single_supported_ready");
    assert.equal(reconnectedView.statusLabel, "Ready to connect");
    assert.equal(reconnectedView.ptpStatusLabel, "Not connected");
  });

  it("12. Recent activity deduplicates consecutive identical entries and caps length", () => {
    const items: ActivityEvent[] = [
      { id: "1", timestamp: "10:00", kind: "connection", level: "info", title: "Camera detected", detail: "Nikon D5000" },
      { id: "2", timestamp: "10:00", kind: "connection", level: "info", title: "Camera detected", detail: "Nikon D5000" },
      { id: "3", timestamp: "10:01", kind: "connection", level: "warning", title: "Camera disconnected", detail: "USB camera was unplugged." },
      { id: "4", timestamp: "10:02", kind: "transfer", level: "success", title: "Transferred DSC_0001.NEF", detail: "Saved to Media." },
      { id: "5", timestamp: "10:03", kind: "connection", level: "error", title: "Connection timed out", detail: "Could not connect." },
    ];
    const filtered = filterMeaningfulActivities(items, 3);
    assert.equal(filtered.length, 3);
    assert.equal(filtered[0].id, "1");
    assert.equal(filtered[1].id, "3");
    assert.equal(filtered[2].id, "4");
  });

  it("14. Compatibility update after identification immediately updates Home view model", () => {
    const initial = makeSnapshot({ sequence: 1, devices: [unknownImaging] });
    assert.equal(
      deriveHomeViewModel(initial, null, "no_source", 0).statusLabel,
      "Compatibility unknown"
    );

    const identified: CameraDevice = {
      ...unknownImaging,
      displayName: "Nikon D5000",
      compatibility: "supported",
    };
    const { snapshot: updated } = applyCoreEvent(initial, {
      sequence: 2,
      timestampMs: 2000,
      event: {
        type: "devicesUpdated",
        devices: [identified],
        addedIds: [],
        removedIds: [],
        activityStatus: "Found 1 camera",
      },
    });
    const view = deriveHomeViewModel(updated, identified, "no_source", 0);
    assert.equal(view.statusLabel, "Ready to connect");
    assert.equal(view.compatibilityLabel, "Supported");
  });

  it("15. PTP connection failure shows friendly error without raw protocol codes", () => {
    const snap = makeSnapshot({
      devices: [d5000A],
      connection: {
        ...INITIAL_CORE_SNAPSHOT.connection,
        state: "error",
        lastError: makeError({
          code: "PTP_SESSION_OPEN_TIMEOUT",
          whatHappened: "PTP_SESSION_OPEN_TIMEOUT",
        }),
      },
    });
    const view = deriveHomeViewModel(snap, d5000A, "no_source", 0);
    assert.equal(view.caseKind, "interrupted");
    assert.equal(
      view.error?.message,
      "Could not connect to the camera. Check the USB connection and try again."
    );
    assert.ok(!view.message.includes("PTP_SESSION_OPEN_TIMEOUT"));
  });
});

describe("Camera Page Device Presentation & Edge Cases (Part B)", () => {
  it("Strips raw USB VID/PID hex identifiers from normal device display names", () => {
    const rawUnknown = makeDevice({
      id: "usb:001:005:1234:9999",
      displayName: "Unknown Imaging Device (0x1234:0x9999)",
      compatibility: "unknown",
    });
    assert.equal(getCleanDeviceDisplayName(rawUnknown), "Unknown Imaging Device");
  });

  it("Distinguishes same-model devices by serial number or conservative unverified label", () => {
    const sameModelA = makeDevice({
      id: "usb:04B0:0423:sn:1111",
      displayName: "Nikon D5000",
      serialNumber: "1111",
    });
    const sameModelB = makeDevice({
      id: "usb:04B0:0423:sn:2222",
      displayName: "Nikon D5000",
      serialNumber: "2222",
    });
    assert.equal(
      getDeviceDisambiguator(sameModelA, [sameModelA, sameModelB]),
      "Serial 1111"
    );
    assert.equal(
      getDeviceDisambiguator(sameModelB, [sameModelA, sameModelB]),
      "Serial 2222"
    );

    const noSnA = makeDevice({
      id: "usb:001:002:04B0:0423",
      displayName: "Nikon D5000",
      serialNumber: null,
    });
    const noSnB = makeDevice({
      id: "usb:001:003:04B0:0423",
      displayName: "Nikon D5000",
      serialNumber: null,
    });
    assert.equal(
      getDeviceDisambiguator(noSnA, [noSnA, noSnB]),
      "Device 1 · Identity not verified"
    );
    assert.equal(
      getDeviceDisambiguator(noSnB, [noSnA, noSnB]),
      "Device 2 · Identity not verified"
    );
  });

  it("Selected camera replaced by a different physical device invalidates original selection", () => {
    const res = reconcileCameraSelection(d5000A.id, [d5000B]);
    assert.equal(res.invalidated, true);
    assert.equal(res.nextSelectedId, null);
  });

  it("Device compatibility changing to unsupported invalidates prior selection", () => {
    const downgraded: CameraDevice = {
      ...d5000A,
      compatibility: "unsupported",
    };
    const res = reconcileCameraSelection(d5000A.id, [downgraded]);
    assert.equal(res.invalidated, true);
    assert.equal(res.nextSelectedId, null);
  });

  it("Manual rescan while session is active preserves active connected device", () => {
    const res = reconcileCameraSelection(d5000A.id, [d5000A]);
    assert.equal(res.nextSelectedId, d5000A.id);
    assert.equal(res.invalidated, false);
    assert.equal(
      resolveSelectedDevice(d5000A.id, [d5000A], d5000A)?.id,
      d5000A.id
    );
  });
});

describe("Connection Lifecycle, Errors & Event Synchronization (Parts C & E)", () => {
  it("Distinguishes USB detection from PTP connection in deriveCameraStatus", () => {
    const usbOnly = deriveCameraStatus(makeSnapshot({ devices: [d5000A] }), d5000A);
    assert.equal(usbOnly.isUsbDetected, true);
    assert.equal(usbOnly.isPtpConnected, false);
    assert.equal(usbOnly.label, "Ready to connect");

    const ptpConnected = deriveCameraStatus(
      makeSnapshot({
        devices: [d5000A],
        connection: {
          ...INITIAL_CORE_SNAPSHOT.connection,
          state: "connected",
          activeDevice: d5000A,
        },
      }),
      d5000A
    );
    assert.equal(ptpConnected.isUsbDetected, true);
    assert.equal(ptpConnected.isPtpConnected, true);
    assert.equal(ptpConnected.label, "Connected");
  });

  it("Translates technical errors (busy, disconnected, timeout, cancelled) into user-friendly text", () => {
    const busy = formatUserFacingError(makeError({ code: "PTP_E_DEVICE_BUSY" }));
    assert.equal(busy?.message, "Camera is being used by another application.");
    assert.equal(busy?.isDeviceBusy, true);

    const disc = formatUserFacingError(makeError({ code: "USB_DEVICE_DISCONNECTED" }));
    assert.equal(disc?.message, "Camera disconnected. Reconnect it to continue.");

    const timeout = formatUserFacingError(makeError({ code: "PTP_SESSION_OPEN_TIMEOUT" }));
    assert.equal(
      timeout?.message,
      "Could not connect to the camera. Check the USB connection and try again."
    );

    const cancelled = formatUserFacingError(makeError({ code: "OPERATION_CANCELLED" }));
    assert.equal(cancelled?.message, "The connection attempt was cancelled.");

    const busyStatus = deriveCameraStatus(
      makeSnapshot({
        devices: [d5000A],
        connection: {
          ...INITIAL_CORE_SNAPSHOT.connection,
          state: "error",
          lastError: makeError({ code: "PTP_E_DEVICE_BUSY" }),
        },
      }),
      d5000A
    );
    assert.equal(busyStatus.label, "Camera is being used by another application");
  });

  it("Handles stale events, out-of-order gaps, deviceInfoUpdated, and snapshotRecoveryRequired", () => {
    const base = makeSnapshot({ sequence: 5, devices: [d5000A] });

    // Stale / duplicate sequence ignored
    const staleEnv: CoreEventEnvelope = {
      sequence: 5,
      timestampMs: 1000,
      event: {
        type: "devicesUpdated",
        devices: [],
        addedIds: [],
        removedIds: [d5000A.id],
        activityStatus: "No camera detected",
      },
    };
    const staleResult = applyCoreEvent(base, staleEnv);
    assert.equal(staleResult.needsRecovery, false);
    assert.equal(staleResult.snapshot.devices.length, 1);

    // Out-of-order / sequence gap triggers recovery
    const gapEnv: CoreEventEnvelope = {
      sequence: 8,
      timestampMs: 1001,
      event: {
        type: "devicesUpdated",
        devices: [],
        addedIds: [],
        removedIds: [],
        activityStatus: "Gap",
      },
    };
    const gapResult = applyCoreEvent(base, gapEnv);
    assert.equal(gapResult.needsRecovery, true);

    // Explicit snapshotRecoveryRequired triggers recovery
    const recoveryResult = applyCoreEvent(base, {
      sequence: 6,
      timestampMs: 1002,
      event: { type: "snapshotRecoveryRequired", reason: "channel lag" },
    });
    assert.equal(recoveryResult.needsRecovery, true);

    // Valid next deviceInfoUpdated applies cleanly
    const infoResult = applyCoreEvent(base, {
      sequence: 6,
      timestampMs: 1003,
      event: {
        type: "deviceInfoUpdated",
        deviceInfo: {
          manufacturer: "Nikon Corporation",
          model: "Nikon D5000",
          serialNumber: "D5000-A",
          firmwareVersion: "1.00",
          verifiedByDevice: true,
          retrievedAtMs: 1003,
          transportDiagnostics: null,
        },
        activityStatus: "Device info loaded",
      },
    });
    assert.equal(infoResult.needsRecovery, false);
    assert.equal(infoResult.snapshot.connection.deviceInfo?.firmwareVersion, "1.00");
  });

  it("Session cleanup on removal during connection/active session resets state and requires manual reconnect", () => {
    const connected = makeSnapshot({
      sequence: 10,
      devices: [d5000A],
      connection: {
        state: "connected",
        activeDevice: d5000A,
        session: {
          sessionId: "s-1",
          backendId: "hardware",
          deviceId: d5000A.id,
          openedAtMs: 100,
          statusSummary: "Active",
        },
        deviceInfo: null,
        capabilities: { ...UNKNOWN_CAPABILITIES, tetheredTransfer: "supported" },
        lastError: null,
        unexpectedDisconnect: false,
      },
    });

    const afterState = applyCoreEvent(connected, {
      sequence: 11,
      timestampMs: 200,
      event: {
        type: "stateChanged",
        connection: {
          state: "disconnected",
          activeDevice: null,
          session: null,
          deviceInfo: null,
          capabilities: { ...UNKNOWN_CAPABILITIES },
          lastError: null,
          unexpectedDisconnect: true,
        },
        activityStatus: "Camera disconnected unexpectedly",
      },
    }).snapshot;

    const afterRemoval = applyCoreEvent(afterState, {
      sequence: 12,
      timestampMs: 201,
      event: {
        type: "devicesUpdated",
        devices: [],
        addedIds: [],
        removedIds: [d5000A.id],
        activityStatus: "No camera detected",
      },
    }).snapshot;

    assert.equal(afterRemoval.connection.session, null);
    assert.equal(afterRemoval.connection.activeDevice, null);
    assert.equal(afterRemoval.connection.capabilities.tetheredTransfer, "unknown");
    assert.equal(
      deriveCameraStatus(afterRemoval, null).label,
      "Camera disconnected"
    );

    // Reconnect event arrives -> stays disconnected (no automatic PTP)
    const afterReconnect = applyCoreEvent(afterRemoval, {
      sequence: 13,
      timestampMs: 300,
      event: {
        type: "devicesUpdated",
        devices: [d5000A],
        addedIds: [d5000A.id],
        removedIds: [],
        activityStatus: "Found 1 camera",
      },
    }).snapshot;

    assert.equal(afterReconnect.connection.state, "disconnected");
    assert.equal(afterReconnect.connection.session, null);
    assert.equal(
      deriveCameraStatus(afterReconnect, d5000A).isPtpConnected,
      false
    );
  });
});

describe("Studio Physical Capture Transfer & Deduplication", () => {
  it("Converts verified TransferredPhoto without inventing unverified exposure metadata", () => {
    const item = transferredPhotoToMediaItem({
      id: "ptp:00010001:0000002A:1234",
      storageId: 0x00010001,
      objectHandle: 0x2a,
      filename: "DSC_0042.NEF",
      filePath: "C:\\Users\\Admin\\Pictures\\TetherDesk\\Captures\\DSC_0042.NEF",
      previewDataUrl: "data:image/jpeg;base64,/9j/4AAQ",
      format: "NEF",
      fileSizeBytes: 11_800_000,
      width: 4288,
      height: 2848,
      capturedAt: "2026-12-25 16:15:00",
      cameraModel: "Nikon D5000",
      isSimulated: false,
    });

    assert.equal(item.filename, "DSC_0042.NEF");
    assert.equal(item.format, "NEF");
    assert.equal(item.dimensions, "4288 × 2848");
    assert.equal(item.previewUrl, "data:image/jpeg;base64,/9j/4AAQ");
    assert.equal(item.shutterSpeed, "—");
    assert.equal(item.aperture, "—");
    assert.equal(item.iso, "—");
    assert.equal(item.lens, "Not reported");
    assert.equal(item.isSimulated, false);
  });

  it("Prevents duplicate filmstrip entries and duplicate shot counts by ID or (storageId, objectHandle)", () => {
    const first = transferredPhotoToMediaItem({
      id: "ptp:1:42:100",
      storageId: 1,
      objectHandle: 42,
      filename: "DSC_0042.JPG",
      filePath: "C:\\Captures\\DSC_0042.JPG",
      previewDataUrl: null,
      format: "JPEG",
      fileSizeBytes: 2_400_000,
      width: null,
      height: null,
      capturedAt: null,
      cameraModel: "Nikon D5000",
      isSimulated: false,
    });
    const dupHandle = { ...first, id: "ptp:1:42:200" };

    const r1 = appendTransferredMediaItem([], first);
    assert.equal(r1.added, true);
    assert.equal(r1.items.length, 1);

    const r2 = appendTransferredMediaItem(r1.items, dupHandle);
    assert.equal(r2.added, false);
    assert.equal(r2.items.length, 1);
  });

  it("Maps real EXIF fields and custom session folder from TransferredPhoto", () => {
    const item = transferredPhotoToMediaItem({
      id: "wpd:99:100",
      storageId: 1,
      objectHandle: 99,
      filename: "DSC_0099.NEF",
      filePath: "C:\\Captures\\Portraits\\DSC_0099.NEF",
      folder: "Portraits",
      previewDataUrl: "data:image/jpeg;base64,/9j/4AAQ",
      format: "NEF",
      fileSizeBytes: 11_500_000,
      width: 4288,
      height: 2848,
      capturedAt: "2026-12-26 08:15:00",
      cameraModel: "NIKON D5000",
      shutterSpeed: "1/250s",
      aperture: "f/2.8",
      iso: "ISO 400",
      focalLength: "35mm",
      lensModel: "AF-S DX 35mm f/1.8G",
      isSimulated: false,
    });

    assert.equal(item.folder, "Portraits");
    assert.equal(item.shutterSpeed, "1/250s");
    assert.equal(item.aperture, "f/2.8");
    assert.equal(item.iso, "ISO 400");
    assert.equal(item.focalLength, "35mm");
    assert.equal(item.lens, "AF-S DX 35mm f/1.8G");
  });

  it("Stacks matching RAW+JPEG pairs into a single Studio filmstrip entry and preserves unstacked mode", () => {
    const nef = transferredPhotoToMediaItem({
      id: "disk:DSC_0008.NEF",
      storageId: 1,
      objectHandle: 10,
      filename: "DSC_0008.NEF",
      filePath: "C:\\Captures\\DSC_0008.NEF",
      previewDataUrl: "data:image/jpeg;base64,NEFTHUMB",
      format: "NEF",
      fileSizeBytes: 11_800_000,
      width: 4288,
      height: 2848,
      capturedAt: "2026-12-26 08:20:00",
      cameraModel: "Nikon D5000",
      shutterSpeed: "1/160s",
      aperture: "f/2.0",
      iso: "ISO 200",
      isSimulated: false,
    });
    const jpg = transferredPhotoToMediaItem({
      id: "disk:DSC_0008.JPG",
      storageId: 1,
      objectHandle: 11,
      filename: "DSC_0008.JPG",
      filePath: "C:\\Captures\\DSC_0008.JPG",
      previewDataUrl: "data:image/jpeg;base64,JPGFULL",
      format: "JPEG",
      fileSizeBytes: 4_100_000,
      width: 4288,
      height: 2848,
      capturedAt: "2026-12-26 08:20:00",
      cameraModel: "Nikon D5000",
      isSimulated: false,
    });
    nef.flagged = true;
    jpg.rating = 4;

    const stacked = stackRawJpegMediaItems([nef, jpg], true);
    assert.equal(stacked.length, 1);
    assert.equal(stacked[0].isStacked, true);
    assert.equal(stacked[0].badgeLabel, "RAW+JPG");
    assert.deepEqual(stacked[0].memberIds, [nef.id, jpg.id]);
    assert.equal(stacked[0].primary.flagged, true);
    assert.equal(stacked[0].primary.rating, 4);
    assert.equal(stacked[0].primary.shutterSpeed, "1/160s");

    const unstacked = stackRawJpegMediaItems([nef, jpg], false);
    assert.equal(unstacked.length, 2);
    assert.equal(unstacked[0].isStacked, false);
  });
});

describe("Studio Side-by-Side Compare Mode (2-Up Loupe)", () => {
  function makeEntryList(count: number) {
    const items = Array.from({ length: count }, (_, i) =>
      transferredPhotoToMediaItem({
        id: `disk:DSC_${String(i + 1).padStart(4, "0")}.JPG`,
        storageId: 1,
        objectHandle: i + 1,
        filename: `DSC_${String(i + 1).padStart(4, "0")}.JPG`,
        filePath: `C:\\Captures\\DSC_${String(i + 1).padStart(4, "0")}.JPG`,
        previewDataUrl: null,
        format: "JPEG",
        fileSizeBytes: 3_000_000,
        width: 4288,
        height: 2848,
        capturedAt: "2026-12-26 09:00:00",
        cameraModel: "Nikon D5000",
        isSimulated: false,
      })
    );
    return stackRawJpegMediaItems(items, true);
  }

  it("Enters with pinned Reference and adjacent Candidate, then restores original selection on exit", () => {
    const entries = makeEntryList(4);
    const entered = enterCompareMode(entries, entries[1].primary.id);

    assert.equal(entered.active, true);
    assert.equal(entered.referenceId, entries[1].primary.id);
    assert.equal(entered.candidateId, entries[2].primary.id);
    assert.equal(entered.originalSelectedId, entries[1].primary.id);
    assert.notEqual(entered.referenceId, entered.candidateId);

    // Navigate Candidate forward, then exit — Reference stays pinned & original selection is restored
    const stepped = stepCompareCandidate(entered, entries, 1);
    assert.equal(stepped.referenceId, entries[1].primary.id);
    assert.equal(stepped.candidateId, entries[3].primary.id);

    const exited = exitCompareMode(stepped);
    assert.deepEqual(exited.nextState, INACTIVE_COMPARE_STATE);
    assert.equal(exited.restoreSelectedId, entries[1].primary.id);
  });

  it("Handles single-photo libraries without inventing placeholders and prevents Ref === Cand", () => {
    const single = makeEntryList(1);
    const entered = enterCompareMode(single, single[0].primary.id);
    assert.equal(entered.active, true);
    assert.equal(entered.referenceId, single[0].primary.id);
    assert.equal(entered.candidateId, null);

    // Selecting the Reference as Candidate focuses Reference without setting Candidate === Reference
    const entries = makeEntryList(3);
    const twoUp = enterCompareMode(entries, entries[0].primary.id);
    const clickedRef = selectCompareCandidate(
      twoUp,
      entries,
      entries[0].primary.id
    );
    assert.equal(clickedRef.referenceId, entries[0].primary.id);
    assert.equal(clickedRef.candidateId, entries[1].primary.id);
    assert.equal(clickedRef.activeSide, "reference");
  });

  it("Swaps Reference and Candidate cleanly when Pin as Reference is used", () => {
    const entries = makeEntryList(3);
    const entered = enterCompareMode(entries, entries[0].primary.id);
    assert.equal(entered.referenceId, entries[0].primary.id);
    assert.equal(entered.candidateId, entries[1].primary.id);

    const swapped = setCompareReference(entered, entries, entries[1].primary.id);
    assert.equal(swapped.referenceId, entries[1].primary.id);
    assert.equal(swapped.candidateId, entries[0].primary.id);
  });

  it("Reconciles deleted Candidate with next valid photo and exits safely when Reference is deleted", () => {
    const entries = makeEntryList(3);
    const entered = enterCompareMode(entries, entries[0].primary.id);
    assert.equal(entered.candidateId, entries[1].primary.id);

    // Delete Candidate (entries[1]) -> auto-selects entries[2]
    const withoutCand = [entries[0], entries[2]];
    const r1 = reconcileCompareMode(entered, withoutCand);
    assert.equal(r1.referenceMissing, false);
    assert.equal(r1.nextState.active, true);
    assert.equal(r1.nextState.referenceId, entries[0].primary.id);
    assert.equal(r1.nextState.candidateId, entries[2].primary.id);

    // Delete Reference (entries[0]) -> exits Compare Mode safely and signals referenceMissing
    const withoutRef = [entries[2]];
    const r2 = reconcileCompareMode(r1.nextState, withoutRef);
    assert.equal(r2.referenceMissing, true);
    assert.equal(r2.nextState.active, false);
  });

  it("Synchronizes normalized zoom/pan cleanly across landscape and portrait images with clamping", () => {
    const landscapeGeom = {
      containerWidth: 500,
      containerHeight: 400,
      imageWidth: 4288,
      imageHeight: 2848,
      scale: 2,
      fitMode: "zoom" as const,
    };
    const portraitGeom = {
      containerWidth: 500,
      containerHeight: 400,
      imageWidth: 2848,
      imageHeight: 4288,
      scale: 2,
      fitMode: "zoom" as const,
    };

    // Dragging on landscape computes clamped normalized pan in [-1, 1]
    const nextPan = applyPointerDeltaToNormalizedPan(
      { x: 0, y: 0 },
      5000,
      -5000,
      landscapeGeom
    );
    assert.equal(nextPan.x, 1);
    assert.equal(nextPan.y, -1);

    // Each panel translates strictly within its own max pan bounds
    const lBounds = computeMaxPanPixels(landscapeGeom);
    const pBounds = computeMaxPanPixels(portraitGeom);
    const lPx = normalizedPanToPixels(nextPan, landscapeGeom);
    const pPx = normalizedPanToPixels(nextPan, portraitGeom);

    assert.equal(lPx.tx, lBounds.maxX);
    assert.equal(lPx.ty, -lBounds.maxY);
    assert.equal(pPx.tx, pBounds.maxX);
    assert.equal(pPx.ty, -pBounds.maxY);

    // Resetting to Fit (scale = 1) resets both panels to (0, 0)
    const fitPx = normalizedPanToPixels(nextPan, { ...landscapeGeom, scale: 1 });
    assert.deepEqual(fitPx, { tx: 0, ty: 0 });
  });
});
