#![allow(clippy::result_large_err)]

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg(test)]
use tokio::sync::Notify;
use tokio::sync::{mpsc, watch};

use super::ptp::UsbPtpFoundation;
use super::types::{
    BackendHealth, BackendInfo, CameraCapabilities, CameraCompatibility, CameraDevice,
    CameraDeviceInfo, CameraError, CameraSession, CameraTelemetry, CapabilitySupport,
    TransferState, TransferredPhoto, TransportDiagnostics, now_epoch_ms,
};
use super::usb_discovery::{
    NIKON_D5000_PRODUCT_ID, NIKON_VENDOR_ID, UsbHotplugEvent, UsbHotplugMonitor,
    enumerate_usb_cameras,
};

/// Boxed future type enabling an object-safe async `CameraBackend` trait without `async-trait`.
pub type BackendFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Lightweight cancellation source backed by `tokio::sync::watch`.
#[derive(Debug)]
pub struct CancellationSource {
    tx: watch::Sender<bool>,
}

/// Cloneable cancellation token propagated to backend operations.
#[derive(Debug, Clone)]
pub struct CancellationToken {
    rx: watch::Receiver<bool>,
}

impl CancellationSource {
    pub fn new() -> (Self, CancellationToken) {
        let (tx, rx) = watch::channel(false);
        (Self { tx }, CancellationToken { rx })
    }

    pub fn cancel(&self) {
        let _ = self.tx.send(true);
    }
}

impl CancellationToken {
    pub fn none() -> Self {
        let (_tx, rx) = watch::channel(false);
        Self { rx }
    }

    pub fn is_cancelled(&self) -> bool {
        *self.rx.borrow()
    }

    pub async fn cancelled(&self) {
        let mut rx = self.rx.clone();
        if *rx.borrow() {
            return;
        }
        while rx.changed().await.is_ok() {
            if *rx.borrow() {
                return;
            }
        }
    }
}

/// Signals emitted by a Camera Engine toward CameraCore through `BackendEventSink`.
/// Backends must never mutate `CoreSnapshot` or emit canonical Core events directly.
#[derive(Debug, Clone)]
pub enum BackendSignal {
    DeviceDisconnected {
        backend_id: String,
        session_id: String,
        device_id: String,
        reason: String,
    },
    DevicesSnapshot {
        backend_id: String,
        devices: Vec<CameraDevice>,
    },
    DiscoveryFailed {
        backend_id: String,
        error: CameraError,
    },
    HealthChanged {
        backend_id: String,
        health: BackendHealth,
        detail: Option<String>,
    },
    DeviceInfoChanged {
        backend_id: String,
        session_id: String,
        device_id: String,
        info: CameraDeviceInfo,
    },
    CapabilitiesChanged {
        backend_id: String,
        session_id: String,
        device_id: String,
        capabilities: CameraCapabilities,
    },
    TelemetryUpdated {
        backend_id: String,
        session_id: String,
        device_id: String,
        telemetry: CameraTelemetry,
    },
    TransferStatusChanged {
        backend_id: String,
        session_id: String,
        device_id: String,
        state: TransferState,
        progress: u8,
        filename: Option<String>,
        detail: Option<String>,
    },
    PhotoTransferred {
        backend_id: String,
        session_id: String,
        device_id: String,
        photo: Box<TransferredPhoto>,
    },
}

/// Boundary sink supplied by CameraCore to each initialized Camera Engine.
pub trait BackendEventSink: Send + Sync {
    fn emit(&self, signal: BackendSignal);
}

/// Object-safe asynchronous backend contract compatible with `Arc<dyn CameraBackend>`.
pub trait CameraBackend: Send + Sync {
    fn info(&self) -> BackendInfo;

    fn initialize<'a>(
        &'a self,
        sink: Arc<dyn BackendEventSink>,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<BackendInfo, CameraError>>;

    fn shutdown<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<(), CameraError>>;

    fn check_health<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<BackendHealth, CameraError>>;

    fn discover_devices<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<Vec<CameraDevice>, CameraError>>;

    fn connect<'a>(
        &'a self,
        device: &'a CameraDevice,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<CameraSession, CameraError>>;

    fn disconnect<'a>(
        &'a self,
        session: &'a CameraSession,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<(), CameraError>>;

    fn get_device_info<'a>(
        &'a self,
        session: &'a CameraSession,
        device: &'a CameraDevice,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<CameraDeviceInfo, CameraError>>;

    fn get_capabilities<'a>(
        &'a self,
        session: &'a CameraSession,
        device: &'a CameraDevice,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<CameraCapabilities, CameraError>>;

    fn trigger_shutter<'a>(
        &'a self,
        _session: &'a CameraSession,
        _device: &'a CameraDevice,
        _cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<(), CameraError>> {
        Box::pin(async move {
            Err(CameraError::operation(
                "REMOTE_SHUTTER_UNSUPPORTED",
                "Remote shutter is not supported",
                "This camera backend does not support remote shutter capture.",
                false,
                "Press the physical shutter button on your camera.",
                None,
            ))
        })
    }
}

/// Registry managing multiple camera backend implementations by ID.
pub struct BackendRegistry {
    order: Vec<String>,
    backends: HashMap<String, Arc<dyn CameraBackend>>,
}

impl BackendRegistry {
    pub fn new() -> Self {
        Self {
            order: Vec::new(),
            backends: HashMap::new(),
        }
    }

    pub fn register(&mut self, backend: Arc<dyn CameraBackend>) {
        let id = backend.info().id;
        if !self.backends.contains_key(&id) {
            self.order.push(id.clone());
        }
        self.backends.insert(id, backend);
    }

    pub fn get(&self, backend_id: &str) -> Option<Arc<dyn CameraBackend>> {
        self.backends.get(backend_id).cloned()
    }

    pub fn list_info(&self) -> Vec<BackendInfo> {
        self.order
            .iter()
            .filter_map(|id| self.backends.get(id).map(|b| b.info()))
            .collect()
    }

    pub fn default_backend_id(&self) -> Option<String> {
        self.order.first().cloned()
    }
}

impl Default for BackendRegistry {
    fn default() -> Self {
        Self::new()
    }
}

pub fn cancelled_error(operation: &str) -> CameraError {
    CameraError::operation(
        "OPERATION_CANCELLED",
        "Operation cancelled",
        format!("The {} operation was cancelled.", operation),
        false,
        "You can start a new operation whenever you are ready.",
        None,
    )
}

// ---------------------------------------------------------------------------
// Hardware Camera Backend (Engine Layer)
// ---------------------------------------------------------------------------

pub struct HardwareCameraBackend {
    ptp: Arc<UsbPtpFoundation>,
    state: Mutex<HardwareBackendState>,
}

