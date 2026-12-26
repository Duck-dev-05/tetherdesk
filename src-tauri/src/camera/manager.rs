use std::collections::HashSet;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tokio::sync::{Notify, broadcast};

use super::backend::{
    BackendEventSink, BackendRegistry, BackendSignal, CancellationSource, CancellationToken,
};
use super::logger::CameraLogger;
use super::types::{
    BackendHealth, BackendInfo, CameraCapabilities, CameraCompatibility, CameraConnection,
    CameraDevice, CameraError, CameraOperation, CameraSession, CapabilitySupport, ConnectionState,
    CoreEvent, CoreEventEnvelope, CoreSnapshot, ErrorScope, LogLevel, LogRecord, OperationKind,
    now_epoch_ms,
};

pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
pub const DEFAULT_CLEANUP_TIMEOUT: Duration = Duration::from_secs(3);
pub const DEFAULT_EVENT_CHANNEL_CAPACITY: usize = 128;

/// Validate legal transitions in the six-state connection lifecycle FSM.
pub fn can_transition(from: ConnectionState, to: ConnectionState) -> bool {
    if from == to {
        return true;
    }
    matches!(
        (from, to),
        (ConnectionState::Disconnected, ConnectionState::Connecting)
            | (ConnectionState::Disconnected, ConnectionState::Error)
            | (ConnectionState::Connecting, ConnectionState::Connected)
            | (ConnectionState::Connecting, ConnectionState::Disconnecting)
            | (ConnectionState::Connecting, ConnectionState::Disconnected)
            | (ConnectionState::Connecting, ConnectionState::Error)
            | (ConnectionState::Connected, ConnectionState::Disconnecting)
            | (ConnectionState::Connected, ConnectionState::Reconnecting)
            | (ConnectionState::Connected, ConnectionState::Disconnected)
            | (ConnectionState::Connected, ConnectionState::Error)
            | (
                ConnectionState::Disconnecting,
                ConnectionState::Disconnected
            )
            | (ConnectionState::Disconnecting, ConnectionState::Error)
            | (ConnectionState::Reconnecting, ConnectionState::Connected)
            | (
                ConnectionState::Reconnecting,
                ConnectionState::Disconnecting
            )
            | (ConnectionState::Reconnecting, ConnectionState::Disconnected)
            | (ConnectionState::Reconnecting, ConnectionState::Error)
            | (ConnectionState::Error, ConnectionState::Connecting)
            | (ConnectionState::Error, ConnectionState::Disconnected)
    )
}

#[derive(Debug, Clone)]
pub struct CameraCoreConfig {
    pub connect_timeout: Duration,
    pub cleanup_timeout: Duration,
    pub event_channel_capacity: usize,
    pub auto_reconnect: bool,
}

impl Default for CameraCoreConfig {
    fn default() -> Self {
        Self {
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            cleanup_timeout: DEFAULT_CLEANUP_TIMEOUT,
            event_channel_capacity: DEFAULT_EVENT_CHANNEL_CAPACITY,
            auto_reconnect: false,
        }
    }
}

struct ActiveOperationRecord {
    info: CameraOperation,
    cancel_source: CancellationSource,
}

struct CoreInner {
    sequence: u64,
    active_backend_id: String,
    backend_infos: Vec<BackendInfo>,
    connection: CameraConnection,
    devices: Vec<CameraDevice>,
    active_operation: Option<ActiveOperationRecord>,
    in_flight_discovery: Option<Arc<Notify>>,
    next_operation_id: u64,
    activity_status: String,
    operation_error: Option<CameraError>,
    backend_error: Option<CameraError>,
    shutting_down: bool,
    last_disconnect_signal_key: Option<String>,
    logger: CameraLogger,
    event_tx: broadcast::Sender<CoreEventEnvelope>,
}

impl CoreInner {
    fn active_backend_info(&self) -> BackendInfo {
        self.backend_infos
            .iter()
            .find(|b| b.id == self.active_backend_id)
            .cloned()
            .unwrap_or_else(|| BackendInfo {
                id: self.active_backend_id.clone(),
                display_name: self.active_backend_id.clone(),
                description: String::new(),
                is_simulated: false,
                health: BackendHealth::Unavailable,
                status_message: Some("Backend not registered".to_string()),
            })
    }

    fn snapshot(&self) -> CoreSnapshot {
        CoreSnapshot {
            sequence: self.sequence,
            active_backend: self.active_backend_info(),
            available_backends: self.backend_infos.clone(),
            connection: self.connection.clone(),
            devices: self.devices.clone(),
            active_operation: self.active_operation.as_ref().map(|op| op.info.clone()),
            activity_status: self.activity_status.clone(),
            operation_error: self.operation_error.clone(),
            backend_error: self.backend_error.clone(),
        }
    }

    fn update_backend_info(&mut self, updated: BackendInfo) {
        if let Some(slot) = self.backend_infos.iter_mut().find(|b| b.id == updated.id) {
            *slot = updated;
        } else {
            self.backend_infos.push(updated);
        }
    }

    fn emit(&mut self, event: CoreEvent) {
        self.sequence += 1;
        let envelope = CoreEventEnvelope {
            sequence: self.sequence,
            timestamp_ms: now_epoch_ms(),
            event,
        };
        let _ = self.event_tx.send(envelope);
    }

    fn commit_connection_change(
        &mut self,
        next_connection: CameraConnection,
        next_activity: impl Into<String>,
    ) -> Result<bool, String> {
        let next_activity = next_activity.into();
        if !can_transition(self.connection.state, next_connection.state) {
            return Err(format!(
                "Illegal connection state transition: {:?} -> {:?}",
                self.connection.state, next_connection.state
            ));
        }

        if self.connection == next_connection && self.activity_status == next_activity {
            return Ok(false);
        }

        self.connection = next_connection;
        self.activity_status = next_activity;
        self.emit(CoreEvent::StateChanged {
            connection: self.connection.clone(),
            activity_status: self.activity_status.clone(),
        });
        Ok(true)
    }

    fn start_operation(
        &mut self,
        kind: OperationKind,
        cancellable: bool,
        status_message: impl Into<String>,
    ) -> (u64, CancellationToken) {
        let op_id = self.next_operation_id;
        self.next_operation_id += 1;
        let (cancel_source, token) = CancellationSource::new();
        let status_message = status_message.into();

        let op_info = CameraOperation {
            operation_id: op_id,
            kind,
            started_at_ms: now_epoch_ms(),
            cancellable,
            status_message: status_message.clone(),
        };

        self.active_operation = Some(ActiveOperationRecord {
            info: op_info.clone(),
            cancel_source,
        });
        self.activity_status = status_message;
        self.emit(CoreEvent::OperationStarted {
            operation: op_info,
            activity_status: self.activity_status.clone(),
        });

        (op_id, token)
    }

    fn finish_operation(
        &mut self,
        op_id: u64,
        succeeded: bool,
        cancelled: bool,
        activity_status: impl Into<String>,
    ) -> bool {
        let matches = self
            .active_operation
            .as_ref()
            .is_some_and(|op| op.info.operation_id == op_id);
        if !matches {
            return false;
        }
        let kind = self.active_operation.take().unwrap().info.kind;
        self.activity_status = activity_status.into();
        self.emit(CoreEvent::OperationFinished {
            operation_id: op_id,
            kind,
            succeeded,
            cancelled,
            activity_status: self.activity_status.clone(),
        });
        true
    }

    fn record_error(&mut self, error: CameraError, activity_status: impl Into<String>) {
        let activity_status = activity_status.into();
        let level = match error.scope {
            ErrorScope::Operation => LogLevel::Warning,
            ErrorScope::Connection | ErrorScope::Backend => LogLevel::Error,
        };
        let category = match error.scope {
            ErrorScope::Connection => "Connection",
            ErrorScope::Operation => "Operation",
            ErrorScope::Backend => "Backend",
        };
        self.logger.log(
            level,
            category,
            error.what_happened.clone(),
            error.technical_detail.clone(),
        );

        match error.scope {
            ErrorScope::Operation => {
                self.operation_error = Some(error.clone());
            }
            ErrorScope::Backend => {
                self.backend_error = Some(error.clone());
                if let Some(info) = self
                    .backend_infos
                    .iter_mut()
                    .find(|b| b.id == self.active_backend_id)
                {
                    info.health = BackendHealth::Unavailable;
                    info.status_message = Some(error.title.clone());
                }
            }
            ErrorScope::Connection => {
                self.connection.last_error = Some(error.clone());
            }
        }

        self.activity_status = activity_status;
        self.emit(CoreEvent::ErrorOccurred {
            error,
            activity_status: self.activity_status.clone(),
        });
    }
}

/// Core-owned `BackendEventSink` that validates all Engine signals before applying them.
struct CoreEventSink {
    core: Weak<CameraCore>,
}

impl BackendEventSink for CoreEventSink {
    fn emit(&self, signal: BackendSignal) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        core.handle_backend_signal(signal);
    }
}

/// Authoritative Camera Backend Core facade orchestrating backends, sessions,
/// discovery, state transitions, cancellation, and canonical Core events.
pub struct CameraCore {
    registry: BackendRegistry,
    config: CameraCoreConfig,
    inner: Mutex<CoreInner>,
}

impl CameraCore {
    pub fn new(registry: BackendRegistry, initial_backend_id: Option<&str>) -> Arc<Self> {
        Self::with_config(registry, initial_backend_id, CameraCoreConfig::default())
    }

    pub fn with_config(
        registry: BackendRegistry,
        initial_backend_id: Option<&str>,
        config: CameraCoreConfig,
    ) -> Arc<Self> {
        let backend_infos = registry.list_info();
        let active_backend_id = initial_backend_id
            .filter(|id| registry.get(id).is_some())
            .map(ToString::to_string)
            .or_else(|| registry.default_backend_id())
            .unwrap_or_default();

        let (event_tx, _) = broadcast::channel(config.event_channel_capacity.max(16));
        let mut logger = CameraLogger::new();
        logger.log(
            LogLevel::Info,
            "System",
            "Camera core initialized.",
            Some(format!(
                "Active backend: {}, auto_reconnect: {}",
                active_backend_id, config.auto_reconnect
            )),
        );

        Arc::new(Self {
            registry,
            config,
            inner: Mutex::new(CoreInner {
                sequence: 0,
                active_backend_id,
                backend_infos,
                connection: CameraConnection::default(),
                devices: Vec::new(),
                active_operation: None,
                in_flight_discovery: None,
                next_operation_id: 1,
                activity_status: "Ready".to_string(),
                operation_error: None,
                backend_error: None,
                shutting_down: false,
                last_disconnect_signal_key: None,
                logger,
                event_tx,
            }),
        })
    }

    fn make_sink(self: &Arc<Self>) -> Arc<dyn BackendEventSink> {
        Arc::new(CoreEventSink {
            core: Arc::downgrade(self),
        })
    }

