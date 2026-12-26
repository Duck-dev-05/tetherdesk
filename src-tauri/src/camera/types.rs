use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Six-state authoritative connection lifecycle managed exclusively by CameraCore.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Disconnecting,
    Reconnecting,
    Error,
}

/// Four-state capability representation. Missing information must never be
/// inferred as unsupported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CapabilitySupport {
    Supported,
    Unsupported,
    Unknown,
    Error,
}

/// Explicit compatibility classification for every relevant detected camera device.
/// Kept separate from feature capabilities and connection state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CameraCompatibility {
    Supported,
    Unsupported,
    Unknown,
}

/// Protocol-agnostic camera capability set with independent granular flags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraCapabilities {
    pub ptp_session: CapabilitySupport,
    pub device_info: CapabilitySupport,
    pub storage_enumeration: CapabilitySupport,
    pub object_discovery: CapabilitySupport,
    pub image_retrieval: CapabilitySupport,
    pub physical_shutter_detection: CapabilitySupport,
    pub tethered_transfer: CapabilitySupport,
    pub live_view: CapabilitySupport,
    pub remote_shutter: CapabilitySupport,
    pub video_capture: CapabilitySupport,
    pub battery_level: CapabilitySupport,
    pub storage_info: CapabilitySupport,
}

impl Default for CameraCapabilities {
    fn default() -> Self {
        Self::unknown()
    }
}

impl CameraCapabilities {
    pub fn unknown() -> Self {
        Self {
            ptp_session: CapabilitySupport::Unknown,
            device_info: CapabilitySupport::Unknown,
            storage_enumeration: CapabilitySupport::Unknown,
            object_discovery: CapabilitySupport::Unknown,
            image_retrieval: CapabilitySupport::Unknown,
            physical_shutter_detection: CapabilitySupport::Unknown,
            tethered_transfer: CapabilitySupport::Unknown,
            live_view: CapabilitySupport::Unknown,
            remote_shutter: CapabilitySupport::Unknown,
            video_capture: CapabilitySupport::Unknown,
            battery_level: CapabilitySupport::Unknown,
            storage_info: CapabilitySupport::Unknown,
        }
    }
}

/// Transport-specific diagnostic metadata kept separate from Core domain identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransportDiagnostics {
    pub transport_kind: String,
    pub endpoint_summary: Option<String>,
    pub metadata: BTreeMap<String, String>,
}

/// Discovery-time protocol-agnostic camera representation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraDevice {
    pub id: String,
    pub display_name: String,
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    pub serial_number: Option<String>,
    pub connection_interface: String,
    pub identification_status: String,
    pub compatibility: CameraCompatibility,
    pub compatibility_reason: Option<String>,
    pub transport_diagnostics: Option<TransportDiagnostics>,
}

/// Connection-time device information retrieved from an active session.
/// Kept distinct from discovery-time `CameraDevice` so unverified discovery
/// fields are never confused with session-verified device data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraDeviceInfo {
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    pub serial_number: Option<String>,
    pub firmware_version: Option<String>,
    pub verified_by_device: bool,
    pub retrieved_at_ms: u64,
    pub transport_diagnostics: Option<TransportDiagnostics>,
}

/// Active camera session owned by CameraCore.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraSession {
    pub session_id: String,
    pub backend_id: String,
    pub device_id: String,
    pub opened_at_ms: u64,
    pub status_summary: String,
}

/// Error ownership scope distinguishing connection, operation, and backend failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorScope {
    Connection,
    Operation,
    Backend,
}

/// Structured user-facing and technical error model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraError {
    pub scope: ErrorScope,
    pub code: String,
    pub title: String,
    pub what_happened: String,
    pub user_action_needed: bool,
    pub recoverable: bool,
    pub recommended_action: String,
    pub technical_detail: Option<String>,
}

impl CameraError {
    pub fn connection(
        code: impl Into<String>,
        title: impl Into<String>,
        what_happened: impl Into<String>,
        user_action_needed: bool,
        recommended_action: impl Into<String>,
        technical_detail: Option<String>,
    ) -> Self {
        Self {
            scope: ErrorScope::Connection,
            code: code.into(),
            title: title.into(),
            what_happened: what_happened.into(),
            user_action_needed,
            recoverable: true,
            recommended_action: recommended_action.into(),
            technical_detail,
        }
    }

    pub fn operation(
        code: impl Into<String>,
        title: impl Into<String>,
        what_happened: impl Into<String>,
        user_action_needed: bool,
        recommended_action: impl Into<String>,
        technical_detail: Option<String>,
    ) -> Self {
        Self {
            scope: ErrorScope::Operation,
            code: code.into(),
            title: title.into(),
            what_happened: what_happened.into(),
            user_action_needed,
            recoverable: true,
            recommended_action: recommended_action.into(),
            technical_detail,
        }
    }

    pub fn backend(
        code: impl Into<String>,
        title: impl Into<String>,
        what_happened: impl Into<String>,
        user_action_needed: bool,
        recommended_action: impl Into<String>,
        technical_detail: Option<String>,
    ) -> Self {
        Self {
            scope: ErrorScope::Backend,
            code: code.into(),
            title: title.into(),
            what_happened: what_happened.into(),
            user_action_needed,
            recoverable: true,
            recommended_action: recommended_action.into(),
            technical_detail,
        }
    }

    pub fn with_scope(mut self, scope: ErrorScope) -> Self {
        self.scope = scope;
        self
    }
}