struct HardwareBackendState {
    health: BackendHealth,
    sink: Option<Arc<dyn BackendEventSink>>,
    hotplug_monitor: Option<UsbHotplugMonitor>,
    hotplug_cancel: Option<CancellationSource>,
}

impl HardwareCameraBackend {
    pub const ID: &'static str = "hardware";
    const HOTPLUG_DEBOUNCE: Duration = Duration::from_millis(150);

    pub fn new() -> Self {
        Self::with_capture_settings(crate::media::new_shared_capture_settings())
    }

    pub fn with_capture_settings(settings: crate::media::SharedCaptureSettings) -> Self {
        Self {
            ptp: Arc::new(UsbPtpFoundation::with_capture_settings(settings)),
            state: Mutex::new(HardwareBackendState {
                health: BackendHealth::Uninitialized,
                sink: None,
                hotplug_monitor: None,
                hotplug_cancel: None,
            }),
        }
    }

    fn build_info(&self, health: BackendHealth, status_message: Option<String>) -> BackendInfo {
        BackendInfo {
            id: Self::ID.to_string(),
            display_name: "Physical USB".to_string(),
            description: "Connect to a physical DSLR camera over Windows USB.".to_string(),
            is_simulated: false,
            health,
            status_message,
        }
    }
}

impl Default for HardwareCameraBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl CameraBackend for HardwareCameraBackend {
    fn info(&self) -> BackendInfo {
        let health = self
            .state
            .lock()
            .map(|s| s.health)
            .unwrap_or(BackendHealth::Unavailable);
        self.build_info(health, None)
    }

    fn initialize<'a>(
        &'a self,
        sink: Arc<dyn BackendEventSink>,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<BackendInfo, CameraError>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("backend initialization"));
            }

            let usb_ok = tokio::task::spawn_blocking(|| rusb::devices().map(|_| ()))
                .await
                .map_err(|e| {
                    CameraError::backend(
                        "BACKEND_INIT_TASK_FAILED",
                        "USB backend initialization failed",
                        "The hardware USB initialization task terminated unexpectedly.",
                        false,
                        "Try restarting TetherDesk and reconnecting your camera over USB.",
                        Some(e.to_string()),
                    )
                })?;

            if cancel.is_cancelled() {
                return Err(cancelled_error("backend initialization"));
            }

            let (mut health, mut status_msg) = match usb_ok {
                Ok(()) => (
                    BackendHealth::Ready,
                    Some("USB controller ready".to_string()),
                ),
                Err(err) => (
                    BackendHealth::Degraded,
                    Some(format!("USB controller warning: {}", err)),
                ),
            };

            // Stop any previously active hot-plug monitor before starting a new one.
            let old_monitor = {
                if let Ok(mut guard) = self.state.lock() {
                    if let Some(prev_cancel) = guard.hotplug_cancel.take() {
                        prev_cancel.cancel();
                    }
                    guard.hotplug_monitor.take()
                } else {
                    None
                }
            };
            if let Some(mut monitor) = old_monitor {
                let _ = tokio::task::spawn_blocking(move || monitor.stop()).await;
            }

            // Start Windows-native event-driven USB hot-plug monitor.
            let (ev_tx, mut ev_rx) = mpsc::channel::<UsbHotplugEvent>(16);
            let monitor_result = UsbHotplugMonitor::start(move |ev| {
                let _ = ev_tx.try_send(ev);
            });

            let (hotplug_monitor, hotplug_cancel) = match monitor_result {
                Ok(monitor) => {
                    let (cancel_src, cancel_tok) = CancellationSource::new();
                    let sink_for_task = Arc::clone(&sink);
                    tokio::spawn(async move {
                        loop {
                            tokio::select! {
                                _ = cancel_tok.cancelled() => break,
                                maybe_ev = ev_rx.recv() => {
                                    if maybe_ev.is_none() {
                                        break;
                                    }
                                    // Coalesce rapid Windows WM_DEVICECHANGE bursts into a single enumeration.
                                    let debounce = tokio::time::sleep(Self::HOTPLUG_DEBOUNCE);
                                    tokio::pin!(debounce);
                                    loop {
                                        tokio::select! {
                                            _ = cancel_tok.cancelled() => return,
                                            _ = &mut debounce => break,
                                            next = ev_rx.recv() => {
                                                if next.is_none() {
                                                    return;
                                                }
                                            }
                                        }
                                    }

                                    if cancel_tok.is_cancelled() {
                                        break;
                                    }

                                    match tokio::task::spawn_blocking(enumerate_usb_cameras).await {
                                        Ok(Ok(devices)) => {
                                            sink_for_task.emit(BackendSignal::DevicesSnapshot {
                                                backend_id: Self::ID.to_string(),
                                                devices,
                                            });
                                        }
                                        Ok(Err(error)) => {
                                            sink_for_task.emit(BackendSignal::DiscoveryFailed {
                                                backend_id: Self::ID.to_string(),
                                                error,
                                            });
                                        }
                                        Err(join_err) => {
                                            sink_for_task.emit(BackendSignal::DiscoveryFailed {
                                                backend_id: Self::ID.to_string(),
                                                error: CameraError::operation(
                                                    "USB_HOTPLUG_ENUM_FAILED",
                                                    "USB scan interrupted",
                                                    "A hot-plug USB scan worker terminated unexpectedly.",
                                                    false,
                                                    "TetherDesk will retry automatically on the next USB event, or click Refresh.",
                                                    Some(join_err.to_string()),
                                                ),
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    });
                    (Some(monitor), Some(cancel_src))
                }
                Err(err) => {
                    health = BackendHealth::Degraded;
                    status_msg = Some(format!(
                        "USB hot-plug monitor unavailable (manual refresh available): {}",
                        err
                    ));
                    (None, None)
                }
            };

            if let Ok(mut guard) = self.state.lock() {
                guard.health = health;
                guard.sink = Some(sink);
                guard.hotplug_monitor = hotplug_monitor;
                guard.hotplug_cancel = hotplug_cancel;
            }

            Ok(self.build_info(health, status_msg))
        })
    }

    fn shutdown<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<(), CameraError>> {
        Box::pin(async move {
            let monitor = if let Ok(mut guard) = self.state.lock() {
                if let Some(cancel_src) = guard.hotplug_cancel.take() {
                    cancel_src.cancel();
                }
                guard.sink = None;
                guard.health = BackendHealth::Uninitialized;
                guard.hotplug_monitor.take()
            } else {
                None
            };

            if let Some(mut monitor) = monitor {
                let _ = tokio::task::spawn_blocking(move || monitor.stop()).await;
            }
            Ok(())
        })
    }

    fn check_health<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<BackendHealth, CameraError>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("health check"));
            }
            let ok = tokio::task::spawn_blocking(|| rusb::devices().is_ok())
                .await
                .unwrap_or(false);
            let health = if ok {
                BackendHealth::Ready
            } else {
                BackendHealth::Unavailable
            };
            if let Ok(mut guard) = self.state.lock() {
                guard.health = health;
            }
            Ok(health)
        })
    }

    fn discover_devices<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<Vec<CameraDevice>, CameraError>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("discovery"));
            }

            let result = tokio::task::spawn_blocking(enumerate_usb_cameras)
                .await
                .map_err(|e| {
                    CameraError::backend(
                        "USB_DISCOVERY_TASK_FAILED",
                        "USB scan interrupted",
                        "The USB discovery worker stopped unexpectedly.",
                        false,
                        "Try searching for cameras again.",
                        Some(e.to_string()),
                    )
                })??;

            if cancel.is_cancelled() {
                return Err(cancelled_error("discovery"));
            }

            Ok(result)
        })
    }

    fn connect<'a>(
        &'a self,
        device: &'a CameraDevice,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<CameraSession, CameraError>> {
        let ptp = Arc::clone(&self.ptp);
        let device = device.clone();
        let sink = self.state.lock().ok().and_then(|s| s.sink.clone());
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("connection"));
            }

            let session =
                tokio::task::spawn_blocking(move || ptp.open_session(Self::ID, &device, sink))
                    .await
                    .map_err(|e| {
                        CameraError::connection(
                            "CONNECT_TASK_FAILED",
                            "Connection worker interrupted",
                            "The USB connection task stopped unexpectedly.",
                            false,
                            "Try connecting again.",
                            Some(e.to_string()),
                        )
                    })??;

            if cancel.is_cancelled() {
                let _ = self.ptp.close_session(&session);
                return Err(cancelled_error("connection"));
            }

            Ok(session)
        })
    }

    fn disconnect<'a>(
        &'a self,
        session: &'a CameraSession,
        _cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<(), CameraError>> {
        let ptp = Arc::clone(&self.ptp);
        let session = session.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || ptp.close_session(&session))
                .await
                .map_err(|e| {
                    CameraError::connection(
                        "DISCONNECT_TASK_FAILED",
                        "Disconnect worker interrupted",
                        "The USB disconnect task stopped unexpectedly.",
                        false,
                        "Disconnect and reconnect the USB cable if the camera remains busy.",
                        Some(e.to_string()),
                    )
                })?
        })
    }

    fn get_device_info<'a>(
        &'a self,
        session: &'a CameraSession,
        device: &'a CameraDevice,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<CameraDeviceInfo, CameraError>> {
        let ptp = Arc::clone(&self.ptp);
        let session = session.clone();
        let device = device.clone();
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("device info"));
            }
            tokio::task::spawn_blocking(move || ptp.read_device_info(&session, &device))
                .await
                .map_err(|e| {
                    CameraError::operation(
                        "DEVICE_INFO_TASK_FAILED",
                        "Device info worker interrupted",
                        "The device information task stopped unexpectedly.",
                        false,
                        "Try refreshing device information again.",
                        Some(e.to_string()),
                    )
                })?
        })
    }

    fn get_capabilities<'a>(
        &'a self,
        _session: &'a CameraSession,
        _device: &'a CameraDevice,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<CameraCapabilities, CameraError>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("capability query"));
            }
            Ok(self.ptp.capabilities())
        })
    }

    fn trigger_shutter<'a>(
        &'a self,
        session: &'a CameraSession,
        _device: &'a CameraDevice,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<(), CameraError>> {
        let ptp = Arc::clone(&self.ptp);
        let session = session.clone();
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("remote shutter"));
            }
            tokio::task::spawn_blocking(move || ptp.trigger_shutter(&session))
                .await
                .map_err(|e| {
                    CameraError::operation(
                        "REMOTE_SHUTTER_TASK_FAILED",
                        "Remote shutter interrupted",
                        "The remote shutter worker stopped unexpectedly.",
                        false,
                        "Try triggering the shutter again.",
                        Some(e.to_string()),
                    )
                })?
        })
    }
}