    pub fn snapshot(&self) -> CoreSnapshot {
        self.inner
            .lock()
            .expect("CameraCore state lock poisoned")
            .snapshot()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<CoreEventEnvelope> {
        self.inner
            .lock()
            .expect("CameraCore state lock poisoned")
            .event_tx
            .subscribe()
    }

    pub fn diagnostic_logs(&self) -> Vec<LogRecord> {
        self.inner
            .lock()
            .expect("CameraCore state lock poisoned")
            .logger
            .entries()
    }

    pub fn clear_diagnostic_logs(&self) {
        let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
        guard.logger.clear();
        guard
            .logger
            .log(LogLevel::Info, "System", "Diagnostic log cleared.", None);
    }

    /// Cancel the currently active cancellable operation, if any.
    pub fn cancel_active_operation(&self) -> bool {
        let guard = self.inner.lock().expect("CameraCore state lock poisoned");
        if let Some(op) = guard.active_operation.as_ref() {
            if op.info.cancellable {
                op.cancel_source.cancel();
                return true;
            }
        }
        false
    }

    /// Initialize the currently selected backend through the Engine contract.
    pub async fn initialize(self: &Arc<Self>) -> CoreSnapshot {
        let (backend_id, backend, op_id, token) = {
            let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
            if guard.shutting_down {
                return guard.snapshot();
            }
            let backend_id = guard.active_backend_id.clone();
            let Some(backend) = self.registry.get(&backend_id) else {
                let err = CameraError::backend(
                    "BACKEND_NOT_FOUND",
                    "Camera backend unavailable",
                    format!("No registered camera backend with id '{}'.", backend_id),
                    false,
                    "Select a valid camera backend in Preferences.",
                    None,
                );
                guard.record_error(err, "Backend unavailable");
                return guard.snapshot();
            };
            guard.backend_error = None;
            let (op_id, token) =
                guard.start_operation(OperationKind::Initialize, true, "Initializing backend…");
            (backend_id, backend, op_id, token)
        };

        let sink = self.make_sink();
        let init_result = tokio::time::timeout(
            self.config.connect_timeout,
            backend.initialize(sink, token.clone()),
        )
        .await;

        let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
        if guard.active_backend_id != backend_id {
            return guard.snapshot();
        }

        match init_result {
            Ok(Ok(info)) => {
                guard.backend_error = None;
                guard.update_backend_info(info.clone());
                guard.logger.log(
                    LogLevel::Info,
                    "Backend",
                    format!(
                        "Backend '{}' initialized ({:?}).",
                        info.display_name, info.health
                    ),
                    info.status_message.clone(),
                );
                guard.finish_operation(op_id, true, false, "Ready");
                let active_backend = guard.active_backend_info();
                let available_backends = guard.backend_infos.clone();
                let status = guard.activity_status.clone();
                guard.emit(CoreEvent::BackendChanged {
                    active_backend,
                    available_backends,
                    activity_status: status,
                });
            }
            Ok(Err(err)) => {
                let normalized = err.with_scope(ErrorScope::Backend);
                guard.record_error(normalized, "Backend unavailable");
                guard.finish_operation(op_id, false, token.is_cancelled(), "Backend unavailable");
            }
            Err(_) => {
                let err = CameraError::backend(
                    "BACKEND_INIT_TIMEOUT",
                    "Backend initialization timed out",
                    "The camera backend did not respond within the startup deadline.",
                    false,
                    "Try switching backends or restarting TetherDesk.",
                    None,
                );
                guard.record_error(err, "Backend initialization timed out");
                guard.finish_operation(op_id, false, false, "Backend initialization timed out");
            }
        }

        guard.snapshot()
    }

    /// Non-destructive, deduplicated, coalesced camera discovery.
    pub async fn discover_devices(self: &Arc<Self>) -> CoreSnapshot {
        // Phase 1: check state, coalesce concurrent discovery, or start new discovery.
        enum DiscoverPrep {
            ReturnSnapshot(Box<CoreSnapshot>),
            AwaitExisting(Arc<Notify>),
            Start {
                backend_id: String,
                backend: Arc<dyn super::backend::CameraBackend>,
                op_id: u64,
                token: CancellationToken,
                notify: Arc<Notify>,
            },
        }

        let prep = {
            let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
            if guard.shutting_down {
                DiscoverPrep::ReturnSnapshot(Box::new(guard.snapshot()))
            } else if let Some(existing_notify) = guard.in_flight_discovery.clone() {
                DiscoverPrep::AwaitExisting(existing_notify)
            } else if matches!(
                guard.connection.state,
                ConnectionState::Connecting | ConnectionState::Disconnecting
            ) {
                let err = CameraError::operation(
                    "OPERATION_CONFLICT",
                    "Connection transition in progress",
                    "Cannot scan for cameras while a connection transition is active.",
                    false,
                    "Wait for the current connection action to finish, then try again.",
                    None,
                );
                guard.record_error(err, "Connection transition in progress");
                DiscoverPrep::ReturnSnapshot(Box::new(guard.snapshot()))
            } else if guard.active_operation.is_some() {
                let err = CameraError::operation(
                    "OPERATION_IN_PROGRESS",
                    "Another camera operation is running",
                    "Wait for the active operation to complete or cancel it first.",
                    false,
                    "Try again once the current operation finishes.",
                    None,
                );
                guard.record_error(err, "Busy");
                DiscoverPrep::ReturnSnapshot(Box::new(guard.snapshot()))
            } else {
                let backend_id = guard.active_backend_id.clone();
                if let Some(backend) = self.registry.get(&backend_id) {
                    guard.operation_error = None;
                    let notify = Arc::new(Notify::new());
                    guard.in_flight_discovery = Some(Arc::clone(&notify));
                    let (op_id, token) = guard.start_operation(
                        OperationKind::Discover,
                        true,
                        "Scanning for connected cameras…",
                    );
                    DiscoverPrep::Start {
                        backend_id,
                        backend,
                        op_id,
                        token,
                        notify,
                    }
                } else {
                    let err = CameraError::backend(
                        "BACKEND_NOT_FOUND",
                        "Camera backend unavailable",
                        "The active camera backend is not available.",
                        false,
                        "Select a valid camera backend in Preferences.",
                        None,
                    );
                    guard.record_error(err, "Backend unavailable");
                    DiscoverPrep::ReturnSnapshot(Box::new(guard.snapshot()))
                }
            }
        };

        let (backend_id, backend, op_id, token, notify) = match prep {
            DiscoverPrep::ReturnSnapshot(snap) => return *snap,
            DiscoverPrep::AwaitExisting(existing_notify) => {
                existing_notify.notified().await;
                return self.snapshot();
            }
            DiscoverPrep::Start {
                backend_id,
                backend,
                op_id,
                token,
                notify,
            } => (backend_id, backend, op_id, token, notify),
        };

        // Phase 2: execute backend discovery without holding any Core lock.
        let result = tokio::time::timeout(
            self.config.connect_timeout,
            backend.discover_devices(token.clone()),
        )
        .await;

        // Phase 3: apply deduplicated diff, handle active-device removal if needed.
        let active_session_to_cleanup: Option<CameraSession> = {
            let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
            guard.in_flight_discovery = None;

            // Stale completion guard: backend switched or operation superseded.
            let is_current = guard.active_backend_id == backend_id
                && guard
                    .active_operation
                    .as_ref()
                    .is_some_and(|op| op.info.operation_id == op_id);

            if !is_current {
                notify.notify_waiters();
                return guard.snapshot();
            }

            match result {
                Ok(Ok(raw_devices)) => {
                    // Deduplicate by device.id while preserving order.
                    let mut seen = HashSet::new();
                    let deduped: Vec<CameraDevice> = raw_devices
                        .into_iter()
                        .filter(|d| seen.insert(d.id.clone()))
                        .collect();

                    let old_ids: HashSet<String> =
                        guard.devices.iter().map(|d| d.id.clone()).collect();
                    let new_ids: HashSet<String> = deduped.iter().map(|d| d.id.clone()).collect();

                    let added_ids: Vec<String> = deduped
                        .iter()
                        .filter(|d| !old_ids.contains(&d.id))
                        .map(|d| d.id.clone())
                        .collect();
                    let removed_ids: Vec<String> = guard
                        .devices
                        .iter()
                        .filter(|d| !new_ids.contains(&d.id))
                        .map(|d| d.id.clone())
                        .collect();

                    let changed = guard.devices != deduped;
                    guard.devices = deduped;

                    let status = if guard.devices.is_empty() {
                        "No camera detected".to_string()
                    } else {
                        format!(
                            "Found {} camera{}",
                            guard.devices.len(),
                            if guard.devices.len() == 1 { "" } else { "s" }
                        )
                    };

                    if changed {
                        let devices_snapshot = guard.devices.clone();
                        guard.activity_status = status.clone();
                        guard.emit(CoreEvent::DevicesUpdated {
                            devices: devices_snapshot,
                            added_ids,
                            removed_ids,
                            activity_status: status.clone(),
                        });
                    }

                    let (log_level, log_msg, log_detail) = if guard.devices.is_empty() {
                        (
                            LogLevel::Info,
                            "Scan complete. No compatible camera was detected.".to_string(),
                            None,
                        )
                    } else {
                        (
                            LogLevel::Success,
                            format!(
                                "Detected {} camera(s): {}.",
                                guard.devices.len(),
                                guard.devices[0].display_name
                            ),
                            guard.devices.first().map(|d| format!("id={}", d.id)),
                        )
                    };
                    guard
                        .logger
                        .log(log_level, "Discovery", log_msg, log_detail);

                    guard.finish_operation(op_id, true, false, status);

                    // Active-device removal handling: if connected device disappeared, clean up.
                    if guard.connection.state == ConnectionState::Connected {
                        let active_missing = guard
                            .connection
                            .active_device
                            .as_ref()
                            .is_some_and(|active| !new_ids.contains(&active.id));
                        if active_missing {
                            guard.connection.session.clone()
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
                Ok(Err(err)) => {
                    if token.is_cancelled() || err.code == "OPERATION_CANCELLED" {
                        guard.logger.log(
                            LogLevel::Info,
                            "Discovery",
                            "Camera scan cancelled.",
                            None,
                        );
                        guard.finish_operation(op_id, false, true, "Scan cancelled");
                    } else {
                        guard.record_error(err, "Device scan failed");
                        guard.finish_operation(op_id, false, false, "Device scan failed");
                    }
                    None
                }
                Err(_) => {
                    let err = CameraError::operation(
                        "DISCOVERY_TIMEOUT",
                        "Camera scan timed out",
                        "Scanning for cameras did not complete within the allowed time.",
                        false,
                        "Try searching for cameras again.",
                        None,
                    );
                    guard.record_error(err, "Device scan timed out");
                    guard.finish_operation(op_id, false, false, "Device scan timed out");
                    None
                }
            }
        };

        // If the active connected device disappeared during discovery, clean up session cleanly.
        if let Some(session) = active_session_to_cleanup {
            let _ = tokio::time::timeout(
                self.config.cleanup_timeout,
                backend.disconnect(&session, CancellationToken::none()),
            )
            .await;

            let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
            if guard
                .connection
                .session
                .as_ref()
                .is_some_and(|s| s.session_id == session.session_id)
            {
                guard.logger.log(
                    LogLevel::Warning,
                    "Connection",
                    "Connected camera is no longer detected; session cleaned up.",
                    Some(format!("session_id={}", session.session_id)),
                );
                let next_conn = CameraConnection {
                    state: ConnectionState::Disconnected,
                    active_device: None,
                    session: None,
                    device_info: None,
                    capabilities: CameraCapabilities::unknown(),
                    telemetry: None,
                    last_error: None,
                    unexpected_disconnect: true,
                    standby_detected: false,
                };
                let _ =
                    guard.commit_connection_change(next_conn, "Camera disconnected unexpectedly");
            }
        }

        notify.notify_waiters();
        self.snapshot()
    }

    /// Connect to a specific discovered device (or the first discovered device if `None`).
    pub async fn connect_camera(self: &Arc<Self>, device_id: Option<String>) -> CoreSnapshot {
        // Refresh discovery first if we have no cached devices and are idle.
        let need_discovery = {
            let guard = self.inner.lock().expect("CameraCore state lock poisoned");
            !guard.shutting_down
                && guard.devices.is_empty()
                && guard.active_operation.is_none()
                && matches!(
                    guard.connection.state,
                    ConnectionState::Disconnected | ConnectionState::Error
                )
        };

        if need_discovery {
            let snap = self.discover_devices().await;
            if snap.backend_error.is_some() {
                return snap;
            }
        }

        // Validate preconditions and transition to Connecting.
        let (backend_id, backend, device, op_id, token) = {
            let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
            if guard.shutting_down {
                return guard.snapshot();
            }

            if guard.active_operation.is_some()
                || matches!(
                    guard.connection.state,
                    ConnectionState::Connecting
                        | ConnectionState::Disconnecting
                        | ConnectionState::Reconnecting
                )
            {
                let err = CameraError::operation(
                    "OPERATION_CONFLICT",
                    "Camera operation already in progress",
                    "Another connection or discovery operation is currently running.",
                    false,
                    "Wait for the active operation to finish or cancel it before connecting.",
                    None,
                );
                guard.record_error(err, "Busy");
                return guard.snapshot();
            }

            // Enforce one active camera session at a time.
            if guard.connection.state == ConnectionState::Connected {
                let same_device = device_id.as_ref().is_none_or(|req| {
                    guard
                        .connection
                        .active_device
                        .as_ref()
                        .is_some_and(|d| &d.id == req)
                });
                if same_device {
                    return guard.snapshot();
                }
                let err = CameraError::operation(
                    "SESSION_ALREADY_ACTIVE",
                    "A camera is already connected",
                    "Only one active camera session is supported at a time.",
                    true,
                    "Disconnect the current camera before connecting to another device.",
                    None,
                );
                guard.record_error(err, "Another camera is already connected");
                return guard.snapshot();
            }

            let target = match device_id.as_ref() {
                Some(id) => guard.devices.iter().find(|d| &d.id == id).cloned(),
                None => {
                    if guard.devices.len() > 1 {
                        let err = CameraError::operation(
                            "AMBIGUOUS_CAMERA_SELECTION",
                            "Multiple cameras detected",
                            "More than one camera device is connected. TetherDesk will not guess which camera you want to use.",
                            true,
                            "Open the Camera page and explicitly select the supported camera you want to connect.",
                            Some(format!(
                                "{} relevant camera devices present",
                                guard.devices.len()
                            )),
                        );
                        guard.record_error(err, "Multiple cameras detected — selection required");
                        return guard.snapshot();
                    }
                    guard.devices.first().cloned()
                }
            };

            let Some(device) = target else {
                let err = CameraError::connection(
                    "NO_CAMERA_DETECTED",
                    "No camera found",
                    "TetherDesk could not find a connected camera on this computer.",
                    true,
                    "Ensure your camera is powered on, connected with a USB data cable, and not in use by another app, then try again.",
                    Some("0 matching devices available in Core discovery cache.".to_string()),
                );
                let next_conn = CameraConnection {
                    state: ConnectionState::Error,
                    active_device: None,
                    session: None,
                    device_info: None,
                    capabilities: CameraCapabilities::unknown(),
                    telemetry: None,
                    last_error: Some(err.clone()),
                    unexpected_disconnect: false,
                    standby_detected: false,
                };
                let _ = guard.commit_connection_change(next_conn, "No camera found");
                guard.record_error(err, "No camera found");
                return guard.snapshot();
            };

            // Enforce compatibility classification before opening any PTP session.
            if device.compatibility != CameraCompatibility::Supported {
                let (code, title, what_happened, recommended_action) = match device.compatibility {
                    CameraCompatibility::Unsupported => (
                        "UNSUPPORTED_CAMERA",
                        "Camera is not supported",
                        device.compatibility_reason.clone().unwrap_or_else(|| {
                            format!(
                                "{} is not supported by this version of TetherDesk.",
                                device.display_name
                            )
                        }),
                        "Connect a supported camera (Nikon D5000) to open a tethered session.",
                    ),
                    CameraCompatibility::Unknown => (
                        "UNKNOWN_CAMERA_DEVICE",
                        "Camera could not be identified",
                        device.compatibility_reason.clone().unwrap_or_else(|| {
                            format!(
                                "{} could not be reliably identified as a supported camera.",
                                device.display_name
                            )
                        }),
                        "Check Advanced Details on the Camera page for USB diagnostics or connect a supported Nikon D5000.",
                    ),
                    CameraCompatibility::Supported => unreachable!(),
                };
                let err = CameraError::operation(
                    code,
                    title,
                    what_happened,
                    true,
                    recommended_action,
                    Some(format!(
                        "device_id={}, compatibility={:?}",
                        device.id, device.compatibility
                    )),
                );
                guard.record_error(err, title);
                return guard.snapshot();
            }

            let backend_id = guard.active_backend_id.clone();
            let Some(backend) = self.registry.get(&backend_id) else {
                let err = CameraError::backend(
                    "BACKEND_NOT_FOUND",
                    "Camera backend unavailable",
                    "The selected camera backend is not registered.",
                    false,
                    "Select a valid backend in Preferences.",
                    None,
                );
                guard.record_error(err, "Backend unavailable");
                return guard.snapshot();
            };

            guard.operation_error = None;
            guard.last_disconnect_signal_key = None;
            let connecting_conn = CameraConnection {
                state: ConnectionState::Connecting,
                active_device: Some(device.clone()),
                session: None,
                device_info: None,
                capabilities: CameraCapabilities::unknown(),
                telemetry: None,
                last_error: None,
                unexpected_disconnect: false,
                standby_detected: false,
            };
            let _ = guard.commit_connection_change(
                connecting_conn,
                format!("Connecting to {}…", device.display_name),
            );
            let (op_id, token) = guard.start_operation(
                OperationKind::Connect,
                true,
                format!("Connecting to {}…", device.display_name),
            );

            (backend_id, backend, device, op_id, token)
        };

        // Execute bounded connect outside the Core lock.
        let connect_result = tokio::time::timeout(
            self.config.connect_timeout,
            backend.connect(&device, token.clone()),
        )
        .await;

        // Handle timeout / cancellation / failure / stale completion.
        let session = match connect_result {
            Err(_) => {
                // Connection timeout: cancel backend token, transition to Error.
                {
                    let guard = self.inner.lock().expect("CameraCore state lock poisoned");
                    if let Some(op) = guard.active_operation.as_ref() {
                        if op.info.operation_id == op_id {
                            op.cancel_source.cancel();
                        }
                    }
                }

                let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
                if !Self::is_current_op(&guard, &backend_id, op_id) {
                    return guard.snapshot();
                }

                let err = CameraError::connection(
                    "CONNECTION_TIMEOUT",
                    "Connection timed out",
                    format!(
                        "The camera did not respond within {} seconds.",
                        self.config.connect_timeout.as_secs()
                    ),
                    true,
                    "Check the USB cable and camera power, then try connecting again.",
                    Some(format!("device_id={}", device.id)),
                );
                let next_conn = CameraConnection {
                    state: ConnectionState::Error,
                    active_device: None,
                    session: None,
                    device_info: None,
                    capabilities: CameraCapabilities::unknown(),
                    telemetry: None,
                    last_error: Some(err.clone()),
                    unexpected_disconnect: false,
                    standby_detected: false,
                };
                let _ = guard.commit_connection_change(next_conn, "Connection timed out");
                guard.record_error(err, "Connection timed out");
                guard.finish_operation(op_id, false, false, "Connection timed out");
                return guard.snapshot();
            }
            Ok(Err(err)) => {
                let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
                if !Self::is_current_op(&guard, &backend_id, op_id) {
                    return guard.snapshot();
                }

                if token.is_cancelled() || err.code == "OPERATION_CANCELLED" {
                    // User cancellation: clean transition to Disconnected (not Error).
                    let next_conn = CameraConnection {
                        state: ConnectionState::Disconnected,
                        active_device: None,
                        session: None,
                        device_info: None,
                        capabilities: CameraCapabilities::unknown(),
                        telemetry: None,
                        last_error: None,
                        unexpected_disconnect: false,
                        standby_detected: false,
                    };
                    guard.logger.log(
                        LogLevel::Info,
                        "Connection",
                        "Camera connection cancelled by user.",
                        Some(format!("device_id={}", device.id)),
                    );
                    let _ = guard.commit_connection_change(next_conn, "Connection cancelled");
                    guard.finish_operation(op_id, false, true, "Connection cancelled");
                } else {
                    let is_backend_err = err.scope == ErrorScope::Backend;
                    let next_conn = CameraConnection {
                        state: ConnectionState::Error,
                        active_device: None,
                        session: None,
                        device_info: None,
                        capabilities: CameraCapabilities::unknown(),
                        telemetry: None,
                        last_error: if is_backend_err {
                            None
                        } else {
                            Some(err.clone())
                        },
                        unexpected_disconnect: false,
                        standby_detected: false,
                    };
                    let _ = guard.commit_connection_change(next_conn, "Connection failed");
                    guard.record_error(err, "Connection failed");
                    guard.finish_operation(op_id, false, false, "Connection failed");
                }
                return guard.snapshot();
            }
            Ok(Ok(session)) => {
                // Check if cancelled or superseded right as backend returned a session.
                let still_valid = {
                    let guard = self.inner.lock().expect("CameraCore state lock poisoned");
                    !token.is_cancelled()
                        && !guard.shutting_down
                        && Self::is_current_op(&guard, &backend_id, op_id)
                };

                if !still_valid {
                    // Partial connection cleanup with independent bounded deadline!
                    let _ = tokio::time::timeout(
                        self.config.cleanup_timeout,
                        backend.disconnect(&session, CancellationToken::none()),
                    )
                    .await;

                    let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
                    if Self::is_current_op(&guard, &backend_id, op_id) {
                        let next_conn = CameraConnection::default();
                        let _ = guard.commit_connection_change(next_conn, "Connection cancelled");
                        guard.finish_operation(op_id, false, true, "Connection cancelled");
                    }
                    return guard.snapshot();
                }

                // Commit Connected state.
                {
                    let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
                    guard.logger.log(
                        LogLevel::Success,
                        "Session",
                        "Camera session opened.",
                        Some(session.status_summary.clone()),
                    );
                    let connected_conn = CameraConnection {
                        state: ConnectionState::Connected,
                        active_device: Some(device.clone()),
                        session: Some(session.clone()),
                        device_info: None,
                        capabilities: CameraCapabilities::unknown(),
                        telemetry: None,
                        last_error: None,
                        unexpected_disconnect: false,
                        standby_detected: false,
                    };
                    let _ = guard.commit_connection_change(connected_conn, "Camera connected");
                }

                session
            }
        };

        // Post-connect: query capabilities (best-effort; never disconnects healthy camera).
        if let Ok(Ok(caps)) = tokio::time::timeout(
            self.config.cleanup_timeout,
            backend.get_capabilities(&session, &device, token.clone()),
        )
        .await
        {
            let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
            if Self::is_session_active(&guard, &backend_id, &session.session_id) {
                guard.connection.capabilities = caps.clone();
                guard.emit(CoreEvent::CapabilitiesUpdated { capabilities: caps });
            }
        }

        // Post-connect: query device info (operation-level failure must NOT disconnect camera).
        let info_result = tokio::time::timeout(
            self.config.cleanup_timeout,
            backend.get_device_info(&session, &device, token.clone()),
        )
        .await;

        let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
        if !Self::is_session_active(&guard, &backend_id, &session.session_id) {
            guard.finish_operation(op_id, false, token.is_cancelled(), "Disconnected");
            return guard.snapshot();
        }

        match info_result {
            Ok(Ok(info)) => {
                guard.connection.device_info = Some(info.clone());
                let status = "Connected · Device details loaded".to_string();
                guard.activity_status = status.clone();
                guard.logger.log(
                    LogLevel::Success,
                    "Device Info",
                    "Camera device information retrieved.",
                    Some(format!(
                        "device_id={}, verified={}",
                        device.id, info.verified_by_device
                    )),
                );
                guard.emit(CoreEvent::DeviceInfoUpdated {
                    device_info: info,
                    activity_status: status.clone(),
                });
                guard.finish_operation(op_id, true, false, status);
            }
            Ok(Err(err)) => {
                let op_err = err.with_scope(ErrorScope::Operation);
                guard.record_error(op_err, "Connected · Device details unavailable");
                guard.finish_operation(
                    op_id,
                    true,
                    false,
                    "Connected · Device details unavailable",
                );
            }
            Err(_) => {
                let op_err = CameraError::operation(
                    "DEVICE_INFO_TIMEOUT",
                    "Device info request timed out",
                    "The camera connected, but did not return detailed device information in time.",
                    false,
                    "Your camera remains connected. Try refreshing device info again.",
                    None,
                );
                guard.record_error(op_err, "Connected · Device details unavailable");
                guard.finish_operation(
                    op_id,
                    true,
                    false,
                    "Connected · Device details unavailable",
                );
            }
        }

        guard.snapshot()
    }

    /// Refresh connection-time device information without disconnecting on failure.
    pub async fn read_device_info(self: &Arc<Self>) -> CoreSnapshot {
        let (backend_id, backend, session, device, op_id, token) = {
            let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
            if guard.shutting_down {
                return guard.snapshot();
            }

            if guard.active_operation.is_some() {
                let err = CameraError::operation(
                    "OPERATION_IN_PROGRESS",
                    "Another camera operation is running",
                    "Wait for the active operation to complete before refreshing device details.",
                    false,
                    "Try again in a moment.",
                    None,
                );
                guard.record_error(err, "Busy");
                return guard.snapshot();
            }

            let (Some(session), Some(device)) = (
                guard.connection.session.clone(),
                guard.connection.active_device.clone(),
            ) else {
                let err = CameraError::operation(
                    "NOT_CONNECTED",
                    "No active camera",
                    "A camera must be connected before reading its device details.",
                    true,
                    "Connect your camera first and then refresh device details.",
                    None,
                );
                guard.record_error(err, "No active camera");
                return guard.snapshot();
            };

            if guard.connection.state != ConnectionState::Connected {
                let err = CameraError::operation(
                    "NOT_CONNECTED",
                    "Camera is not in a connected state",
                    "Device information can only be queried while connected.",
                    true,
                    "Wait until the camera is connected and retry.",
                    None,
                );
                guard.record_error(err, "Camera not connected");
                return guard.snapshot();
            }

            let backend_id = guard.active_backend_id.clone();
            let Some(backend) = self.registry.get(&backend_id) else {
                return guard.snapshot();
            };

            guard.operation_error = None;
            let (op_id, token) = guard.start_operation(
                OperationKind::ReadDeviceInfo,
                true,
                "Reading camera device information…",
            );
            (backend_id, backend, session, device, op_id, token)
        };

        let result = tokio::time::timeout(
            self.config.connect_timeout,
            backend.get_device_info(&session, &device, token.clone()),
        )
        .await;

        let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
        if !Self::is_current_op(&guard, &backend_id, op_id)
            || !Self::is_session_active(&guard, &backend_id, &session.session_id)
        {
            return guard.snapshot();
        }

        match result {
            Ok(Ok(info)) => {
                guard.connection.device_info = Some(info.clone());
                let status = "Connected · Device details loaded".to_string();
                guard.activity_status = status.clone();
                guard.logger.log(
                    LogLevel::Success,
                    "Device Info",
                    "Camera device information retrieved.",
                    Some(format!("device_id={}", device.id)),
                );
                guard.emit(CoreEvent::DeviceInfoUpdated {
                    device_info: info,
                    activity_status: status.clone(),
                });
                guard.finish_operation(op_id, true, false, status);
            }
            Ok(Err(err)) => {
                // Operation-level error MUST NOT disconnect a healthy camera.
                let op_err = err.with_scope(ErrorScope::Operation);
                guard.record_error(op_err, "Device details unavailable");
                guard.finish_operation(
                    op_id,
                    false,
                    token.is_cancelled(),
                    "Device details unavailable",
                );
            }
            Err(_) => {
                let op_err = CameraError::operation(
                    "DEVICE_INFO_TIMEOUT",
                    "Device info request timed out",
                    "The camera did not respond to the device information request in time.",
                    false,
                    "Your camera remains connected. Try refreshing device info again.",
                    None,
                );
                guard.record_error(op_err, "Device details unavailable");
                guard.finish_operation(op_id, false, false, "Device details unavailable");
            }
        }

        guard.snapshot()
    }

    /// Trigger remote shutter capture (`OP_INITIATE_CAPTURE`) when supported by the connected camera.
    pub async fn trigger_shutter(self: &Arc<Self>) -> Result<(), String> {
        let (backend, session, device) = {
            let guard = self.inner.lock().expect("CameraCore state lock poisoned");
            if guard.connection.state != ConnectionState::Connected {
                return Err("Camera is not connected.".to_string());
            }
            if guard.connection.capabilities.remote_shutter != CapabilitySupport::Supported {
                return Err("Connected camera does not support remote shutter.".to_string());
            }
            let (Some(session), Some(device)) = (
                guard.connection.session.clone(),
                guard.connection.active_device.clone(),
            ) else {
                return Err("No active camera session.".to_string());
            };
            let Some(backend) = self.registry.get(&guard.active_backend_id) else {
                return Err("Active camera backend unavailable.".to_string());
            };
            (backend, session, device)
        };

        backend
            .trigger_shutter(&session, &device, CancellationToken::none())
            .await
            .map_err(|e| e.what_happened)
    }

    /// Cleanly disconnect the active camera session (or cancel an in-progress connection).
    pub async fn disconnect_camera(self: &Arc<Self>) -> CoreSnapshot {
        // If currently connecting, cancel the active connect operation.
        {
            let guard = self.inner.lock().expect("CameraCore state lock poisoned");
            if guard.connection.state == ConnectionState::Connecting {
                if let Some(op) = guard.active_operation.as_ref() {
                    op.cancel_source.cancel();
                }
                return guard.snapshot();
            }
            if guard.connection.state == ConnectionState::Disconnected
                && guard.connection.session.is_none()
            {
                return guard.snapshot();
            }
        }

        let (backend_id, backend, session, op_id) = {
            let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
            let session = guard.connection.session.clone();
            let backend_id = guard.active_backend_id.clone();
            let backend = self.registry.get(&backend_id);

            let mut disconnecting = guard.connection.clone();
            disconnecting.state = ConnectionState::Disconnecting;
            let _ = guard.commit_connection_change(disconnecting, "Disconnecting camera…");

            let (op_id, _token) =
                guard.start_operation(OperationKind::Disconnect, false, "Disconnecting camera…");
            (backend_id, backend, session, op_id)
        };

        if let (Some(backend), Some(session)) = (backend, session) {
            let _ = tokio::time::timeout(
                self.config.cleanup_timeout,
                backend.disconnect(&session, CancellationToken::none()),
            )
            .await;
        }

        let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
        if guard.active_backend_id != backend_id {
            return guard.snapshot();
        }

        guard.operation_error = None;
        guard.last_disconnect_signal_key = None;
        let next_conn = CameraConnection::default();
        let _ = guard.commit_connection_change(next_conn, "Camera disconnected");
        guard.logger.log(
            LogLevel::Info,
            "Session",
            "Camera disconnected cleanly.",
            None,
        );
        guard.finish_operation(op_id, true, false, "Camera disconnected");
        guard.snapshot()
    }

    /// Switch active camera backend cleanly through the BackendRegistry.
    pub async fn switch_backend(self: &Arc<Self>, target_backend_id: &str) -> CoreSnapshot {
        let Some(new_backend) = self.registry.get(target_backend_id) else {
            let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
            let err = CameraError::operation(
                "UNKNOWN_BACKEND",
                "Unknown camera backend",
                format!(
                    "No camera backend with id '{}' is registered.",
                    target_backend_id
                ),
                false,
                "Choose an available backend in Preferences.",
                None,
            );
            guard.record_error(err, "Unknown backend");
            return guard.snapshot();
        };

        // Cancel any active operation and gather previous backend + session for cleanup.
        let (old_backend, old_session) = {
            let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
            if guard.shutting_down || guard.active_backend_id == target_backend_id {
                return guard.snapshot();
            }

            if let Some(op) = guard.active_operation.take() {
                op.cancel_source.cancel();
                guard.emit(CoreEvent::OperationFinished {
                    operation_id: op.info.operation_id,
                    kind: op.info.kind,
                    succeeded: false,
                    cancelled: true,
                    activity_status: "Switching camera backend…".to_string(),
                });
            }
            if let Some(notify) = guard.in_flight_discovery.take() {
                notify.notify_waiters();
            }

            let old_backend = self.registry.get(&guard.active_backend_id);
            let old_session = guard.connection.session.clone();

            // Immediately switch active_backend_id so any stale completion from the old
            // backend is ignored by `is_current_op` / `handle_backend_signal`.
            guard.active_backend_id = target_backend_id.to_string();
            guard.devices.clear();
            guard.operation_error = None;
            guard.backend_error = None;
            guard.last_disconnect_signal_key = None;
            let _ = guard
                .commit_connection_change(CameraConnection::default(), "Switching camera backend…");
            (old_backend, old_session)
        };

        // Bounded cleanup of previous session & backend outside lock.
        if let Some(old_backend) = old_backend {
            if let Some(session) = old_session {
                let _ = tokio::time::timeout(
                    self.config.cleanup_timeout,
                    old_backend.disconnect(&session, CancellationToken::none()),
                )
                .await;
            }
            let _ = tokio::time::timeout(
                self.config.cleanup_timeout,
                old_backend.shutdown(CancellationToken::none()),
            )
            .await;
        }

        // Initialize the new backend with bounded deadline.
        let sink = self.make_sink();
        let init_result = tokio::time::timeout(
            self.config.connect_timeout,
            new_backend.initialize(sink, CancellationToken::none()),
        )
        .await;

        let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
        if guard.active_backend_id != target_backend_id {
            return guard.snapshot();
        }

        match init_result {
            Ok(Ok(info)) => {
                let status = format!("Switched to {}", info.display_name);
                guard.update_backend_info(info.clone());
                guard.activity_status = status.clone();
                guard.logger.log(
                    LogLevel::Info,
                    "Backend",
                    status.clone(),
                    Some(format!("Active backend: {}", info.id)),
                );
                let active_backend = guard.active_backend_info();
                let available_backends = guard.backend_infos.clone();
                guard.emit(CoreEvent::BackendChanged {
                    active_backend,
                    available_backends,
                    activity_status: status,
                });
            }
            Ok(Err(err)) => {
                let normalized = err.with_scope(ErrorScope::Backend);
                guard.record_error(normalized, "Backend unavailable");
                let active_backend = guard.active_backend_info();
                let available_backends = guard.backend_infos.clone();
                guard.emit(CoreEvent::BackendChanged {
                    active_backend,
                    available_backends,
                    activity_status: "Backend unavailable".to_string(),
                });
            }
            Err(_) => {
                let err = CameraError::backend(
                    "BACKEND_INIT_TIMEOUT",
                    "Backend initialization timed out",
                    "The selected backend did not initialize in time.",
                    false,
                    "Try selecting the backend again.",
                    None,
                );
                guard.record_error(err, "Backend unavailable");
            }
        }

        guard.snapshot()
    }

    /// Graceful bounded shutdown: cancels active operations, cleans up active session,
    /// and shuts down the active backend. Never waits indefinitely.
    pub async fn shutdown(&self) {
        let (backend, session) = {
            let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
            if guard.shutting_down {
                return;
            }
            guard.shutting_down = true;
            if let Some(op) = guard.active_operation.take() {
                op.cancel_source.cancel();
            }
            if let Some(notify) = guard.in_flight_discovery.take() {
                notify.notify_waiters();
            }
            let backend = self.registry.get(&guard.active_backend_id);
            let session = guard.connection.session.clone();
            let _ = guard.commit_connection_change(CameraConnection::default(), "Shutting down…");
            (backend, session)
        };

        if let Some(backend) = backend {
            if let Some(session) = session {
                let _ = tokio::time::timeout(
                    self.config.cleanup_timeout,
                    backend.disconnect(&session, CancellationToken::none()),
                )
                .await;
            }
            let _ = tokio::time::timeout(
                self.config.cleanup_timeout,
                backend.shutdown(CancellationToken::none()),
            )
            .await;
        }
    }

    /// Validate and apply a backend-level signal delivered through `BackendEventSink`.
    fn handle_backend_signal(&self, signal: BackendSignal) {
        let mut guard = self.inner.lock().expect("CameraCore state lock poisoned");
        if guard.shutting_down {
            return;
        }

        match signal {
            BackendSignal::DeviceDisconnected {
                backend_id,
                session_id,
                device_id,
                reason,
            } => {
                // Validate active backend identity.
                if guard.active_backend_id != backend_id {
                    return;
                }
                // Validate active session & device identity (reject stale signals).
                let session_matches = guard
                    .connection
                    .session
                    .as_ref()
                    .is_some_and(|s| s.session_id == session_id && s.device_id == device_id);
                let device_matches = guard
                    .connection
                    .active_device
                    .as_ref()
                    .is_some_and(|d| d.id == device_id);

                if !session_matches || !device_matches {
                    return;
                }

                // Deduplicate identical disconnect signals.
                let dedup_key = format!("{}:{}:{}", backend_id, session_id, device_id);
                if guard.last_disconnect_signal_key.as_deref() == Some(&dedup_key) {
                    return;
                }
                guard.last_disconnect_signal_key = Some(dedup_key);

                // Cancel any in-flight operation tied to the lost session.
                if let Some(op) = guard.active_operation.take() {
                    op.cancel_source.cancel();
                    guard.emit(CoreEvent::OperationFinished {
                        operation_id: op.info.operation_id,
                        kind: op.info.kind,
                        succeeded: false,
                        cancelled: true,
                        activity_status: "Camera disconnected unexpectedly".to_string(),
                    });
                }

                guard.logger.log(
                    LogLevel::Warning,
                    "Connection",
                    format!("Camera disconnected unexpectedly: {}", reason),
                    Some(format!(
                        "session_id={}, device_id={}",
                        session_id, device_id
                    )),
                );

                // Session cleanup + capability reset + standby/unexpected_disconnect classification.
                let reason_low = reason.to_ascii_lowercase();
                let still_on_usb = guard.devices.iter().any(|d| d.id == device_id);
                let standby_detected = still_on_usb
                    || reason_low.contains("standby")
                    || reason_low.contains("sleep");

                let next_conn = CameraConnection {
                    state: ConnectionState::Disconnected,
                    active_device: None,
                    session: None,
                    device_info: None,
                    capabilities: CameraCapabilities::unknown(),
                    telemetry: None,
                    last_error: None,
                    unexpected_disconnect: true,
                    standby_detected,
                };
                let status_label = if standby_detected {
                    "Camera entered standby"
                } else {
                    "Camera disconnected unexpectedly"
                };
                let _ = guard.commit_connection_change(next_conn, status_label);
            }
            BackendSignal::HealthChanged {
                backend_id,
                health,
                detail,
            } => {
                if guard.active_backend_id != backend_id {
                    return;
                }
                let mut changed = false;
                if let Some(info) = guard.backend_infos.iter_mut().find(|b| b.id == backend_id) {
                    if info.health != health || info.status_message != detail {
                        info.health = health;
                        info.status_message = detail.clone();
                        changed = true;
                    }
                }
                if !changed {
                    return;
                }
                if health == BackendHealth::Unavailable {
                    let err = CameraError::backend(
                        "BACKEND_UNAVAILABLE",
                        "Camera backend became unavailable",
                        detail.clone().unwrap_or_else(|| {
                            "The active camera backend reported unavailable.".to_string()
                        }),
                        false,
                        "Try switching backends or restarting TetherDesk.",
                        detail,
                    );
                    guard.record_error(err, "Backend unavailable");
                } else {
                    guard.backend_error = None;
                }
                let active_backend = guard.active_backend_info();
                let available_backends = guard.backend_infos.clone();
                let status = guard.activity_status.clone();
                guard.emit(CoreEvent::BackendChanged {
                    active_backend,
                    available_backends,
                    activity_status: status,
                });
            }
            BackendSignal::DeviceInfoChanged {
                backend_id,
                session_id,
                device_id,
                info,
            } => {
                if guard.active_backend_id != backend_id
                    || !Self::is_session_active(&guard, &backend_id, &session_id)
                    || guard
                        .connection
                        .active_device
                        .as_ref()
                        .is_none_or(|d| d.id != device_id)
                {
                    return;
                }
                if guard.connection.device_info.as_ref() == Some(&info) {
                    return;
                }
                guard.connection.device_info = Some(info.clone());
                let status = guard.activity_status.clone();
                guard.emit(CoreEvent::DeviceInfoUpdated {
                    device_info: info,
                    activity_status: status,
                });
            }
            BackendSignal::CapabilitiesChanged {
                backend_id,
                session_id,
                device_id,
                capabilities,
            } => {
                if guard.active_backend_id != backend_id
                    || !Self::is_session_active(&guard, &backend_id, &session_id)
                    || guard
                        .connection
                        .active_device
                        .as_ref()
                        .is_none_or(|d| d.id != device_id)
                {
                    return;
                }
                if guard.connection.capabilities == capabilities {
                    return;
                }
                guard.connection.capabilities = capabilities.clone();
                guard.emit(CoreEvent::CapabilitiesUpdated { capabilities });
            }
            BackendSignal::TelemetryUpdated {
                backend_id,
                session_id,
                device_id,
                telemetry,
            } => {
                if guard.active_backend_id != backend_id
                    || !Self::is_session_active(&guard, &backend_id, &session_id)
                    || guard
                        .connection
                        .active_device
                        .as_ref()
                        .is_none_or(|d| d.id != device_id)
                {
                    return;
                }
                if guard.connection.telemetry.as_ref() == Some(&telemetry) {
                    return;
                }
                guard.connection.telemetry = Some(telemetry.clone());
                guard.emit(CoreEvent::TelemetryUpdated { telemetry });
            }
            BackendSignal::TransferStatusChanged {
                backend_id,
                session_id,
                device_id,
                state,
                progress,
                filename,
                detail,
            } => {
                if guard.active_backend_id != backend_id
                    || !Self::is_session_active(&guard, &backend_id, &session_id)
                    || guard
                        .connection
                        .active_device
                        .as_ref()
                        .is_none_or(|d| d.id != device_id)
                {
                    return;
                }
                guard.emit(CoreEvent::TransferStatusChanged {
                    state,
                    progress,
                    filename,
                    detail,
                });
            }
            BackendSignal::PhotoTransferred {
                backend_id,
                session_id,
                device_id,
                photo,
            } => {
                if guard.active_backend_id != backend_id
                    || !Self::is_session_active(&guard, &backend_id, &session_id)
                    || guard
                        .connection
                        .active_device
                        .as_ref()
                        .is_none_or(|d| d.id != device_id)
                {
                    return;
                }
                let photo = *photo;
                guard.logger.log(
                    LogLevel::Success,
                    "Transfer",
                    format!(
                        "Transferred {} ({} bytes).",
                        photo.filename, photo.file_size_bytes
                    ),
                    Some(format!(
                        "handle=0x{:08X}, path={}",
                        photo.object_handle, photo.file_path
                    )),
                );
                guard.emit(CoreEvent::PhotoTransferred { photo });
            }
            BackendSignal::DevicesSnapshot {
                backend_id,
                devices: raw_devices,
            } => {
                if guard.active_backend_id != backend_id {
                    return;
                }

                // Deduplicate incoming devices by id while preserving order.
                let mut seen = HashSet::new();
                let deduped: Vec<CameraDevice> = raw_devices
                    .into_iter()
                    .filter(|d| seen.insert(d.id.clone()))
                    .collect();

                let old_ids: HashSet<String> = guard.devices.iter().map(|d| d.id.clone()).collect();
                let new_ids: HashSet<String> = deduped.iter().map(|d| d.id.clone()).collect();

                let added_ids: Vec<String> = deduped
                    .iter()
                    .filter(|d| !old_ids.contains(&d.id))
                    .map(|d| d.id.clone())
                    .collect();
                let removed_ids: Vec<String> = guard
                    .devices
                    .iter()
                    .filter(|d| !new_ids.contains(&d.id))
                    .map(|d| d.id.clone())
                    .collect();

                // Update discovered device list only when it actually changed (dedup duplicate arrivals).
                if guard.devices != deduped {
                    guard.devices = deduped;

                    if !added_ids.is_empty() {
                        let count = guard.devices.len();
                        guard.logger.log(
                            LogLevel::Success,
                            "Hot-Plug",
                            format!(
                                "Camera detected automatically ({} device{}).",
                                count,
                                if count == 1 { "" } else { "s" }
                            ),
                            Some(format!("added={}", added_ids.join(","))),
                        );
                    }
                    if !removed_ids.is_empty() {
                        guard.logger.log(
                            LogLevel::Info,
                            "Hot-Plug",
                            "USB camera removed.",
                            Some(format!("removed={}", removed_ids.join(","))),
                        );
                    }

                    let status = if guard.connection.state == ConnectionState::Connected
                        && guard
                            .connection
                            .active_device
                            .as_ref()
                            .is_some_and(|active| new_ids.contains(&active.id))
                    {
                        guard.activity_status.clone()
                    } else if guard.devices.is_empty() {
                        "No camera detected".to_string()
                    } else {
                        format!("Camera ready ({} detected)", guard.devices.len())
                    };

                    let devices_snapshot = guard.devices.clone();
                    guard.activity_status = status.clone();
                    guard.emit(CoreEvent::DevicesUpdated {
                        devices: devices_snapshot,
                        added_ids: added_ids.clone(),
                        removed_ids: removed_ids.clone(),
                        activity_status: status,
                    });
                }

                // If a previously disconnected camera is plugged back in while Disconnected,
                // clear stale unexpected_disconnect banner so it returns cleanly to Ready.
                if guard.connection.state == ConnectionState::Disconnected
                    && guard.connection.unexpected_disconnect
                    && !added_ids.is_empty()
                {
                    let mut ready_conn = guard.connection.clone();
                    ready_conn.unexpected_disconnect = false;
                    let _ = guard.commit_connection_change(ready_conn, "Camera ready to connect");
                }

                // Check whether the currently active (Connected / Connecting / Reconnecting)
                // device was physically removed or replaced.
                let active_removed = guard
                    .connection
                    .active_device
                    .as_ref()
                    .is_some_and(|active| !new_ids.contains(&active.id));

                if active_removed
                    && matches!(
                        guard.connection.state,
                        ConnectionState::Connected
                            | ConnectionState::Connecting
                            | ConnectionState::Reconnecting
                    )
                {
                    // Cancel any in-flight operation tied to the removed device so stale
                    // completions can never restore a removed camera to Connected.
                    if let Some(op) = guard.active_operation.take() {
                        op.cancel_source.cancel();
                        guard.emit(CoreEvent::OperationFinished {
                            operation_id: op.info.operation_id,
                            kind: op.info.kind,
                            succeeded: false,
                            cancelled: true,
                            activity_status: "Camera disconnected".to_string(),
                        });
                    }

                    let session_to_release = guard.connection.session.clone();
                    guard.operation_error = None;
                    guard.logger.log(
                        LogLevel::Warning,
                        "Hot-Plug",
                        "Active camera was unplugged; releasing session and resetting capabilities.",
                        session_to_release
                            .as_ref()
                            .map(|s| format!("session_id={}", s.session_id)),
                    );

                    let next_conn = CameraConnection {
                        state: ConnectionState::Disconnected,
                        active_device: None,
                        session: None,
                        device_info: None,
                        capabilities: CameraCapabilities::unknown(),
                        telemetry: None,
                        last_error: None,
                        unexpected_disconnect: true,
                        standby_detected: false,
                    };
                    let _ = guard.commit_connection_change(next_conn, "Camera disconnected");

                    // Release backend session resources asynchronously with bounded cleanup deadline.
                    if let (Some(session), Some(backend)) =
                        (session_to_release, self.registry.get(&backend_id))
                    {
                        let cleanup_timeout = self.config.cleanup_timeout;
                        drop(guard);
                        if let Ok(handle) = tokio::runtime::Handle::try_current() {
                            handle.spawn(async move {
                                let _ = tokio::time::timeout(
                                    cleanup_timeout,
                                    backend.disconnect(&session, CancellationToken::none()),
                                )
                                .await;
                            });
                        }
                    }
                }
            }
            BackendSignal::DiscoveryFailed { backend_id, error } => {
                if guard.active_backend_id != backend_id {
                    return;
                }
                let op_err = error.with_scope(ErrorScope::Operation);
                guard.record_error(op_err, "USB discovery temporarily unavailable");
            }
        }
    }

    fn is_current_op(guard: &CoreInner, backend_id: &str, op_id: u64) -> bool {
        guard.active_backend_id == backend_id
            && guard
                .active_operation
                .as_ref()
                .is_some_and(|op| op.info.operation_id == op_id)
    }

    fn is_session_active(guard: &CoreInner, backend_id: &str, session_id: &str) -> bool {
        guard.active_backend_id == backend_id
            && guard.connection.state == ConnectionState::Connected
            && guard
                .connection
                .session
                .as_ref()
                .is_some_and(|s| s.session_id == session_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::backend::{
        CameraBackend, HardwareCameraBackend, MockCameraBackend, MockScenario,
    };
    use crate::camera::types::CapabilitySupport;
    use crate::camera::usb_discovery::{
        NIKON_D5000_PRODUCT_ID, NIKON_VENDOR_ID, identify_usb_device,
    };

    fn make_mock_core(
        scenario: MockScenario,
        config: CameraCoreConfig,
    ) -> (Arc<CameraCore>, Arc<MockCameraBackend>) {
        let mock = Arc::new(MockCameraBackend::with_scenario(scenario));
        let mut registry = BackendRegistry::new();
        registry.register(Arc::clone(&mock) as Arc<dyn super::super::backend::CameraBackend>);
        registry.register(Arc::new(HardwareCameraBackend::new()));
        let core = CameraCore::with_config(registry, Some(MockCameraBackend::ID), config);
        (core, mock)
    }

    #[test]
    fn usb_identification_distinguishes_d5000_and_other_nikon() {
        let d5000 = identify_usb_device(1, 2, NIKON_VENDOR_ID, NIKON_D5000_PRODUCT_ID, None, None)
            .expect("should detect Nikon D5000");
        assert_eq!(d5000.model.as_deref(), Some("Nikon D5000"));
        let diag = d5000.transport_diagnostics.as_ref().unwrap();
        assert_eq!(
            diag.metadata.get("identified").map(String::as_str),
            Some("true")
        );
        assert_eq!(
            diag.metadata.get("isTargetModel").map(String::as_str),
            Some("true")
        );

        let other_nikon = identify_usb_device(1, 3, NIKON_VENDOR_ID, 0x0499, None, None)
            .expect("should detect generic Nikon");
        assert!(other_nikon.model.is_none()); // Never invents unknown model
        let other_diag = other_nikon.transport_diagnostics.as_ref().unwrap();
        assert_eq!(
            other_diag.metadata.get("identified").map(String::as_str),
            Some("false")
        );

        let non_nikon = identify_usb_device(1, 4, 0x1234, 0x5678, None, None);
        assert!(non_nikon.is_none());
    }

    #[test]
    fn fsm_validates_legal_and_illegal_transitions() {
        assert!(can_transition(
            ConnectionState::Disconnected,
            ConnectionState::Connecting
        ));
        assert!(can_transition(
            ConnectionState::Connecting,
            ConnectionState::Connected
        ));
        assert!(can_transition(
            ConnectionState::Connected,
            ConnectionState::Disconnecting
        ));
        assert!(can_transition(
            ConnectionState::Disconnecting,
            ConnectionState::Disconnected
        ));
        assert!(can_transition(
            ConnectionState::Connected,
            ConnectionState::Reconnecting
        ));
        assert!(can_transition(
            ConnectionState::Error,
            ConnectionState::Connecting
        ));

        // Illegal transitions
        assert!(!can_transition(
            ConnectionState::Disconnected,
            ConnectionState::Connected
        ));
        assert!(!can_transition(
            ConnectionState::Disconnected,
            ConnectionState::Disconnecting
        ));
        assert!(!can_transition(
            ConnectionState::Error,
            ConnectionState::Connected
        ));
        assert!(!can_transition(
            ConnectionState::Disconnecting,
            ConnectionState::Connected
        ));
    }

    #[tokio::test]
    async fn scenario_01_normal_initialization_and_contract_health() {
        let (core, mock) = make_mock_core(
            MockScenario::NormalInitialization,
            CameraCoreConfig::default(),
        );
        let snap = core.initialize().await;
        assert_eq!(snap.active_backend.id, MockCameraBackend::ID);
        assert_eq!(snap.active_backend.health, BackendHealth::Ready);
        assert!(snap.backend_error.is_none());

        let health = mock
            .check_health(CancellationToken::none())
            .await
            .expect("health check should succeed");
        assert_eq!(health, BackendHealth::Ready);
    }

    #[tokio::test]
    async fn scenario_02_empty_discovery() {
        let (core, _) = make_mock_core(MockScenario::EmptyDiscovery, CameraCoreConfig::default());
        core.initialize().await;
        let snap = core.discover_devices().await;
        assert!(snap.devices.is_empty());
        assert_eq!(snap.connection.state, ConnectionState::Disconnected);
        assert!(snap.operation_error.is_none());

        // Connecting with no devices reports NO_CAMERA_DETECTED
        let conn = core.connect_camera(None).await;
        assert_eq!(conn.connection.state, ConnectionState::Error);
        assert_eq!(
            conn.connection.last_error.as_ref().unwrap().code,
            "NO_CAMERA_DETECTED"
        );
    }

    #[tokio::test]
    async fn scenario_03_single_device_full_lifecycle() {
        let (core, mock) = make_mock_core(
            MockScenario::SingleDeviceDiscovery,
            CameraCoreConfig::default(),
        );
        core.initialize().await;

        let discovered = core.discover_devices().await;
        assert_eq!(discovered.devices.len(), 1);
        assert_eq!(discovered.connection.state, ConnectionState::Disconnected);

        let connected = core.connect_camera(None).await;
        assert_eq!(connected.connection.state, ConnectionState::Connected);
        assert!(connected.connection.session.is_some());
        assert!(connected.connection.device_info.is_some());
        assert!(
            connected
                .connection
                .device_info
                .as_ref()
                .unwrap()
                .verified_by_device
        );
        assert_eq!(
            connected.connection.capabilities.device_info,
            CapabilitySupport::Supported
        );
        assert_eq!(
            connected.connection.capabilities.remote_shutter,
            CapabilitySupport::Unsupported
        );
        assert_eq!(
            connected.connection.capabilities.battery_level,
            CapabilitySupport::Unknown
        );

        let disconnected = core.disconnect_camera().await;
        assert_eq!(disconnected.connection.state, ConnectionState::Disconnected);
        assert!(disconnected.connection.session.is_none());
        assert_eq!(
            disconnected.connection.capabilities,
            CameraCapabilities::unknown()
        );
        assert_eq!(mock.disconnect_call_count(), 1);
    }

    #[tokio::test]
    async fn scenario_04_multiple_devices_and_single_session_enforcement() {
        let (core, _) = make_mock_core(
            MockScenario::MultipleDeviceDiscovery,
            CameraCoreConfig::default(),
        );
        core.initialize().await;

        let discovered = core.discover_devices().await;
        assert_eq!(discovered.devices.len(), 2);

        let first_id = discovered.devices[0].id.clone();
        let second_id = discovered.devices[1].id.clone();

        let connected = core.connect_camera(Some(first_id.clone())).await;
        assert_eq!(connected.connection.state, ConnectionState::Connected);
        assert_eq!(
            connected.connection.active_device.as_ref().unwrap().id,
            first_id
        );

        // Attempting to connect a second device while one is active must be rejected cleanly.
        let rejected = core.connect_camera(Some(second_id)).await;
        assert_eq!(rejected.connection.state, ConnectionState::Connected);
        assert_eq!(
            rejected.operation_error.as_ref().unwrap().code,
            "SESSION_ALREADY_ACTIVE"
        );
        assert_eq!(
            rejected.operation_error.as_ref().unwrap().scope,
            ErrorScope::Operation
        );
    }

    #[tokio::test]
    async fn scenario_05_duplicate_device_discovery_is_deduplicated() {
        let (core, _) = make_mock_core(
            MockScenario::DuplicateDeviceDiscovery,
            CameraCoreConfig::default(),
        );
        core.initialize().await;

        let discovered = core.discover_devices().await;
        assert_eq!(discovered.devices.len(), 1);
    }

    #[tokio::test]
    async fn scenario_06_connection_failure() {
        let (core, _) =
            make_mock_core(MockScenario::ConnectionFailure, CameraCoreConfig::default());
        core.initialize().await;
        core.discover_devices().await;

        let failed = core.connect_camera(None).await;
        assert_eq!(failed.connection.state, ConnectionState::Error);
        assert_eq!(
            failed.connection.last_error.as_ref().unwrap().code,
            "MOCK_CONNECTION_FAILED"
        );
        assert_eq!(
            failed.connection.last_error.as_ref().unwrap().scope,
            ErrorScope::Connection
        );
    }

    #[tokio::test]
    async fn scenario_07_connection_timeout_transitions_to_error() {
        let cfg = CameraCoreConfig {
            connect_timeout: Duration::from_millis(60),
            cleanup_timeout: Duration::from_millis(100),
            ..CameraCoreConfig::default()
        };
        let (core, _) = make_mock_core(MockScenario::ConnectionTimeout, cfg);
        core.initialize().await;
        core.discover_devices().await;

        let timed_out = core.connect_camera(None).await;
        assert_eq!(timed_out.connection.state, ConnectionState::Error);
        assert_eq!(
            timed_out.connection.last_error.as_ref().unwrap().code,
            "CONNECTION_TIMEOUT"
        );
    }

    #[tokio::test]
    async fn scenario_08_user_cancellation_transitions_to_disconnected() {
        let (core, mock) =
            make_mock_core(MockScenario::UserCancellation, CameraCoreConfig::default());
        core.initialize().await;
        core.discover_devices().await;

        let core_clone = Arc::clone(&core);
        let connect_task = tokio::spawn(async move { core_clone.connect_camera(None).await });

        // Deterministically wait until the backend enters `connect`.
        mock.wait_until_connect_entered().await;
        assert!(core.cancel_active_operation());

        let result = connect_task.await.unwrap();
        assert_eq!(result.connection.state, ConnectionState::Disconnected);
        assert!(result.connection.last_error.is_none());
        assert!(result.connection.session.is_none());
    }

    #[tokio::test]
    async fn scenario_09_unexpected_disconnect_via_sink_and_stale_signal_rejection() {
        let (core, mock) = make_mock_core(
            MockScenario::UnexpectedDisconnection,
            CameraCoreConfig::default(),
        );
        core.initialize().await;
        let connected = core.connect_camera(None).await;
        assert_eq!(connected.connection.state, ConnectionState::Connected);

        let seq_before_stale = connected.sequence;

        // Stale signal with wrong backend_id or wrong session_id must be ignored.
        mock.emit_raw_signal(BackendSignal::DeviceDisconnected {
            backend_id: "other-backend".to_string(),
            session_id: connected
                .connection
                .session
                .as_ref()
                .unwrap()
                .session_id
                .clone(),
            device_id: connected
                .connection
                .active_device
                .as_ref()
                .unwrap()
                .id
                .clone(),
            reason: "wrong backend".to_string(),
        });
        mock.emit_raw_signal(BackendSignal::DeviceDisconnected {
            backend_id: MockCameraBackend::ID.to_string(),
            session_id: "stale-session-999".to_string(),
            device_id: connected
                .connection
                .active_device
                .as_ref()
                .unwrap()
                .id
                .clone(),
            reason: "stale session".to_string(),
        });
        assert_eq!(core.snapshot().sequence, seq_before_stale);
        assert_eq!(core.snapshot().connection.state, ConnectionState::Connected);

        // Valid unexpected disconnect signal cleans up session & resets capabilities.
        assert!(mock.trigger_unexpected_disconnect("USB cable unplugged"));
        let after = core.snapshot();
        assert_eq!(after.connection.state, ConnectionState::Disconnected);
        assert!(after.connection.session.is_none());
        assert!(after.connection.unexpected_disconnect);
        assert_eq!(after.connection.capabilities, CameraCapabilities::unknown());

        // Duplicate disconnect signal must not emit another event.
        let seq_after_disconnect = after.sequence;
        mock.emit_raw_signal(BackendSignal::DeviceDisconnected {
            backend_id: MockCameraBackend::ID.to_string(),
            session_id: connected
                .connection
                .session
                .as_ref()
                .unwrap()
                .session_id
                .clone(),
            device_id: connected
                .connection
                .active_device
                .as_ref()
                .unwrap()
                .id
                .clone(),
            reason: "duplicate".to_string(),
        });
        assert_eq!(core.snapshot().sequence, seq_after_disconnect);
    }

    #[tokio::test]
    async fn scenario_10_backend_unavailable_normalizes_backend_error() {
        let (core, _) = make_mock_core(
            MockScenario::BackendUnavailable,
            CameraCoreConfig::default(),
        );
        let snap = core.initialize().await;
        assert_eq!(snap.active_backend.health, BackendHealth::Unavailable);
        let err = snap.backend_error.expect("backend_error should be set");
        assert_eq!(err.scope, ErrorScope::Backend);
        assert_eq!(err.code, "BACKEND_UNAVAILABLE");
    }

    #[tokio::test]
    async fn failed_device_info_does_not_disconnect_healthy_camera() {
        let (core, mock) = make_mock_core(
            MockScenario::SingleDeviceDiscovery,
            CameraCoreConfig::default(),
        );
        core.initialize().await;
        let connected = core.connect_camera(None).await;
        assert_eq!(connected.connection.state, ConnectionState::Connected);

        mock.set_fail_device_info(true);
        let refreshed = core.read_device_info().await;
        assert_eq!(refreshed.connection.state, ConnectionState::Connected);
        assert!(refreshed.connection.session.is_some());
        assert!(refreshed.connection.last_error.is_none());
        let op_err = refreshed
            .operation_error
            .expect("operation_error should be set");
        assert_eq!(op_err.scope, ErrorScope::Operation);
        assert_eq!(op_err.code, "MOCK_DEVICE_INFO_FAILED");
    }

    #[tokio::test]
    async fn concurrent_discovery_coalesces_to_single_backend_call() {
        let (core, mock) = make_mock_core(
            MockScenario::SingleDeviceDiscovery,
            CameraCoreConfig::default(),
        );
        core.initialize().await;
        mock.set_block_discovery(true);

        let c1 = Arc::clone(&core);
        let c2 = Arc::clone(&core);

        let t1 = tokio::spawn(async move { c1.discover_devices().await });
        mock.wait_until_discover_entered().await;

        let t2 = tokio::spawn(async move { c2.discover_devices().await });
        tokio::task::yield_now().await;

        mock.release_discovery();

        let (s1, s2) = tokio::join!(t1, t2);
        assert_eq!(s1.unwrap().devices.len(), 1);
        assert_eq!(s2.unwrap().devices.len(), 1);
        assert_eq!(mock.discover_call_count(), 1);
    }

    #[tokio::test]
    async fn discovery_is_non_destructive_and_handles_active_device_removal() {
        let (core, mock) = make_mock_core(
            MockScenario::SingleDeviceDiscovery,
            CameraCoreConfig::default(),
        );
        core.initialize().await;
        core.connect_camera(None).await;
        assert_eq!(core.snapshot().connection.state, ConnectionState::Connected);

        // Discovery while connected with device still present preserves Connected state.
        let still_connected = core.discover_devices().await;
        assert_eq!(still_connected.connection.state, ConnectionState::Connected);

        // When active device disappears from discovery, Core cleans up the session.
        mock.set_scenario(MockScenario::EmptyDiscovery);
        let removed = core.discover_devices().await;
        assert_eq!(removed.connection.state, ConnectionState::Disconnected);
        assert!(removed.connection.unexpected_disconnect);
        assert!(removed.connection.session.is_none());
        assert_eq!(mock.disconnect_call_count(), 1);
    }

    #[tokio::test]
    async fn event_sequencing_is_strictly_monotonic_and_deduplicates_noops() {
        let (core, _) = make_mock_core(
            MockScenario::SingleDeviceDiscovery,
            CameraCoreConfig::default(),
        );
        let mut rx = core.subscribe();

        core.initialize().await;
        core.connect_camera(None).await;

        // Disconnecting twice: second disconnect must produce no extra events.
        let after_first_disconnect = core.disconnect_camera().await;
        let seq_after_first = after_first_disconnect.sequence;
        let after_second_disconnect = core.disconnect_camera().await;
        assert_eq!(after_second_disconnect.sequence, seq_after_first);

        let mut prev_seq = 0;
        let mut count = 0;
        while let Ok(env) = rx.try_recv() {
            assert_eq!(env.sequence, prev_seq + 1);
            prev_seq = env.sequence;
            count += 1;
        }
        assert!(count > 0);
        assert_eq!(prev_seq, seq_after_first);
    }

    #[tokio::test]
    async fn event_channel_lag_triggers_snapshot_recovery_detection() {
        let cfg = CameraCoreConfig {
            event_channel_capacity: 16,
            ..CameraCoreConfig::default()
        };
        let (core, _) = make_mock_core(MockScenario::SingleDeviceDiscovery, cfg);
        let mut slow_rx = core.subscribe();

        core.initialize().await;
        // Generate > 16 events without reading from `slow_rx`.
        for _ in 0..8 {
            core.connect_camera(None).await;
            core.disconnect_camera().await;
        }

        match slow_rx.recv().await {
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                assert!(skipped > 0);
                // Snapshot recovery returns the authoritative latest state & sequence.
                let recovered = core.snapshot();
                assert_eq!(recovered.connection.state, ConnectionState::Disconnected);
                assert!(recovered.sequence > 16);
            }
            other => panic!("expected Lagged error for slow subscriber, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn backend_switch_and_shutdown_cleanup_cleanly() {
        let (core, mock) = make_mock_core(
            MockScenario::SingleDeviceDiscovery,
            CameraCoreConfig::default(),
        );
        core.initialize().await;
        core.connect_camera(None).await;
        assert_eq!(core.snapshot().connection.state, ConnectionState::Connected);

        let switched = core.switch_backend(HardwareCameraBackend::ID).await;
        assert_eq!(switched.active_backend.id, HardwareCameraBackend::ID);
        assert_eq!(switched.connection.state, ConnectionState::Disconnected);
        assert!(switched.connection.session.is_none());
        assert_eq!(mock.disconnect_call_count(), 1);

        // Shutdown must complete cleanly without hanging.
        core.shutdown().await;
        assert_eq!(
            core.snapshot().connection.state,
            ConnectionState::Disconnected
        );
    }

    #[tokio::test]
    async fn hotplug_start_empty_plugin_dedup_connect_unplug_and_reconnect() {
        // 1. Application starts with no camera.
        let (core, mock) =
            make_mock_core(MockScenario::EmptyDiscovery, CameraCoreConfig::default());
        core.initialize().await;
        let initial = core.discover_devices().await;
        assert!(initial.devices.is_empty());
        assert_eq!(initial.connection.state, ConnectionState::Disconnected);

        // 2 & 3. Camera is plugged in -> detected automatically, does NOT auto-open PTP session.
        let d5000 = MockCameraBackend::sample_d5000_device(1);
        mock.simulate_usb_plug_in(d5000.clone());

        let ready = core.snapshot();
        assert_eq!(ready.devices.len(), 1);
        assert_eq!(ready.devices[0].id, d5000.id);
        assert_eq!(ready.connection.state, ConnectionState::Disconnected);
        assert!(ready.connection.session.is_none());

        // 4. Duplicate arrival event is ignored (no redundant event / sequence bump).
        let seq_after_arrival = ready.sequence;
        mock.simulate_devices_snapshot(vec![d5000.clone(), d5000.clone()]);
        assert_eq!(core.snapshot().sequence, seq_after_arrival);
        assert_eq!(core.snapshot().devices.len(), 1);

        // 8. Camera unplugged while Ready -> returns to Not Detected cleanly.
        mock.simulate_usb_unplug(&d5000.id);
        let after_unplug_ready = core.snapshot();
        assert!(after_unplug_ready.devices.is_empty());
        assert_eq!(
            after_unplug_ready.connection.state,
            ConnectionState::Disconnected
        );
        assert!(!after_unplug_ready.connection.unexpected_disconnect);

        // Plug back in -> Ready again.
        mock.simulate_usb_plug_in(d5000.clone());
        assert_eq!(core.snapshot().devices.len(), 1);

        // 5 & 6. User clicks Connect -> succeeds.
        let connected = core.connect_camera(Some(d5000.id.clone())).await;
        assert_eq!(connected.connection.state, ConnectionState::Connected);
        assert!(connected.connection.session.is_some());

        // 10. Camera unplugged while Connected -> session released, capabilities reset.
        mock.simulate_usb_unplug(&d5000.id);
        tokio::task::yield_now().await;
        let unplugged = core.snapshot();
        assert_eq!(unplugged.connection.state, ConnectionState::Disconnected);
        assert!(unplugged.connection.session.is_none());
        assert!(unplugged.connection.device_info.is_none());
        assert_eq!(
            unplugged.connection.capabilities,
            CameraCapabilities::unknown()
        );
        assert!(unplugged.connection.unexpected_disconnect);
        assert!(unplugged.devices.is_empty());

        // 11. Same camera reconnected -> returns to Ready, clears unexpected_disconnect,
        // does NOT auto-reconnect.
        mock.simulate_usb_plug_in(d5000.clone());
        let reconnected = core.snapshot();
        assert_eq!(reconnected.devices.len(), 1);
        assert_eq!(reconnected.connection.state, ConnectionState::Disconnected);
        assert!(reconnected.connection.session.is_none());
        assert!(!reconnected.connection.unexpected_disconnect);
    }

    #[tokio::test]
    async fn hotplug_unplug_while_connecting_cancels_and_prevents_stale_connect() {
        // 9. Camera is unplugged while Connecting.
        let (core, mock) =
            make_mock_core(MockScenario::UserCancellation, CameraCoreConfig::default());
        core.initialize().await;
        let d5000 = MockCameraBackend::sample_d5000_device(1);
        mock.simulate_devices_snapshot(vec![d5000.clone()]);

        let core_clone = Arc::clone(&core);
        let id = d5000.id.clone();
        let connect_task = tokio::spawn(async move { core_clone.connect_camera(Some(id)).await });

        mock.wait_until_connect_entered().await;
        assert_eq!(
            core.snapshot().connection.state,
            ConnectionState::Connecting
        );

        // Physically unplug while connecting.
        mock.simulate_usb_unplug(&d5000.id);

        let _ = connect_task.await.unwrap();
        let final_snap = core.snapshot();
        assert_eq!(final_snap.connection.state, ConnectionState::Disconnected);
        assert!(final_snap.connection.session.is_none());
        assert!(final_snap.connection.unexpected_disconnect);
        assert!(final_snap.devices.is_empty());
    }

    #[tokio::test]
    async fn hotplug_device_replacement_while_connected_cleans_up_old_session() {
        // 12. Camera is replaced by another USB device while Connected.
        let (core, mock) =
            make_mock_core(MockScenario::EmptyDiscovery, CameraCoreConfig::default());
        core.initialize().await;
        let cam_a = MockCameraBackend::sample_d5000_device(1);
        let cam_b = MockCameraBackend::sample_d5000_device(2);

        mock.simulate_usb_plug_in(cam_a.clone());
        let connected = core.connect_camera(Some(cam_a.id.clone())).await;
        assert_eq!(connected.connection.state, ConnectionState::Connected);

        mock.simulate_usb_replace(&cam_a.id, cam_b.clone());
        tokio::task::yield_now().await;

        let after = core.snapshot();
        assert_eq!(after.connection.state, ConnectionState::Disconnected);
        assert!(after.connection.session.is_none());
        assert!(after.connection.unexpected_disconnect);
        assert_eq!(after.devices.len(), 1);
        assert_eq!(after.devices[0].id, cam_b.id);
    }

    #[tokio::test]
    async fn hotplug_temporary_discovery_failure_recovers_without_disconnecting() {
        // 13. Discovery fails temporarily, healthy connection survives, next arrival recovers.
        let (core, mock) = make_mock_core(
            MockScenario::SingleDeviceDiscovery,
            CameraCoreConfig::default(),
        );
        core.initialize().await;
        let connected = core.connect_camera(None).await;
        assert_eq!(connected.connection.state, ConnectionState::Connected);

        mock.simulate_discovery_error(CameraError::operation(
            "USB_TRANSIENT_BUSY",
            "USB bus busy",
            "Temporary USB enumeration conflict.",
            false,
            "Retrying automatically.",
            None,
        ));

        let during_err = core.snapshot();
        assert_eq!(during_err.connection.state, ConnectionState::Connected);
        assert_eq!(
            during_err.operation_error.as_ref().unwrap().code,
            "USB_TRANSIENT_BUSY"
        );
    }

    #[tokio::test]
    async fn hotplug_repeated_plug_unplug_bursts_and_shutdown_during_active_op() {
        // 17. Repeated plug/unplug bursts do not corrupt state.
        let (core, mock) =
            make_mock_core(MockScenario::EmptyDiscovery, CameraCoreConfig::default());
        core.initialize().await;
        let d5000 = MockCameraBackend::sample_d5000_device(1);

        for _ in 0..10 {
            mock.simulate_usb_plug_in(d5000.clone());
            mock.simulate_usb_unplug(&d5000.id);
        }
        let after_burst = core.snapshot();
        assert!(after_burst.devices.is_empty());
        assert_eq!(after_burst.connection.state, ConnectionState::Disconnected);

        // 18. Application shuts down during an active connect operation cleanly without hanging.
        mock.set_scenario(MockScenario::UserCancellation);
        mock.simulate_devices_snapshot(vec![d5000.clone()]);

        let core_clone = Arc::clone(&core);
        let connect_task = tokio::spawn(async move { core_clone.connect_camera(None).await });

        mock.wait_until_connect_entered().await;
        core.shutdown().await;
        let _ = connect_task.await.unwrap();
        assert_eq!(
            core.snapshot().connection.state,
            ConnectionState::Disconnected
        );
    }

    #[test]
    fn windows_usb_hotplug_monitor_starts_and_shuts_down_cleanly() {
        // 14. Real OS monitor lifecycle: start and clean shutdown with zero hangs or leaks.
        let mut monitor = crate::camera::usb_discovery::UsbHotplugMonitor::start(|_ev| {})
            .expect("Windows USB hot-plug monitor should initialize cleanly");
        monitor.stop();
    }

    #[test]
    fn usb_classification_covers_supported_unsupported_unknown_and_non_camera() {
        use crate::camera::usb_discovery::{build_usb_device_id, classify_usb_device};

        // Nikon D5000 with serial -> Supported + stable serial ID
        let d5000 = classify_usb_device(
            1,
            2,
            NIKON_VENDOR_ID,
            NIKON_D5000_PRODUCT_ID,
            true,
            Some("NIKON".to_string()),
            Some("NIKON DSC D5000".to_string()),
            Some("SN-12345".to_string()),
        )
        .expect("D5000 should be classified");
        assert_eq!(d5000.compatibility, CameraCompatibility::Supported);
        assert_eq!(
            d5000.id,
            build_usb_device_id(
                1,
                2,
                NIKON_VENDOR_ID,
                NIKON_D5000_PRODUCT_ID,
                Some("SN-12345")
            )
        );

        // Other Nikon model -> Unsupported
        let other_nikon = classify_usb_device(
            1,
            3,
            NIKON_VENDOR_ID,
            0x0499,
            true,
            Some("NIKON".to_string()),
            Some("NIKON DSC D750".to_string()),
            None,
        )
        .expect("Other Nikon should be classified");
        assert_eq!(other_nikon.compatibility, CameraCompatibility::Unsupported);

        // Known camera vendor (Canon) with Still Image interface -> Unsupported
        let canon = classify_usb_device(
            1,
            4,
            0x04A9,
            0x3210,
            true,
            Some("Canon Inc.".to_string()),
            Some("Canon EOS 80D".to_string()),
            None,
        )
        .expect("Canon camera should be classified as Unsupported");
        assert_eq!(canon.compatibility, CameraCompatibility::Unsupported);

        // Unidentified USB Still Image device -> Unknown
        let unknown = classify_usb_device(1, 5, 0x1234, 0x9999, true, None, None, None)
            .expect("Generic Still Image device should be Unknown");
        assert_eq!(unknown.compatibility, CameraCompatibility::Unknown);

        // Non-camera USB device (no Still Image interface, not Nikon) -> None
        let keyboard = classify_usb_device(
            1,
            6,
            0x046D,
            0xC52B,
            false,
            Some("Logitech".to_string()),
            Some("USB Receiver".to_string()),
            None,
        );
        assert!(keyboard.is_none());
    }

    #[tokio::test]
    async fn multi_camera_connect_without_explicit_id_is_rejected() {
        let (core, mock) =
            make_mock_core(MockScenario::EmptyDiscovery, CameraCoreConfig::default());
        core.initialize().await;

        let d5000_a = MockCameraBackend::sample_d5000_device(1);
        let d5000_b = MockCameraBackend::sample_d5000_device(2);
        let unsupported = MockCameraBackend::sample_unsupported_camera(1, "Canon EOS 80D");
        let unknown = MockCameraBackend::sample_unknown_camera(1);

        // Case: Two supported cameras
        mock.simulate_devices_snapshot(vec![d5000_a.clone(), d5000_b.clone()]);
        let res = core.connect_camera(None).await;
        assert_eq!(res.connection.state, ConnectionState::Disconnected);
        assert_eq!(
            res.operation_error.as_ref().unwrap().code,
            "AMBIGUOUS_CAMERA_SELECTION"
        );

        // Case: One supported + one unsupported
        mock.simulate_devices_snapshot(vec![d5000_a.clone(), unsupported.clone()]);
        let res = core.connect_camera(None).await;
        assert_eq!(res.connection.state, ConnectionState::Disconnected);
        assert_eq!(
            res.operation_error.as_ref().unwrap().code,
            "AMBIGUOUS_CAMERA_SELECTION"
        );

        // Case: One supported + one unknown
        mock.simulate_devices_snapshot(vec![d5000_a.clone(), unknown.clone()]);
        let res = core.connect_camera(None).await;
        assert_eq!(res.connection.state, ConnectionState::Disconnected);
        assert_eq!(
            res.operation_error.as_ref().unwrap().code,
            "AMBIGUOUS_CAMERA_SELECTION"
        );

        // Explicit selection of supported camera succeeds even when other cameras are attached
        let explicit_ok = core.connect_camera(Some(d5000_a.id.clone())).await;
        assert_eq!(explicit_ok.connection.state, ConnectionState::Connected);
        assert_eq!(
            explicit_ok.connection.active_device.as_ref().unwrap().id,
            d5000_a.id
        );
    }

    #[tokio::test]
    async fn connecting_unsupported_or_unknown_camera_is_rejected() {
        let (core, mock) =
            make_mock_core(MockScenario::EmptyDiscovery, CameraCoreConfig::default());
        core.initialize().await;

        let unsupported = MockCameraBackend::sample_unsupported_camera(1, "Canon EOS 80D");
        mock.simulate_devices_snapshot(vec![unsupported.clone()]);
        let res_unsup = core.connect_camera(Some(unsupported.id.clone())).await;
        assert_eq!(res_unsup.connection.state, ConnectionState::Disconnected);
        assert!(res_unsup.connection.session.is_none());
        assert_eq!(
            res_unsup.operation_error.as_ref().unwrap().code,
            "UNSUPPORTED_CAMERA"
        );

        let unknown = MockCameraBackend::sample_unknown_camera(1);
        mock.simulate_devices_snapshot(vec![unknown.clone()]);
        let res_unk = core.connect_camera(Some(unknown.id.clone())).await;
        assert_eq!(res_unk.connection.state, ConnectionState::Disconnected);
        assert!(res_unk.connection.session.is_none());
        assert_eq!(
            res_unk.operation_error.as_ref().unwrap().code,
            "UNKNOWN_CAMERA_DEVICE"
        );
    }

    #[tokio::test]
    async fn unplugging_connected_camera_with_another_remaining_never_switches_silently() {
        let (core, mock) =
            make_mock_core(MockScenario::EmptyDiscovery, CameraCoreConfig::default());
        core.initialize().await;

        let cam_a = MockCameraBackend::sample_d5000_device(1);
        let cam_b = MockCameraBackend::sample_d5000_device(2);
        mock.simulate_devices_snapshot(vec![cam_a.clone(), cam_b.clone()]);

        let connected = core.connect_camera(Some(cam_a.id.clone())).await;
        assert_eq!(connected.connection.state, ConnectionState::Connected);

        // Unplug cam_a while cam_b remains connected over USB
        mock.simulate_usb_unplug(&cam_a.id);
        tokio::task::yield_now().await;

        let after = core.snapshot();
        assert_eq!(after.connection.state, ConnectionState::Disconnected);
        assert!(after.connection.session.is_none());
        assert!(after.connection.active_device.is_none());
        assert!(after.connection.unexpected_disconnect);
        assert_eq!(after.devices.len(), 1);
        assert_eq!(after.devices[0].id, cam_b.id);
    }
}