/// Periodic hardware telemetry reported by an active camera session (battery & SD storage).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraTelemetry {
    pub battery_percent: Option<u8>,
    pub storage_free_bytes: Option<u64>,
    pub storage_max_bytes: Option<u64>,
    pub remaining_shots: Option<u32>,
    pub updated_at_ms: u64,
}

/// Authoritative connection model inside CoreSnapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraConnection {
    pub state: ConnectionState,
    pub active_device: Option<CameraDevice>,
    pub session: Option<CameraSession>,
    pub device_info: Option<CameraDeviceInfo>,
    pub capabilities: CameraCapabilities,
    #[serde(default)]
    pub telemetry: Option<CameraTelemetry>,
    pub last_error: Option<CameraError>,
    pub unexpected_disconnect: bool,
    #[serde(default)]
    pub standby_detected: bool,
}

impl Default for CameraConnection {
    fn default() -> Self {
        Self {
            state: ConnectionState::Disconnected,
            active_device: None,
            session: None,
            device_info: None,
            capabilities: CameraCapabilities::unknown(),
            telemetry: None,
            last_error: None,
            unexpected_disconnect: false,
            standby_detected: false,
        }
    }
}

/// Health status reported for a registered camera backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BackendHealth {
    Uninitialized,
    Ready,
    Degraded,
    Unavailable,
}

/// Descriptor for a registered camera backend implementation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackendInfo {
    pub id: String,
    pub display_name: String,
    pub description: String,
    pub is_simulated: bool,
    pub health: BackendHealth,
    pub status_message: Option<String>,
}

/// Kind of asynchronous Core operation currently tracked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OperationKind {
    Initialize,
    Discover,
    Connect,
    Disconnect,
    ReadDeviceInfo,
    SwitchBackend,
    Shutdown,
}

/// Public view of an in-flight Core operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraOperation {
    pub operation_id: u64,
    pub kind: OperationKind,
    pub started_at_ms: u64,
    pub cancellable: bool,
    pub status_message: String,
}

/// Authoritative snapshot of the entire Camera Backend Core state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreSnapshot {
    pub sequence: u64,
    pub active_backend: BackendInfo,
    pub available_backends: Vec<BackendInfo>,
    pub connection: CameraConnection,
    pub devices: Vec<CameraDevice>,
    pub active_operation: Option<CameraOperation>,
    pub activity_status: String,
    pub operation_error: Option<CameraError>,
    pub backend_error: Option<CameraError>,
}

/// Authoritative transfer pipeline status emitted during tethered photo capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransferState {
    Waiting,
    Detected,
    Transferring,
    Saving,
    Completed,
    Failed,
    Disconnected,
}

/// Metadata and local file reference for a verified, saved tethered photograph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferredPhoto {
    pub id: String,
    pub storage_id: u32,
    pub object_handle: u32,
    pub filename: String,
    pub file_path: String,
    pub folder: Option<String>,
    pub preview_path: Option<String>,
    pub preview_data_url: Option<String>,
    pub format: String,
    pub file_size_bytes: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub captured_at: Option<String>,
    pub camera_model: Option<String>,
    pub shutter_speed: Option<String>,
    pub aperture: Option<String>,
    pub iso: Option<String>,
    pub focal_length: Option<String>,
    pub lens_model: Option<String>,
    pub orientation: Option<u16>,
    pub is_simulated: bool,
    #[serde(default)]
    pub storage_warning: Option<String>,
}

/// Canonical Core events emitted strictly by CameraCore after committing state.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum CoreEvent {
    #[serde(rename_all = "camelCase")]
    StateChanged {
        connection: CameraConnection,
        activity_status: String,
    },
    #[serde(rename_all = "camelCase")]
    DevicesUpdated {
        devices: Vec<CameraDevice>,
        added_ids: Vec<String>,
        removed_ids: Vec<String>,
        activity_status: String,
    },
    #[serde(rename_all = "camelCase")]
    OperationStarted {
        operation: CameraOperation,
        activity_status: String,
    },
    #[serde(rename_all = "camelCase")]
    OperationFinished {
        operation_id: u64,
        kind: OperationKind,
        succeeded: bool,
        cancelled: bool,
        activity_status: String,
    },
    #[serde(rename_all = "camelCase")]
    DeviceInfoUpdated {
        device_info: CameraDeviceInfo,
        activity_status: String,
    },
    #[serde(rename_all = "camelCase")]
    CapabilitiesUpdated { capabilities: CameraCapabilities },
    #[serde(rename_all = "camelCase")]
    TelemetryUpdated { telemetry: CameraTelemetry },
    #[serde(rename_all = "camelCase")]
    TransferStatusChanged {
        state: TransferState,
        progress: u8,
        filename: Option<String>,
        detail: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    PhotoTransferred { photo: TransferredPhoto },
    #[serde(rename_all = "camelCase")]
    BackendChanged {
        active_backend: BackendInfo,
        available_backends: Vec<BackendInfo>,
        activity_status: String,
    },
    #[serde(rename_all = "camelCase")]
    ErrorOccurred {
        error: CameraError,
        activity_status: String,
    },
    #[serde(rename_all = "camelCase")]
    SnapshotRecoveryRequired { reason: String },
}

/// Sequenced envelope delivered over the Core EventBus and Tauri event bridge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreEventEnvelope {
    pub sequence: u64,
    pub timestamp_ms: u64,
    pub event: CoreEvent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LogLevel {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogRecord {
    pub id: u64,
    pub timestamp_ms: u64,
    pub level: LogLevel,
    pub category: String,
    pub message: String,
    pub technical_detail: Option<String>,
}

pub fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