// ---------------------------------------------------------------------------
// Runtime Simulated Camera Backend (Zero-Hardware Desktop Workflow Testing)
// ---------------------------------------------------------------------------

struct SimulatedBackendState {
    health: BackendHealth,
    sink: Option<Arc<dyn BackendEventSink>>,
    session_counter: u64,
    shot_counter: u32,
    active_session: Option<CameraSession>,
}

/// Deterministic runtime Simulated Camera backend registered alongside `HardwareCameraBackend`
/// so users can safely test Camera, Studio tethering, shutter triggers, and culling workflows
/// without wearing out a physical DSLR shutter.
pub struct SimulatedCameraBackend {
    state: Mutex<SimulatedBackendState>,
}

impl SimulatedCameraBackend {
    pub const ID: &'static str = "simulated";

    pub fn new() -> Self {
        Self {
            state: Mutex::new(SimulatedBackendState {
                health: BackendHealth::Uninitialized,
                sink: None,
                session_counter: 0,
                shot_counter: 0,
                active_session: None,
            }),
        }
    }

    fn build_info(health: BackendHealth, status_message: Option<String>) -> BackendInfo {
        BackendInfo {
            id: Self::ID.to_string(),
            display_name: "Simulated Camera".to_string(),
            description:
                "Hardware-safe simulated Nikon D5000 backend for desktop workflow and UI testing."
                    .to_string(),
            is_simulated: true,
            health,
            status_message,
        }
    }

    fn simulated_device() -> CameraDevice {
        let mut metadata = BTreeMap::new();
        metadata.insert("busNumber".to_string(), "1".to_string());
        metadata.insert("deviceAddress".to_string(), "4".to_string());
        metadata.insert("vendorId".to_string(), format!("0x{:04X}", NIKON_VENDOR_ID));
        metadata.insert(
            "productId".to_string(),
            format!("0x{:04X}", NIKON_D5000_PRODUCT_ID),
        );
        metadata.insert("simulated".to_string(), "true".to_string());

        CameraDevice {
            id: format!(
                "sim:001:004:{:04X}:{:04X}",
                NIKON_VENDOR_ID, NIKON_D5000_PRODUCT_ID
            ),
            display_name: "Nikon D5000 (Simulated)".to_string(),
            manufacturer: Some("Nikon Corporation".to_string()),
            model: Some("Nikon D5000 (Simulated)".to_string()),
            serial_number: Some("SIM-D5000-0001".to_string()),
            connection_interface: "USB (Simulated)".to_string(),
            identification_status: "Simulated Nikon D5000 ready for workflow testing".to_string(),
            compatibility: CameraCompatibility::Supported,
            compatibility_reason: Some(
                "Built-in simulated camera profile (zero physical shutter wear).".to_string(),
            ),
            transport_diagnostics: Some(TransportDiagnostics {
                transport_kind: "simulated-usb".to_string(),
                endpoint_summary: Some("Simulated Bus 1, Addr 4".to_string()),
                metadata,
            }),
        }
    }

    fn build_simulated_preview_data_url(shot_num: u32, filename: &str) -> String {
        let hue_a = (shot_num * 37) % 360;
        let hue_b = (hue_a + 48) % 360;
        let svg = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='1280' height='853' viewBox='0 0 1280 853'>\
             <defs>\
               <linearGradient id='g' x1='0' y1='0' x2='1' y2='1'>\
                 <stop offset='0%' stop-color='hsl({hue_a},34%,16%)'/>\
                 <stop offset='55%' stop-color='hsl({hue_b},28%,11%)'/>\
                 <stop offset='100%' stop-color='#090b10'/>\
               </linearGradient>\
             </defs>\
             <rect width='1280' height='853' fill='url(#g)'/>\
             <circle cx='640' cy='426' r='220' fill='none' stroke='#e5b057' stroke-opacity='0.35' stroke-width='3'/>\
             <circle cx='640' cy='426' r='110' fill='none' stroke='#e5b057' stroke-opacity='0.55' stroke-width='2'/>\
             <line x1='580' y1='426' x2='700' y2='426' stroke='#e5b057' stroke-opacity='0.5' stroke-width='2'/>\
             <line x1='640' y1='366' x2='640' y2='486' stroke='#e5b057' stroke-opacity='0.5' stroke-width='2'/>\
             <text x='64' y='760' fill='#eef0f4' font-family='Segoe UI, sans-serif' font-size='28' font-weight='600'>{filename} · Simulated Test Frame #{shot_num:04}</text>\
             <text x='64' y='798' fill='#a6adb9' font-family='Consolas, monospace' font-size='20'>Nikon D5000 (Simulated) · 35mm · f/2.8 · 1/250s · ISO 200 · 4288×2848</text>\
             </svg>"
        );
        let mut encoded = String::with_capacity(svg.len() * 2);
        for b in svg.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    encoded.push(b as char);
                }
                _ => encoded.push_str(&format!("%{:02X}", b)),
            }
        }
        format!("data:image/svg+xml;charset=utf-8,{}", encoded)
    }
}

impl Default for SimulatedCameraBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl CameraBackend for SimulatedCameraBackend {
    fn info(&self) -> BackendInfo {
        let health = self
            .state
            .lock()
            .map(|s| s.health)
            .unwrap_or(BackendHealth::Unavailable);
        Self::build_info(health, None)
    }

    fn initialize<'a>(
        &'a self,
        sink: Arc<dyn BackendEventSink>,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<BackendInfo, CameraError>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("backend initialization"));
            }
            if let Ok(mut guard) = self.state.lock() {
                guard.sink = Some(sink);
                guard.health = BackendHealth::Ready;
            }
            Ok(Self::build_info(
                BackendHealth::Ready,
                Some("Simulated camera engine ready".to_string()),
            ))
        })
    }

    fn shutdown<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<(), CameraError>> {
        Box::pin(async move {
            if let Ok(mut guard) = self.state.lock() {
                guard.active_session = None;
                guard.sink = None;
                guard.health = BackendHealth::Uninitialized;
            }
            Ok(())
        })
    }

    fn check_health<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<BackendHealth, CameraError>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("health check"));
            }
            let health = self
                .state
                .lock()
                .map(|g| g.health)
                .unwrap_or(BackendHealth::Unavailable);
            Ok(health)
        })
    }

    fn discover_devices<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<Vec<CameraDevice>, CameraError>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("discovery"));
            }
            Ok(vec![Self::simulated_device()])
        })
    }

    fn connect<'a>(
        &'a self,
        device: &'a CameraDevice,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<CameraSession, CameraError>> {
        let device_id = device.id.clone();
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("connection"));
            }
            let (session, sink) = {
                let mut guard = self.state.lock().map_err(|_| {
                    CameraError::backend(
                        "SIM_LOCK_POISONED",
                        "Simulated backend unavailable",
                        "Simulated camera state lock was poisoned.",
                        false,
                        "Restart TetherDesk.",
                        None,
                    )
                })?;
                guard.session_counter += 1;
                let session = CameraSession {
                    session_id: format!("sim-session-{}", guard.session_counter),
                    backend_id: Self::ID.to_string(),
                    device_id: device_id.clone(),
                    opened_at_ms: now_epoch_ms(),
                    status_summary: "Simulated PTP session active".to_string(),
                };
                guard.active_session = Some(session.clone());
                (session, guard.sink.clone())
            };

            if let Some(sink) = sink {
                sink.emit(BackendSignal::TelemetryUpdated {
                    backend_id: Self::ID.to_string(),
                    session_id: session.session_id.clone(),
                    device_id,
                    telemetry: CameraTelemetry {
                        battery_percent: Some(92),
                        storage_free_bytes: Some(28 * 1024 * 1024 * 1024),
                        storage_max_bytes: Some(32 * 1024 * 1024 * 1024),
                        remaining_shots: Some(1_420),
                        updated_at_ms: now_epoch_ms(),
                    },
                });
            }

            Ok(session)
        })
    }

    fn disconnect<'a>(
        &'a self,
        session: &'a CameraSession,
        _cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<(), CameraError>> {
        let session_id = session.session_id.clone();
        Box::pin(async move {
            if let Ok(mut guard) = self.state.lock() {
                if guard
                    .active_session
                    .as_ref()
                    .is_some_and(|s| s.session_id == session_id)
                {
                    guard.active_session = None;
                }
            }
            Ok(())
        })
    }

    fn get_device_info<'a>(
        &'a self,
        _session: &'a CameraSession,
        device: &'a CameraDevice,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<CameraDeviceInfo, CameraError>> {
        let device = device.clone();
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("device info"));
            }
            Ok(CameraDeviceInfo {
                manufacturer: device.manufacturer.clone(),
                model: device.model.clone(),
                serial_number: device.serial_number.clone(),
                firmware_version: Some("Ver.1.00 (Simulated)".to_string()),
                verified_by_device: true,
                retrieved_at_ms: now_epoch_ms(),
                transport_diagnostics: device.transport_diagnostics.clone(),
            })
        })
    }

    fn get_capabilities<'a>(
        &'a self,
        _session: &'a CameraSession,
        _device: &'a CameraDevice,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<CameraCapabilities, CameraError>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("capability query"));
            }
            Ok(CameraCapabilities {
                ptp_session: CapabilitySupport::Supported,
                device_info: CapabilitySupport::Supported,
                storage_enumeration: CapabilitySupport::Supported,
                object_discovery: CapabilitySupport::Supported,
                image_retrieval: CapabilitySupport::Supported,
                physical_shutter_detection: CapabilitySupport::Supported,
                tethered_transfer: CapabilitySupport::Supported,
                live_view: CapabilitySupport::Unsupported,
                remote_shutter: CapabilitySupport::Supported,
                video_capture: CapabilitySupport::Supported,
                battery_level: CapabilitySupport::Supported,
                storage_info: CapabilitySupport::Supported,
            })
        })
    }

    fn trigger_shutter<'a>(
        &'a self,
        session: &'a CameraSession,
        device: &'a CameraDevice,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<(), CameraError>> {
        let session_id = session.session_id.clone();
        let device_id = device.id.clone();
        let model_name = device
            .model
            .clone()
            .unwrap_or_else(|| "Nikon D5000 (Simulated)".to_string());
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("remote shutter"));
            }
            let (shot_num, sink) = {
                let mut guard = self.state.lock().map_err(|_| {
                    CameraError::operation(
                        "SIM_LOCK_POISONED",
                        "Simulated camera unavailable",
                        "Could not trigger simulated shutter.",
                        false,
                        "Try reconnecting the simulated camera.",
                        None,
                    )
                })?;
                if !guard
                    .active_session
                    .as_ref()
                    .is_some_and(|s| s.session_id == session_id)
                {
                    return Err(CameraError::operation(
                        "SIM_SESSION_INACTIVE",
                        "Simulated session is not active",
                        "Connect the simulated camera before triggering a test capture.",
                        true,
                        "Click Connect Camera in Studio first.",
                        None,
                    ));
                }
                guard.shot_counter += 1;
                (guard.shot_counter, guard.sink.clone())
            };

            let filename = format!("SIM_{:04}.NEF", shot_num);
            if let Some(sink) = sink {
                sink.emit(BackendSignal::TransferStatusChanged {
                    backend_id: Self::ID.to_string(),
                    session_id: session_id.clone(),
                    device_id: device_id.clone(),
                    state: TransferState::Transferring,
                    progress: 50,
                    filename: Some(filename.clone()),
                    detail: Some(format!("Simulating tethered transfer of {}…", filename)),
                });

                let photo = TransferredPhoto {
                    id: format!("sim:{}:{}", shot_num, now_epoch_ms()),
                    storage_id: 1,
                    object_handle: shot_num,
                    filename: filename.clone(),
                    file_path: String::new(),
                    folder: Some("Simulated Session".to_string()),
                    preview_path: None,
                    preview_data_url: Some(Self::build_simulated_preview_data_url(
                        shot_num, &filename,
                    )),
                    format: "NEF".to_string(),
                    file_size_bytes: 11_420_000,
                    width: Some(4288),
                    height: Some(2848),
                    captured_at: None,
                    camera_model: Some(model_name),
                    shutter_speed: Some("1/250s".to_string()),
                    aperture: Some("f/2.8".to_string()),
                    iso: Some("ISO 200".to_string()),
                    focal_length: Some("35mm".to_string()),
                    lens_model: Some("AF-S DX NIKKOR 35mm f/1.8G".to_string()),
                    orientation: Some(1),
                    is_simulated: true,
                    storage_warning: None,
                };

                sink.emit(BackendSignal::PhotoTransferred {
                    backend_id: Self::ID.to_string(),
                    session_id: session_id.clone(),
                    device_id: device_id.clone(),
                    photo: Box::new(photo),
                });
                sink.emit(BackendSignal::TransferStatusChanged {
                    backend_id: Self::ID.to_string(),
                    session_id,
                    device_id,
                    state: TransferState::Completed,
                    progress: 100,
                    filename: Some(filename),
                    detail: Some("Simulated test frame ready in Studio.".to_string()),
                });
            }

            Ok(())
        })
    }
}

// ---------------------------------------------------------------------------
// Deterministic Mock Camera Backend (Engine Layer)
// ---------------------------------------------------------------------------

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockScenario {
    NormalInitialization,
    EmptyDiscovery,
    SingleDeviceDiscovery,
    MultipleDeviceDiscovery,
    DuplicateDeviceDiscovery,
    ConnectionFailure,
    ConnectionTimeout,
    UserCancellation,
    UnexpectedDisconnection,
    BackendUnavailable,
}

#[cfg(test)]
struct MockInternalState {
    scenario: MockScenario,
    health: BackendHealth,
    sink: Option<Arc<dyn BackendEventSink>>,
    session_counter: u64,
    active_session: Option<CameraSession>,
    dynamic_devices: Option<Vec<CameraDevice>>,
    fail_device_info: bool,
    connect_calls: usize,
    disconnect_calls: usize,
    discover_calls: usize,
    connect_entered: bool,
}

#[cfg(test)]
pub struct MockCameraBackend {
    state: Mutex<MockInternalState>,
    connect_entered_notify: Arc<Notify>,
    connect_gate_notify: Arc<Notify>,
    discover_entered_notify: Arc<Notify>,
    discover_gate_notify: Arc<Notify>,
    block_discovery: Mutex<bool>,
}

#[cfg(test)]
impl MockCameraBackend {
    pub const ID: &'static str = "mock";

    pub fn new() -> Self {
        Self::with_scenario(MockScenario::SingleDeviceDiscovery)
    }

    pub fn with_scenario(scenario: MockScenario) -> Self {
        let initial_health = if scenario == MockScenario::BackendUnavailable {
            BackendHealth::Unavailable
        } else {
            BackendHealth::Uninitialized
        };
        Self {
            state: Mutex::new(MockInternalState {
                scenario,
                health: initial_health,
                sink: None,
                session_counter: 0,
                active_session: None,
                dynamic_devices: None,
                fail_device_info: false,
                connect_calls: 0,
                disconnect_calls: 0,
                discover_calls: 0,
                connect_entered: false,
            }),
            connect_entered_notify: Arc::new(Notify::new()),
            connect_gate_notify: Arc::new(Notify::new()),
            discover_entered_notify: Arc::new(Notify::new()),
            discover_gate_notify: Arc::new(Notify::new()),
            block_discovery: Mutex::new(false),
        }
    }

    pub fn set_scenario(&self, scenario: MockScenario) {
        if let Ok(mut guard) = self.state.lock() {
            guard.scenario = scenario;
            guard.dynamic_devices = None;
            if scenario == MockScenario::BackendUnavailable {
                guard.health = BackendHealth::Unavailable;
            } else if guard.health == BackendHealth::Unavailable {
                guard.health = BackendHealth::Ready;
            }
            guard.connect_entered = false;
        }
    }

    /// Construct a deterministic simulated Nikon D5000 device for hot-plug tests.
    pub fn sample_d5000_device(slot: u8) -> CameraDevice {
        let model = if slot <= 1 {
            "Nikon D5000 (Simulated)".to_string()
        } else {
            format!("Nikon D5000 #{} (Simulated)", slot)
        };
        let serial = format!("SIM-D5000-{:04}", slot);
        Self::mock_device(slot, &model, &serial)
    }

    /// Construct a simulated Nikon D5000 without a serial number (bus/address identity only).
    pub fn sample_d5000_without_serial(slot: u8) -> CameraDevice {
        let mut dev = Self::sample_d5000_device(slot);
        dev.serial_number = None;
        if let Some(diag) = dev.transport_diagnostics.as_mut() {
            diag.metadata
                .insert("hasSerialNumber".to_string(), "false".to_string());
        }
        dev
    }

    /// Construct a deterministic simulated unsupported camera (e.g., Canon EOS or other Nikon).
    pub fn sample_unsupported_camera(slot: u8, model_name: &str) -> CameraDevice {
        let mut metadata = BTreeMap::new();
        metadata.insert("busNumber".to_string(), "1".to_string());
        metadata.insert("deviceAddress".to_string(), (slot + 20).to_string());
        metadata.insert("vendorId".to_string(), "0x04A9".to_string());
        metadata.insert("productId".to_string(), format!("0x32{:02X}", slot));
        metadata.insert("hasStillImageInterface".to_string(), "true".to_string());
        metadata.insert("simulated".to_string(), "true".to_string());

        CameraDevice {
            id: format!("mock:001:{:03}:04A9:32{:02X}", slot + 20, slot),
            display_name: model_name.to_string(),
            manufacturer: Some("Canon Inc.".to_string()),
            model: Some(model_name.to_string()),
            serial_number: Some(format!("SIM-UNSUP-{:04}", slot)),
            connection_interface: "USB (Simulated)".to_string(),
            identification_status: format!("Identified as unsupported camera ({})", model_name),
            compatibility: CameraCompatibility::Unsupported,
            compatibility_reason: Some(format!(
                "{} is not supported by this version of TetherDesk. Only Nikon D5000 is currently supported.",
                model_name
            )),
            transport_diagnostics: Some(TransportDiagnostics {
                transport_kind: "simulated-usb".to_string(),
                endpoint_summary: Some(format!("Simulated Bus 1, Addr {}", slot + 20)),
                metadata,
            }),
        }
    }

    /// Construct a deterministic simulated unknown USB imaging device.
    pub fn sample_unknown_camera(slot: u8) -> CameraDevice {
        let mut metadata = BTreeMap::new();
        metadata.insert("busNumber".to_string(), "1".to_string());
        metadata.insert("deviceAddress".to_string(), (slot + 40).to_string());
        metadata.insert("vendorId".to_string(), "0x1234".to_string());
        metadata.insert("productId".to_string(), format!("0x90{:02X}", slot));
        metadata.insert("hasStillImageInterface".to_string(), "true".to_string());
        metadata.insert("simulated".to_string(), "true".to_string());

        CameraDevice {
            id: format!("mock:001:{:03}:1234:90{:02X}", slot + 40, slot),
            display_name: format!("Unknown Imaging Device #{}", slot),
            manufacturer: None,
            model: None,
            serial_number: None,
            connection_interface: "USB (Simulated)".to_string(),
            identification_status: "Unidentified USB imaging device".to_string(),
            compatibility: CameraCompatibility::Unknown,
            compatibility_reason: Some(
                "USB Still Image device detected, but TetherDesk could not positively identify the camera model."
                    .to_string(),
            ),
            transport_diagnostics: Some(TransportDiagnostics {
                transport_kind: "simulated-usb".to_string(),
                endpoint_summary: Some(format!("Simulated Bus 1, Addr {}", slot + 40)),
                metadata,
            }),
        }
    }

    /// Deterministically simulate a USB camera plug-in arrival event.
    pub fn simulate_usb_plug_in(&self, device: CameraDevice) {
        let payload = {
            let Ok(mut guard) = self.state.lock() else {
                return;
            };
            let scenario = guard.scenario;
            let list = guard
                .dynamic_devices
                .get_or_insert_with(|| Self::devices_for_scenario(scenario));
            list.push(device);
            (list.clone(), guard.sink.clone())
        };
        if let (devices, Some(sink)) = payload {
            sink.emit(BackendSignal::DevicesSnapshot {
                backend_id: Self::ID.to_string(),
                devices,
            });
        }
    }

    /// Deterministically simulate a USB camera unplug removal event.
    pub fn simulate_usb_unplug(&self, device_id: &str) {
        let payload = {
            let Ok(mut guard) = self.state.lock() else {
                return;
            };
            let scenario = guard.scenario;
            let list = guard
                .dynamic_devices
                .get_or_insert_with(|| Self::devices_for_scenario(scenario));
            list.retain(|d| d.id != device_id);
            (list.clone(), guard.sink.clone())
        };
        if let (devices, Some(sink)) = payload {
            sink.emit(BackendSignal::DevicesSnapshot {
                backend_id: Self::ID.to_string(),
                devices,
            });
        }
    }

    /// Deterministically simulate replacing one USB camera with another.
    pub fn simulate_usb_replace(&self, old_device_id: &str, new_device: CameraDevice) {
        let payload = {
            let Ok(mut guard) = self.state.lock() else {
                return;
            };
            let scenario = guard.scenario;
            let list = guard
                .dynamic_devices
                .get_or_insert_with(|| Self::devices_for_scenario(scenario));
            list.retain(|d| d.id != old_device_id);
            list.push(new_device);
            (list.clone(), guard.sink.clone())
        };
        if let (devices, Some(sink)) = payload {
            sink.emit(BackendSignal::DevicesSnapshot {
                backend_id: Self::ID.to_string(),
                devices,
            });
        }
    }

    /// Deterministically emit an arbitrary device snapshot (e.g., duplicate arrivals or bursts).
    pub fn simulate_devices_snapshot(&self, devices: Vec<CameraDevice>) {
        let sink = {
            let Ok(mut guard) = self.state.lock() else {
                return;
            };
            guard.dynamic_devices = Some(devices.clone());
            guard.sink.clone()
        };
        if let Some(sink) = sink {
            sink.emit(BackendSignal::DevicesSnapshot {
                backend_id: Self::ID.to_string(),
                devices,
            });
        }
    }

    /// Deterministically emit a transient discovery failure signal.
    pub fn simulate_discovery_error(&self, error: CameraError) {
        let sink = self.state.lock().ok().and_then(|g| g.sink.clone());
        if let Some(sink) = sink {
            sink.emit(BackendSignal::DiscoveryFailed {
                backend_id: Self::ID.to_string(),
                error,
            });
        }
    }

    fn devices_for_scenario(scenario: MockScenario) -> Vec<CameraDevice> {
        match scenario {
            MockScenario::EmptyDiscovery | MockScenario::BackendUnavailable => Vec::new(),
            MockScenario::MultipleDeviceDiscovery => vec![
                Self::mock_device(1, "Nikon D5000 (Simulated)", "SIM-D5000-0001"),
                Self::mock_device(2, "Nikon D5000 Studio B (Simulated)", "SIM-D5000-0002"),
            ],
            MockScenario::DuplicateDeviceDiscovery => {
                let dup = Self::mock_device(1, "Nikon D5000 (Simulated)", "SIM-D5000-0001");
                vec![dup.clone(), dup]
            }
            MockScenario::NormalInitialization
            | MockScenario::SingleDeviceDiscovery
            | MockScenario::ConnectionFailure
            | MockScenario::ConnectionTimeout
            | MockScenario::UserCancellation
            | MockScenario::UnexpectedDisconnection => {
                vec![Self::mock_device(
                    1,
                    "Nikon D5000 (Simulated)",
                    "SIM-D5000-0001",
                )]
            }
        }
    }

    pub fn set_fail_device_info(&self, fail: bool) {
        if let Ok(mut guard) = self.state.lock() {
            guard.fail_device_info = fail;
        }
    }

    pub fn set_block_discovery(&self, block: bool) {
        if let Ok(mut guard) = self.block_discovery.lock() {
            *guard = block;
        }
        if !block {
            self.discover_gate_notify.notify_waiters();
        }
    }

    pub fn release_discovery(&self) {
        self.set_block_discovery(false);
    }

    pub async fn wait_until_discover_entered(&self) {
        self.discover_entered_notify.notified().await;
    }

    pub async fn wait_until_connect_entered(&self) {
        loop {
            let notified = self.connect_entered_notify.notified();
            if self
                .state
                .lock()
                .map(|g| g.connect_entered)
                .unwrap_or(false)
            {
                return;
            }
            notified.await;
        }
    }

    pub fn release_connect_gate(&self) {
        self.connect_gate_notify.notify_waiters();
    }

    pub fn disconnect_call_count(&self) -> usize {
        self.state.lock().map(|g| g.disconnect_calls).unwrap_or(0)
    }

    pub fn discover_call_count(&self) -> usize {
        self.state.lock().map(|g| g.discover_calls).unwrap_or(0)
    }

    /// Deterministically emit an unexpected disconnect signal through the Core's `BackendEventSink`.
    pub fn trigger_unexpected_disconnect(&self, reason: impl Into<String>) -> bool {
        let payload = {
            let mut guard = match self.state.lock() {
                Ok(g) => g,
                Err(_) => return false,
            };
            let session = guard.active_session.take();
            let sink = guard.sink.clone();
            (session, sink)
        };

        if let (Some(session), Some(sink)) = payload {
            sink.emit(BackendSignal::DeviceDisconnected {
                backend_id: Self::ID.to_string(),
                session_id: session.session_id,
                device_id: session.device_id,
                reason: reason.into(),
            });
            return true;
        }
        false
    }

    /// Emit an arbitrary backend signal (useful in tests to verify Core signal validation).
    pub fn emit_raw_signal(&self, signal: BackendSignal) -> bool {
        let sink = self.state.lock().ok().and_then(|g| g.sink.clone());
        if let Some(sink) = sink {
            sink.emit(signal);
            return true;
        }
        false
    }

    fn mock_device(slot: u8, model_name: &str, serial: &str) -> CameraDevice {
        let mut metadata = BTreeMap::new();
        metadata.insert("busNumber".to_string(), "1".to_string());
        metadata.insert("deviceAddress".to_string(), (slot + 3).to_string());
        metadata.insert("vendorId".to_string(), format!("0x{:04X}", NIKON_VENDOR_ID));
        metadata.insert(
            "productId".to_string(),
            format!("0x{:04X}", NIKON_D5000_PRODUCT_ID),
        );
        metadata.insert("simulated".to_string(), "true".to_string());

        CameraDevice {
            id: format!(
                "mock:001:{:03}:{:04X}:{:04X}",
                slot + 3,
                NIKON_VENDOR_ID,
                NIKON_D5000_PRODUCT_ID
            ),
            display_name: model_name.to_string(),
            manufacturer: Some("Nikon Corporation".to_string()),
            model: Some(model_name.to_string()),
            serial_number: Some(serial.to_string()),
            connection_interface: "USB (Simulated)".to_string(),
            identification_status: format!("Simulated {} ready for testing", model_name),
            compatibility: CameraCompatibility::Supported,
            compatibility_reason: Some("Supported target camera (Nikon D5000).".to_string()),
            transport_diagnostics: Some(TransportDiagnostics {
                transport_kind: "simulated-usb".to_string(),
                endpoint_summary: Some(format!("Simulated Bus 1, Addr {}", slot + 3)),
                metadata,
            }),
        }
    }

    fn build_info(health: BackendHealth, status_message: Option<String>) -> BackendInfo {
        BackendInfo {
            id: Self::ID.to_string(),
            display_name: "Simulated Camera".to_string(),
            description: "Deterministic simulated DSLR backend for safe workflow testing."
                .to_string(),
            is_simulated: true,
            health,
            status_message,
        }
    }

    fn unavailable_error() -> CameraError {
        CameraError::backend(
            "BACKEND_UNAVAILABLE",
            "Simulated backend is unavailable",
            "The simulated camera backend is currently marked unavailable.",
            false,
            "Switch backends or re-initialize the camera service.",
            Some("MockScenario::BackendUnavailable".to_string()),
        )
    }
}

#[cfg(test)]
impl Default for MockCameraBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
impl CameraBackend for MockCameraBackend {
    fn info(&self) -> BackendInfo {
        let health = self
            .state
            .lock()
            .map(|s| s.health)
            .unwrap_or(BackendHealth::Unavailable);
        Self::build_info(health, None)
    }

    fn initialize<'a>(
        &'a self,
        sink: Arc<dyn BackendEventSink>,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<BackendInfo, CameraError>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("backend initialization"));
            }

            let mut guard = self.state.lock().map_err(|_| Self::unavailable_error())?;
            guard.sink = Some(sink);

            if guard.scenario == MockScenario::BackendUnavailable {
                guard.health = BackendHealth::Unavailable;
                return Err(Self::unavailable_error());
            }

            guard.health = BackendHealth::Ready;
            Ok(Self::build_info(
                BackendHealth::Ready,
                Some("Simulated backend ready".to_string()),
            ))
        })
    }

    fn shutdown<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<(), CameraError>> {
        Box::pin(async move {
            if let Ok(mut guard) = self.state.lock() {
                guard.active_session = None;
                guard.sink = None;
                guard.health = BackendHealth::Uninitialized;
            }
            Ok(())
        })
    }

    fn check_health<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<BackendHealth, CameraError>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("health check"));
            }
            let guard = self.state.lock().map_err(|_| Self::unavailable_error())?;
            if guard.scenario == MockScenario::BackendUnavailable {
                return Err(Self::unavailable_error());
            }
            Ok(guard.health)
        })
    }

    fn discover_devices<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<Vec<CameraDevice>, CameraError>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("discovery"));
            }

            let scenario = {
                let mut guard = self.state.lock().map_err(|_| Self::unavailable_error())?;
                guard.discover_calls += 1;
                guard.scenario
            };

            if scenario == MockScenario::BackendUnavailable {
                return Err(Self::unavailable_error());
            }

            let should_block = self.block_discovery.lock().map(|b| *b).unwrap_or(false);
            if should_block {
                self.discover_entered_notify.notify_waiters();
                tokio::select! {
                    _ = cancel.cancelled() => {
                        return Err(cancelled_error("discovery"));
                    }
                    _ = self.discover_gate_notify.notified() => {}
                }
            }

            if cancel.is_cancelled() {
                return Err(cancelled_error("discovery"));
            }

            let devices = {
                let guard = self.state.lock().map_err(|_| Self::unavailable_error())?;
                if guard.scenario == MockScenario::BackendUnavailable {
                    return Err(Self::unavailable_error());
                }
                guard
                    .dynamic_devices
                    .clone()
                    .unwrap_or_else(|| Self::devices_for_scenario(guard.scenario))
            };

            Ok(devices)
        })
    }

    fn connect<'a>(
        &'a self,
        device: &'a CameraDevice,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<CameraSession, CameraError>> {
        let device_id = device.id.clone();
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("connection"));
            }

            let scenario = {
                let mut guard = self.state.lock().map_err(|_| Self::unavailable_error())?;
                guard.connect_calls += 1;
                guard.connect_entered = true;
                guard.scenario
            };
            self.connect_entered_notify.notify_waiters();

            match scenario {
                MockScenario::BackendUnavailable => return Err(Self::unavailable_error()),
                MockScenario::ConnectionFailure => {
                    return Err(CameraError::connection(
                        "MOCK_CONNECTION_FAILED",
                        "Simulated connection failure",
                        "The simulated camera rejected the connection handshake.",
                        true,
                        "Switch scenario or retry connection.",
                        Some("MockScenario::ConnectionFailure".to_string()),
                    ));
                }
                MockScenario::ConnectionTimeout | MockScenario::UserCancellation => {
                    // Wait deterministically until cancelled or explicitly released.
                    tokio::select! {
                        _ = cancel.cancelled() => {
                            return Err(cancelled_error("connection"));
                        }
                        _ = self.connect_gate_notify.notified() => {}
                    }
                    if cancel.is_cancelled() {
                        return Err(cancelled_error("connection"));
                    }
                }
                _ => {}
            }

            let mut guard = self.state.lock().map_err(|_| Self::unavailable_error())?;
            guard.session_counter += 1;
            let session = CameraSession {
                session_id: format!("mock-session-{}", guard.session_counter),
                backend_id: Self::ID.to_string(),
                device_id,
                opened_at_ms: now_epoch_ms(),
                status_summary: format!("Simulated session #{} active", guard.session_counter),
            };
            guard.active_session = Some(session.clone());
            Ok(session)
        })
    }

    fn disconnect<'a>(
        &'a self,
        session: &'a CameraSession,
        _cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<(), CameraError>> {
        let session_id = session.session_id.clone();
        Box::pin(async move {
            let mut guard = self.state.lock().map_err(|_| Self::unavailable_error())?;
            guard.disconnect_calls += 1;
            if guard
                .active_session
                .as_ref()
                .is_some_and(|s| s.session_id == session_id)
            {
                guard.active_session = None;
            }
            Ok(())
        })
    }

    fn get_device_info<'a>(
        &'a self,
        session: &'a CameraSession,
        device: &'a CameraDevice,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<CameraDeviceInfo, CameraError>> {
        let device = device.clone();
        let session_id = session.session_id.clone();
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("device info"));
            }

            let (scenario, fail_info, active_matches) = {
                let guard = self.state.lock().map_err(|_| Self::unavailable_error())?;
                let matches = guard
                    .active_session
                    .as_ref()
                    .is_some_and(|s| s.session_id == session_id);
                (guard.scenario, guard.fail_device_info, matches)
            };

            if scenario == MockScenario::BackendUnavailable {
                return Err(Self::unavailable_error());
            }

            if !active_matches {
                return Err(CameraError::operation(
                    "MOCK_SESSION_NOT_OPEN",
                    "Simulated session is not active",
                    "Connect the simulated camera before reading device details.",
                    true,
                    "Connect the camera first.",
                    Some(format!("Unknown session {}", session_id)),
                ));
            }

            if fail_info {
                return Err(CameraError::operation(
                    "MOCK_DEVICE_INFO_FAILED",
                    "Device info query failed",
                    "The simulated camera failed to respond to the device information query.",
                    false,
                    "Your camera connection is still healthy. Try refreshing device info again.",
                    Some("MockCameraBackend fail_device_info=true".to_string()),
                ));
            }

            Ok(CameraDeviceInfo {
                manufacturer: device.manufacturer.clone(),
                model: device.model.clone(),
                serial_number: device
                    .serial_number
                    .clone()
                    .or_else(|| Some("SIM-D5000-0001".to_string())),
                firmware_version: Some("Ver.1.00 (Simulated)".to_string()),
                verified_by_device: true,
                retrieved_at_ms: now_epoch_ms(),
                transport_diagnostics: device.transport_diagnostics.clone(),
            })
        })
    }

    fn get_capabilities<'a>(
        &'a self,
        _session: &'a CameraSession,
        _device: &'a CameraDevice,
        cancel: CancellationToken,
    ) -> BackendFuture<'a, Result<CameraCapabilities, CameraError>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error("capability query"));
            }
            let scenario = self
                .state
                .lock()
                .map(|g| g.scenario)
                .unwrap_or(MockScenario::BackendUnavailable);
            if scenario == MockScenario::BackendUnavailable {
                return Err(Self::unavailable_error());
            }

            Ok(CameraCapabilities {
                ptp_session: CapabilitySupport::Supported,
                device_info: CapabilitySupport::Supported,
                storage_enumeration: CapabilitySupport::Supported,
                object_discovery: CapabilitySupport::Supported,
                image_retrieval: CapabilitySupport::Supported,
                physical_shutter_detection: CapabilitySupport::Supported,
                tethered_transfer: CapabilitySupport::Supported,
                live_view: CapabilitySupport::Supported,
                remote_shutter: CapabilitySupport::Unsupported,
                video_capture: CapabilitySupport::Supported,
                battery_level: CapabilitySupport::Unknown,
                storage_info: CapabilitySupport::Unknown,
            })
        })
    }
}
