#![allow(clippy::result_large_err)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rusb::{Direction, GlobalContext, TransferType};

use super::backend::{BackendEventSink, BackendSignal, CancellationSource, CancellationToken};
use super::exif::extract_exif_metadata;
use super::types::{
    CameraCapabilities, CameraDevice, CameraDeviceInfo, CameraError, CameraSession,
    CameraTelemetry, CapabilitySupport, TransferState, TransferredPhoto, TransportDiagnostics,
    now_epoch_ms,
};
use super::usb_discovery::{USB_CLASS_STILL_IMAGE, extract_usb_bus_address};
use crate::media::{
    CaptureSettings, SharedCaptureSettings, TransferMode, new_shared_capture_settings,
};

// ---------------------------------------------------------------------------
// ISO 15740 PTP Wire Protocol Constants
// ---------------------------------------------------------------------------

pub const PTP_HEADER_LEN: usize = 12;

pub const CONTAINER_COMMAND: u16 = 0x0001;
pub const CONTAINER_DATA: u16 = 0x0002;
pub const CONTAINER_RESPONSE: u16 = 0x0003;
pub const CONTAINER_EVENT: u16 = 0x0004;

// Standard PTP Operation Codes
pub const OP_GET_DEVICE_INFO: u16 = 0x1001;
pub const OP_OPEN_SESSION: u16 = 0x1002;
pub const OP_CLOSE_SESSION: u16 = 0x1003;
pub const OP_GET_STORAGE_IDS: u16 = 0x1004;
pub const OP_GET_STORAGE_INFO: u16 = 0x1005;
pub const OP_GET_OBJECT_HANDLES: u16 = 0x1007;
pub const OP_GET_OBJECT_INFO: u16 = 0x1008;
pub const OP_GET_OBJECT: u16 = 0x1009;
pub const OP_INITIATE_CAPTURE: u16 = 0x100E;
pub const OP_GET_DEVICE_PROP_VALUE: u16 = 0x1015;

// Nikon Vendor Extension Codes (used only when advertised by the camera)
pub const OP_NIKON_GET_EVENT: u16 = 0x90C7;
pub const OP_NIKON_START_LIVE_VIEW: u16 = 0x9201;

// Standard PTP Response Codes
pub const RESP_OK: u16 = 0x2001;
pub const RESP_GENERAL_ERROR: u16 = 0x2002;
pub const RESP_SESSION_NOT_OPEN: u16 = 0x2003;
pub const RESP_INVALID_TRANSACTION_ID: u16 = 0x2004;
pub const RESP_OPERATION_NOT_SUPPORTED: u16 = 0x2005;
pub const RESP_INVALID_STORAGE_ID: u16 = 0x2008;
pub const RESP_INVALID_OBJECT_HANDLE: u16 = 0x2009;
pub const RESP_DEVICE_BUSY: u16 = 0x2019;
pub const RESP_SESSION_ALREADY_OPEN: u16 = 0x201E;

// Standard PTP Event Codes
pub const EVT_OBJECT_ADDED: u16 = 0x4002;
pub const EVT_OBJECT_REMOVED: u16 = 0x4003;
pub const EVT_STORE_ADDED: u16 = 0x4004;
pub const EVT_STORE_REMOVED: u16 = 0x4005;
pub const EVT_CAPTURE_COMPLETE: u16 = 0x400D;
pub const EVT_NIKON_OBJECT_ADDED_SDRAM: u16 = 0xC101;

// Standard PTP Object Format Codes
pub const FMT_UNDEFINED: u16 = 0x3000; // Nikon D5000 reports .NEF RAW files as 0x3000
pub const FMT_ASSOCIATION: u16 = 0x3001; // Directory / folder
pub const FMT_EXIF_JPEG: u16 = 0x3801;
pub const FMT_TIFF_EP: u16 = 0x3802;
pub const FMT_PNG: u16 = 0x380B;
pub const FMT_TIFF: u16 = 0x380D;
pub const FMT_NIKON_NEF: u16 = 0xB103;

// Standard PTP Device Property Codes
pub const PROP_BATTERY_LEVEL: u16 = 0x5001;

const DEFAULT_CMD_TIMEOUT: Duration = Duration::from_secs(4);
const DEFAULT_OBJECT_TRANSFER_TIMEOUT: Duration = Duration::from_secs(30);
const INTERRUPT_POLL_TIMEOUT: Duration = Duration::from_millis(250);
const FALLBACK_ENUM_INTERVAL: Duration = Duration::from_millis(1500);
const TELEMETRY_POLL_INTERVAL: Duration = Duration::from_secs(45);
const STANDBY_IDLE_THRESHOLD: Duration = Duration::from_secs(60);
const BULK_READ_CHUNK_SIZE: usize = 64 * 1024;
const MAX_PTP_DATA_BYTES: usize = 128 * 1024 * 1024; // 128 MB safety bound

// ---------------------------------------------------------------------------
// PTP Error & Parsed Protocol Structures
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtpError {
    DeviceBusy(String),
    Disconnected(String),
    Timeout(String),
    DriverIncompatible(String),
    OperationNotSupported(u16),
    ResponseError { code: u16, operation: u16 },
    ProtocolError(String),
    PartialTransfer { expected: usize, actual: usize },
    Io(String),
}

impl std::fmt::Display for PtpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PtpError::DeviceBusy(d) => write!(f, "Device busy: {}", d),
            PtpError::Disconnected(d) => write!(f, "Device disconnected: {}", d),
            PtpError::Timeout(d) => write!(f, "PTP timeout: {}", d),
            PtpError::DriverIncompatible(d) => write!(f, "USB driver incompatible: {}", d),
            PtpError::OperationNotSupported(op) => {
                write!(f, "PTP operation 0x{:04X} not supported by camera", op)
            }
            PtpError::ResponseError { code, operation } => write!(
                f,
                "PTP operation 0x{:04X} returned response 0x{:04X}",
                operation, code
            ),
            PtpError::ProtocolError(d) => write!(f, "PTP protocol error: {}", d),
            PtpError::PartialTransfer { expected, actual } => write!(
                f,
                "Partial PTP transfer: expected {} bytes, received {} bytes",
                expected, actual
            ),
            PtpError::Io(d) => write!(f, "PTP I/O error: {}", d),
        }
    }
}

impl PtpError {
    pub fn is_disconnect(&self) -> bool {
        matches!(self, PtpError::Disconnected(_))
    }

    pub fn into_camera_error(self, context: &str) -> CameraError {
        match self {
            PtpError::DeviceBusy(detail) => CameraError::connection(
                "PTP_E_DEVICE_BUSY",
                "Camera is busy",
                "Camera is being used by another application.",
                true,
                "Close other photo or camera applications (such as Windows Photos or Nikon Transfer), then try again.",
                Some(format!("{}: {}", context, detail)),
            ),
            PtpError::Disconnected(detail) => CameraError::connection(
                "USB_DEVICE_DISCONNECTED",
                "Camera disconnected",
                "Camera disconnected. Reconnect it to continue.",
                true,
                "Check the USB cable and switch the camera on.",
                Some(format!("{}: {}", context, detail)),
            ),
            PtpError::Timeout(detail) => CameraError::connection(
                "PTP_SESSION_OPEN_TIMEOUT",
                "Connection timed out",
                "Could not connect to the camera. Check the USB connection and try again.",
                true,
                "Ensure the camera is powered on, awake, and connected directly via USB.",
                Some(format!("{}: {}", context, detail)),
            ),
            PtpError::DriverIncompatible(detail) => CameraError::connection(
                "PTP_DRIVER_INCOMPATIBLE",
                "USB camera driver is blocking direct PTP access",
                "Windows detected the camera, but its current USB driver does not allow direct bulk PTP communication.",
                true,
                "Close Windows Photos/Explorer camera access or install a WinUSB-compatible driver for direct PTP tethering.",
                Some(format!("{}: {}", context, detail)),
            ),
            PtpError::OperationNotSupported(op) => CameraError::operation(
                "PTP_OPERATION_NOT_SUPPORTED",
                "Camera operation not supported",
                "The connected camera does not support this PTP operation.",
                false,
                "TetherDesk will only use operations reported as supported by the camera.",
                Some(format!("{}: opcode=0x{:04X}", context, op)),
            ),
            PtpError::ResponseError { code, operation } => {
                if code == RESP_DEVICE_BUSY {
                    return PtpError::DeviceBusy(format!(
                        "opcode=0x{:04X} resp=0x{:04X}",
                        operation, code
                    ))
                    .into_camera_error(context);
                }
                CameraError::connection(
                    format!("PTP_RESP_{:04X}", code),
                    "Camera rejected PTP request",
                    "The camera returned an error while establishing or running the PTP session.",
                    true,
                    "Verify the camera is awake, not playing back photos or menus, and try again.",
                    Some(format!(
                        "{}: opcode=0x{:04X}, response=0x{:04X}",
                        context, operation, code
                    )),
                )
            }
            PtpError::PartialTransfer { expected, actual } => CameraError::operation(
                "PTP_PARTIAL_TRANSFER",
                "Incomplete data transfer",
                "The camera transfer was interrupted before all data was received.",
                true,
                "Check the USB cable and try again.",
                Some(format!(
                    "{}: expected={} bytes, actual={} bytes",
                    context, expected, actual
                )),
            ),
            PtpError::ProtocolError(detail) | PtpError::Io(detail) => CameraError::connection(
                "PTP_PROTOCOL_ERROR",
                "Camera communication error",
                "Communication with the camera over USB/PTP failed.",
                true,
                "Reconnect the USB cable and try connecting again.",
                Some(format!("{}: {}", context, detail)),
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtpDeviceInfo {
    pub standard_version: u16,
    pub vendor_extension_id: u32,
    pub vendor_extension_version: u16,
    pub vendor_extension_desc: String,
    pub functional_mode: u16,
    pub operations_supported: Vec<u16>,
    pub events_supported: Vec<u16>,
    pub device_properties_supported: Vec<u16>,
    pub capture_formats: Vec<u16>,
    pub image_formats: Vec<u16>,
    pub manufacturer: String,
    pub model: String,
    pub device_version: String,
    pub serial_number: String,
}

impl PtpDeviceInfo {
    pub fn supports_operation(&self, opcode: u16) -> bool {
        self.operations_supported.contains(&opcode)
    }

    pub fn supports_event(&self, event_code: u16) -> bool {
        self.events_supported.contains(&event_code)
    }

    pub fn supports_property(&self, prop_code: u16) -> bool {
        self.device_properties_supported.contains(&prop_code)
    }

    pub fn to_camera_device_info(&self, endpoint_summary: String) -> CameraDeviceInfo {
        let mut metadata = BTreeMap::new();
        metadata.insert(
            "ptpStandardVersion".to_string(),
            format!("{}", self.standard_version),
        );
        metadata.insert(
            "vendorExtensionId".to_string(),
            format!("0x{:08X}", self.vendor_extension_id),
        );
        if !self.vendor_extension_desc.is_empty() {
            metadata.insert(
                "vendorExtensionDesc".to_string(),
                self.vendor_extension_desc.clone(),
            );
        }
        metadata.insert(
            "supportedOperationsCount".to_string(),
            self.operations_supported.len().to_string(),
        );
        metadata.insert(
            "supportedEventsCount".to_string(),
            self.events_supported.len().to_string(),
        );

        CameraDeviceInfo {
            manufacturer: non_empty(&self.manufacturer),
            model: non_empty(&self.model),
            serial_number: non_empty(&self.serial_number),
            firmware_version: non_empty(&self.device_version),
            verified_by_device: true,
            retrieved_at_ms: now_epoch_ms(),
            transport_diagnostics: Some(TransportDiagnostics {
                transport_kind: "usb-ptp".to_string(),
                endpoint_summary: Some(endpoint_summary),
                metadata,
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtpStorageInfo {
    pub storage_type: u16,
    pub filesystem_type: u16,
    pub access_capability: u16,
    pub max_capacity: u64,
    pub free_space_bytes: u64,
    pub free_space_images: u32,
    pub storage_description: String,
    pub volume_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtpObjectInfo {
    pub storage_id: u32,
    pub object_format: u16,
    pub protection_status: u16,
    pub object_compressed_size: u32,
    pub thumb_format: u16,
    pub thumb_compressed_size: u32,
    pub thumb_pix_width: u32,
    pub thumb_pix_height: u32,
    pub image_pix_width: u32,
    pub image_pix_height: u32,
    pub image_bit_depth: u32,
    pub parent_object: u32,
    pub association_type: u16,
    pub association_desc: u32,
    pub sequence_number: u32,
    pub filename: String,
    pub capture_date: String,
    pub modification_date: String,
    pub keywords: String,
}

impl PtpObjectInfo {
    /// Determine whether this PTP object is a supported still photograph (and not a folder or movie).
    pub fn is_supported_photo(&self) -> bool {
        if self.object_format == FMT_ASSOCIATION {
            return false;
        }
        let ext = Path::new(&self.filename)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_uppercase())
            .unwrap_or_default();

        match self.object_format {
            FMT_EXIF_JPEG | FMT_TIFF_EP | FMT_TIFF | FMT_PNG | FMT_NIKON_NEF => true,
            FMT_UNDEFINED => matches!(
                ext.as_str(),
                "NEF" | "CR2" | "CR3" | "ARW" | "DNG" | "RAF" | "JPG" | "JPEG" | "TIF" | "TIFF"
            ),
            _ => matches!(
                ext.as_str(),
                "NEF" | "CR2" | "CR3" | "ARW" | "DNG" | "RAF" | "JPG" | "JPEG"
            ),
        }
    }

    pub fn format_label(&self) -> String {
        let ext = Path::new(&self.filename)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_uppercase())
            .unwrap_or_default();

        if ext == "NEF" || self.object_format == FMT_NIKON_NEF {
            "NEF".to_string()
        } else if matches!(ext.as_str(), "CR2" | "CR3" | "ARW" | "DNG" | "RAF") {
            ext
        } else if ext == "JPG" || ext == "JPEG" || self.object_format == FMT_EXIF_JPEG {
            "JPEG".to_string()
        } else if ext == "TIF" || ext == "TIFF" || self.object_format == FMT_TIFF {
            "TIFF".to_string()
        } else {
            "RAW".to_string()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtpEvent {
    pub code: u16,
    pub transaction_id: u32,
    pub params: Vec<u32>,
}

// ---------------------------------------------------------------------------
// PTP Transport Trait & Real Windows rusb Implementation
// ---------------------------------------------------------------------------

pub trait PtpTransport: Send {
    fn write_bulk(&mut self, data: &[u8], timeout: Duration) -> Result<usize, PtpError>;
    fn read_bulk(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, PtpError>;
    fn read_interrupt(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<usize>, PtpError>;
    fn endpoint_summary(&self) -> String;
}

impl PtpTransport for Box<dyn PtpTransport> {
    fn write_bulk(&mut self, data: &[u8], timeout: Duration) -> Result<usize, PtpError> {
        (**self).write_bulk(data, timeout)
    }
    fn read_bulk(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, PtpError> {
        (**self).read_bulk(buf, timeout)
    }
    fn read_interrupt(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<usize>, PtpError> {
        (**self).read_interrupt(buf, timeout)
    }
    fn endpoint_summary(&self) -> String {
        (**self).endpoint_summary()
    }
}

pub struct RusbPtpTransport {
    handle: rusb::DeviceHandle<GlobalContext>,
    interface_number: u8,
    bulk_out: u8,
    bulk_in: u8,
    interrupt_in: Option<u8>,
    summary: String,
}

impl RusbPtpTransport {
    pub fn open(bus_number: u8, device_address: u8) -> Result<Self, PtpError> {
        let devices = rusb::devices()
            .map_err(|e| PtpError::Io(format!("rusb::devices() failed: {}", e)))?;

        let target = devices
            .iter()
            .find(|d| d.bus_number() == bus_number && d.address() == device_address)
            .ok_or_else(|| {
                PtpError::Disconnected(format!(
                    "USB device at bus {} addr {} is no longer present",
                    bus_number, device_address
                ))
            })?;

        let config = target
            .active_config_descriptor()
            .map_err(|e| map_rusb_error("active_config_descriptor", e))?;

        let mut ptp_endpoints: Option<(u8, u8, u8, Option<u8>)> = None;
        for interface in config.interfaces() {
            for desc in interface.descriptors() {
                if desc.class_code() != USB_CLASS_STILL_IMAGE {
                    continue;
                }
                let mut bulk_out = None;
                let mut bulk_in = None;
                let mut interrupt_in = None;

                for ep in desc.endpoint_descriptors() {
                    match (ep.transfer_type(), ep.direction()) {
                        (TransferType::Bulk, Direction::Out) => bulk_out = Some(ep.address()),
                        (TransferType::Bulk, Direction::In) => bulk_in = Some(ep.address()),
                        (TransferType::Interrupt, Direction::In) => {
                            interrupt_in = Some(ep.address())
                        }
                        _ => {}
                    }
                }

                if let (Some(bo), Some(bi)) = (bulk_out, bulk_in) {
                    ptp_endpoints = Some((desc.interface_number(), bo, bi, interrupt_in));
                    break;
                }
            }
            if ptp_endpoints.is_some() {
                break;
            }
        }

        let (interface_number, bulk_out, bulk_in, interrupt_in) =
            ptp_endpoints.ok_or_else(|| {
                PtpError::ProtocolError(format!(
                    "No USB Still Image (class 0x06) Bulk IN/OUT endpoints on bus {} addr {}",
                    bus_number, device_address
                ))
            })?;

        let mut handle = target.open().map_err(|e| map_rusb_error("device.open", e))?;
        handle
            .claim_interface(interface_number)
            .map_err(|e| map_rusb_error("claim_interface", e))?;

        let summary = format!(
            "Bus {} Addr {} · IF#{} (OUT 0x{:02X}, IN 0x{:02X}{})",
            bus_number,
            device_address,
            interface_number,
            bulk_out,
            bulk_in,
            interrupt_in
                .map(|ep| format!(", INT 0x{:02X}", ep))
                .unwrap_or_default()
        );

        Ok(Self {
            handle,
            interface_number,
            bulk_out,
            bulk_in,
            interrupt_in,
            summary,
        })
    }
}

impl Drop for RusbPtpTransport {
    fn drop(&mut self) {
        let _ = self.handle.release_interface(self.interface_number);
    }
}

impl PtpTransport for RusbPtpTransport {
    fn write_bulk(&mut self, data: &[u8], timeout: Duration) -> Result<usize, PtpError> {
        self.handle
            .write_bulk(self.bulk_out, data, timeout)
            .map_err(|e| map_rusb_error("write_bulk", e))
    }

    fn read_bulk(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, PtpError> {
        self.handle
            .read_bulk(self.bulk_in, buf, timeout)
            .map_err(|e| map_rusb_error("read_bulk", e))
    }

    fn read_interrupt(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<usize>, PtpError> {
        let Some(ep) = self.interrupt_in else {
            return Ok(None);
        };
        match self.handle.read_interrupt(ep, buf, timeout) {
            Ok(n) => Ok(Some(n)),
            Err(rusb::Error::Timeout) => Ok(None),
            Err(e) => Err(map_rusb_error("read_interrupt", e)),
        }
    }

    fn endpoint_summary(&self) -> String {
        self.summary.clone()
    }
}

fn map_rusb_error(op: &str, err: rusb::Error) -> PtpError {
    let detail = format!("{}: {}", op, err);
    match err {
        rusb::Error::NoDevice => PtpError::Disconnected(detail),
        rusb::Error::Timeout => PtpError::Timeout(detail),
        rusb::Error::Busy | rusb::Error::Access => PtpError::DeviceBusy(detail),
        rusb::Error::NotSupported | rusb::Error::NotFound => PtpError::DriverIncompatible(detail),
        _ => PtpError::Io(detail),
    }
}

// ---------------------------------------------------------------------------
// PTP Session Client (Framing, Transactions & Parsing)
// ---------------------------------------------------------------------------

pub struct PtpClient<T: PtpTransport> {
    transport: T,
    next_transaction_id: u32,
    ptp_session_id: u32,
    session_open: bool,
    device_info: Option<PtpDeviceInfo>,
}

impl<T: PtpTransport> PtpClient<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            next_transaction_id: 1,
            ptp_session_id: 1,
            session_open: false,
            device_info: None,
        }
    }

    pub fn is_session_open(&self) -> bool {
        self.session_open
    }

    pub fn endpoint_summary(&self) -> String {
        self.transport.endpoint_summary()
    }

    pub fn cached_device_info(&self) -> Option<&PtpDeviceInfo> {
        self.device_info.as_ref()
    }

    fn alloc_transaction_id(&mut self) -> u32 {
        let id = self.next_transaction_id;
        self.next_transaction_id = self.next_transaction_id.wrapping_add(1).max(1);
        id
    }

    /// Execute a standard PTP Command -> optional Data -> Response transaction.
    pub fn transact(
        &mut self,
        opcode: u16,
        params: &[u32],
        timeout: Duration,
    ) -> Result<Vec<u8>, PtpError> {
        let tx_id = if opcode == OP_OPEN_SESSION {
            0
        } else {
            self.alloc_transaction_id()
        };

        let cmd = encode_command_container(opcode, tx_id, params);
        let written = self.transport.write_bulk(&cmd, timeout)?;
        if written != cmd.len() {
            return Err(PtpError::PartialTransfer {
                expected: cmd.len(),
                actual: written,
            });
        }

        // Read first response or data container.
        let mut chunk = vec![0u8; BULK_READ_CHUNK_SIZE];
        let n = self.transport.read_bulk(&mut chunk, timeout)?;
        if n < PTP_HEADER_LEN {
            return Err(PtpError::ProtocolError(format!(
                "Short PTP container header ({} bytes) for opcode 0x{:04X}",
                n, opcode
            )));
        }

        let (container_len, container_type, code, resp_tx_id) = parse_header(&chunk[..n])?;
        if !(PTP_HEADER_LEN..=MAX_PTP_DATA_BYTES).contains(&container_len) {
            return Err(PtpError::ProtocolError(format!(
                "Invalid PTP container length {} for opcode 0x{:04X}",
                container_len, opcode
            )));
        }

        let mut data_payload = Vec::new();

        match container_type {
            CONTAINER_RESPONSE => {
                validate_transaction_id(tx_id, resp_tx_id, opcode)?;
                validate_response_code(code, opcode)?;
                Ok(data_payload)
            }
            CONTAINER_DATA => {
                validate_transaction_id(tx_id, resp_tx_id, opcode)?;

                // Accumulate all bytes of the data container.
                let mut data_buf = Vec::with_capacity(container_len);
                let initial_take = n.min(container_len);
                data_buf.extend_from_slice(&chunk[..initial_take]);

                // Handle case where camera coalesced Response in the same bulk read.
                let mut trailing_response: Option<Vec<u8>> = if n > container_len {
                    Some(chunk[container_len..n].to_vec())
                } else {
                    None
                };

                while data_buf.len() < container_len {
                    let read_n = self.transport.read_bulk(&mut chunk, timeout)?;
                    if read_n == 0 {
                        return Err(PtpError::PartialTransfer {
                            expected: container_len,
                            actual: data_buf.len(),
                        });
                    }
                    let remaining = container_len - data_buf.len();
                    if read_n > remaining {
                        data_buf.extend_from_slice(&chunk[..remaining]);
                        trailing_response = Some(chunk[remaining..read_n].to_vec());
                    } else {
                        data_buf.extend_from_slice(&chunk[..read_n]);
                    }
                }

                if data_buf.len() != container_len {
                    return Err(PtpError::PartialTransfer {
                        expected: container_len,
                        actual: data_buf.len(),
                    });
                }
                data_payload = data_buf[PTP_HEADER_LEN..].to_vec();

                // Now read and validate the Response container.
                let resp_bytes = match trailing_response {
                    Some(buf) if buf.len() >= PTP_HEADER_LEN => buf,
                    _ => {
                        let rn = self.transport.read_bulk(&mut chunk, timeout)?;
                        if rn < PTP_HEADER_LEN {
                            return Err(PtpError::ProtocolError(format!(
                                "Short PTP response container ({} bytes) after data phase for opcode 0x{:04X}",
                                rn, opcode
                            )));
                        }
                        chunk[..rn].to_vec()
                    }
                };

                let (_rlen, rtype, rcode, rtx) = parse_header(&resp_bytes)?;
                if rtype != CONTAINER_RESPONSE {
                    return Err(PtpError::ProtocolError(format!(
                        "Expected PTP Response container (0x0003), got 0x{:04X} for opcode 0x{:04X}",
                        rtype, opcode
                    )));
                }
                validate_transaction_id(tx_id, rtx, opcode)?;
                validate_response_code(rcode, opcode)?;
                Ok(data_payload)
            }
            other => Err(PtpError::ProtocolError(format!(
                "Unexpected PTP container type 0x{:04X} for opcode 0x{:04X}",
                other, opcode
            ))),
        }
    }

    /// Open a genuine PTP session (`OpenSession 0x1002`), recovering once from `SessionAlreadyOpen`.
    pub fn open_session(&mut self) -> Result<(), PtpError> {
        match self.transact(OP_OPEN_SESSION, &[self.ptp_session_id], DEFAULT_CMD_TIMEOUT) {
            Ok(_) => {
                self.session_open = true;
                self.next_transaction_id = 1;
                Ok(())
            }
            Err(PtpError::ResponseError {
                code: RESP_SESSION_ALREADY_OPEN,
                ..
            }) => {
                // Close stale session and reopen cleanly.
                let _ = self.transact(OP_CLOSE_SESSION, &[], DEFAULT_CMD_TIMEOUT);
                self.transact(OP_OPEN_SESSION, &[self.ptp_session_id], DEFAULT_CMD_TIMEOUT)?;
                self.session_open = true;
                self.next_transaction_id = 1;
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    pub fn close_session(&mut self) -> Result<(), PtpError> {
        if !self.session_open {
            return Ok(());
        }
        let res = self.transact(OP_CLOSE_SESSION, &[], Duration::from_secs(2));
        self.session_open = false;
        res.map(|_| ())
    }

    pub fn get_device_info(&mut self) -> Result<PtpDeviceInfo, PtpError> {
        let data = self.transact(OP_GET_DEVICE_INFO, &[], DEFAULT_CMD_TIMEOUT)?;
        let info = parse_device_info(&data)?;
        self.device_info = Some(info.clone());
        Ok(info)
    }

    fn ensure_operation_supported(&self, opcode: u16) -> Result<(), PtpError> {
        if let Some(info) = self.device_info.as_ref() {
            if !info.operations_supported.is_empty() && !info.supports_operation(opcode) {
                return Err(PtpError::OperationNotSupported(opcode));
            }
        }
        Ok(())
    }

    pub fn get_storage_ids(&mut self) -> Result<Vec<u32>, PtpError> {
        self.ensure_operation_supported(OP_GET_STORAGE_IDS)?;
        let data = self.transact(OP_GET_STORAGE_IDS, &[], DEFAULT_CMD_TIMEOUT)?;
        let mut cursor = PtpCursor::new(&data);
        cursor.read_u32_array()
    }

    pub fn get_storage_info(&mut self, storage_id: u32) -> Result<PtpStorageInfo, PtpError> {
        self.ensure_operation_supported(OP_GET_STORAGE_INFO)?;
        let data = self.transact(OP_GET_STORAGE_INFO, &[storage_id], DEFAULT_CMD_TIMEOUT)?;
        parse_storage_info(&data)
    }

    pub fn get_object_handles(&mut self, storage_id: u32) -> Result<Vec<u32>, PtpError> {
        self.ensure_operation_supported(OP_GET_OBJECT_HANDLES)?;
        let data = self.transact(
            OP_GET_OBJECT_HANDLES,
            &[storage_id, 0x0000_0000, 0x0000_0000],
            DEFAULT_CMD_TIMEOUT,
        )?;
        let mut cursor = PtpCursor::new(&data);
        let raw = cursor.read_u32_array()?;
        let mut seen = HashSet::new();
        Ok(raw.into_iter().filter(|h| seen.insert(*h)).collect())
    }

    pub fn get_object_info(&mut self, handle: u32) -> Result<PtpObjectInfo, PtpError> {
        self.ensure_operation_supported(OP_GET_OBJECT_INFO)?;
        let data = self.transact(OP_GET_OBJECT_INFO, &[handle], DEFAULT_CMD_TIMEOUT)?;
        parse_object_info(&data)
    }

    pub fn get_object(&mut self, handle: u32) -> Result<Vec<u8>, PtpError> {
        self.ensure_operation_supported(OP_GET_OBJECT)?;
        let data = self.transact(OP_GET_OBJECT, &[handle], DEFAULT_OBJECT_TRANSFER_TIMEOUT)?;
        if data.is_empty() {
            return Err(PtpError::ProtocolError(format!(
                "GetObject (0x{:08X}) returned empty payload",
                handle
            )));
        }
        Ok(data)
    }

    /// Read camera battery percentage (`0..=100`) via `GetDevicePropValue(PROP_BATTERY_LEVEL)`.
    pub fn get_battery_level(&mut self) -> Result<u8, PtpError> {
        if let Some(info) = self.device_info.as_ref() {
            if !info.device_properties_supported.is_empty()
                && !info.supports_property(PROP_BATTERY_LEVEL)
            {
                return Err(PtpError::OperationNotSupported(OP_GET_DEVICE_PROP_VALUE));
            }
        }
        let data = self.transact(
            OP_GET_DEVICE_PROP_VALUE,
            &[PROP_BATTERY_LEVEL as u32],
            DEFAULT_CMD_TIMEOUT,
        )?;
        let raw = match data.len() {
            1 => data[0] as u16,
            2.. => u16::from_le_bytes([data[0], data[1]]),
            0 => {
                return Err(PtpError::ProtocolError(
                    "Empty BatteryLevel property payload".to_string(),
                ));
            }
        };
        Ok((raw.min(100)) as u8)
    }

    /// Trigger remote shutter capture (`InitiateCapture 0x100E`) when supported by the camera.
    pub fn initiate_capture(&mut self) -> Result<(), PtpError> {
        self.ensure_operation_supported(OP_INITIATE_CAPTURE)?;
        self.transact(OP_INITIATE_CAPTURE, &[0, 0], DEFAULT_CMD_TIMEOUT)?;
        Ok(())
    }

    pub fn poll_interrupt_event(&mut self, timeout: Duration) -> Result<Option<PtpEvent>, PtpError> {
        let mut buf = [0u8; 64];
        let Some(n) = self.transport.read_interrupt(&mut buf, timeout)? else {
            return Ok(None);
        };
        if n < PTP_HEADER_LEN {
            return Ok(None);
        }
        let (len, ctype, code, tx_id) = parse_header(&buf[..n])?;
        if ctype != CONTAINER_EVENT || len < PTP_HEADER_LEN || len > n {
            return Ok(None);
        }
        let mut params = Vec::new();
        let mut offset = PTP_HEADER_LEN;
        while offset + 4 <= len {
            params.push(u32::from_le_bytes([
                buf[offset],
                buf[offset + 1],
                buf[offset + 2],
                buf[offset + 3],
            ]));
            offset += 4;
        }
        Ok(Some(PtpEvent {
            code,
            transaction_id: tx_id,
            params,
        }))
    }

    /// Derive honest, granular capabilities strictly from verified session state & DeviceInfo.
    pub fn derive_capabilities(&self) -> CameraCapabilities {
        if !self.session_open {
            return CameraCapabilities::unknown();
        }
        let Some(info) = self.device_info.as_ref() else {
            return CameraCapabilities {
                ptp_session: CapabilitySupport::Supported,
                device_info: CapabilitySupport::Error,
                ..CameraCapabilities::unknown()
            };
        };

        let storage_enum = support_from_bool(info.supports_operation(OP_GET_STORAGE_IDS));
        let storage_info = support_from_bool(info.supports_operation(OP_GET_STORAGE_INFO));
        let obj_disc = support_from_bool(
            info.supports_operation(OP_GET_OBJECT_HANDLES)
                && info.supports_operation(OP_GET_OBJECT_INFO),
        );
        let img_ret = support_from_bool(info.supports_operation(OP_GET_OBJECT));
        let shutter_detect = support_from_bool(
            info.supports_event(EVT_OBJECT_ADDED)
                || (storage_enum == CapabilitySupport::Supported
                    && obj_disc == CapabilitySupport::Supported),
        );
        let tethered_transfer = support_from_bool(
            storage_enum == CapabilitySupport::Supported
                && obj_disc == CapabilitySupport::Supported
                && img_ret == CapabilitySupport::Supported
                && shutter_detect == CapabilitySupport::Supported,
        );
        let remote_shutter = support_from_bool(info.supports_operation(OP_INITIATE_CAPTURE));
        let live_view = if info.supports_operation(OP_NIKON_START_LIVE_VIEW) {
            CapabilitySupport::Supported
        } else {
            CapabilitySupport::Unsupported
        };
        let battery_level = support_from_bool(info.supports_property(PROP_BATTERY_LEVEL));

        CameraCapabilities {
            ptp_session: CapabilitySupport::Supported,
            device_info: CapabilitySupport::Supported,
            storage_enumeration: storage_enum,
            object_discovery: obj_disc,
            image_retrieval: img_ret,
            physical_shutter_detection: shutter_detect,
            tethered_transfer,
            live_view,
            remote_shutter,
            video_capture: CapabilitySupport::Unsupported,
            battery_level,
            storage_info,
        }
    }
}

fn support_from_bool(supported: bool) -> CapabilitySupport {
    if supported {
        CapabilitySupport::Supported
    } else {
        CapabilitySupport::Unsupported
    }
}

// ---------------------------------------------------------------------------
// PTP Binary Encoding & Parsing Helpers
// ---------------------------------------------------------------------------

pub fn encode_command_container(opcode: u16, transaction_id: u32, params: &[u32]) -> Vec<u8> {
    let total_len = (PTP_HEADER_LEN + params.len() * 4) as u32;
    let mut buf = Vec::with_capacity(total_len as usize);
    buf.extend_from_slice(&total_len.to_le_bytes());
    buf.extend_from_slice(&CONTAINER_COMMAND.to_le_bytes());
    buf.extend_from_slice(&opcode.to_le_bytes());
    buf.extend_from_slice(&transaction_id.to_le_bytes());
    for p in params {
        buf.extend_from_slice(&p.to_le_bytes());
    }
    buf
}

fn parse_header(buf: &[u8]) -> Result<(usize, u16, u16, u32), PtpError> {
    if buf.len() < PTP_HEADER_LEN {
        return Err(PtpError::ProtocolError(
            "PTP header shorter than 12 bytes".to_string(),
        ));
    }
    let len = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    let ctype = u16::from_le_bytes([buf[4], buf[5]]);
    let code = u16::from_le_bytes([buf[6], buf[7]]);
    let tx_id = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]);
    Ok((len, ctype, code, tx_id))
}

fn validate_transaction_id(expected: u32, actual: u32, opcode: u16) -> Result<(), PtpError> {
    if expected != actual {
        return Err(PtpError::ProtocolError(format!(
            "PTP transaction ID mismatch for opcode 0x{:04X}: expected {}, got {}",
            opcode, expected, actual
        )));
    }
    Ok(())
}

fn validate_response_code(code: u16, opcode: u16) -> Result<(), PtpError> {
    match code {
        RESP_OK => Ok(()),
        RESP_OPERATION_NOT_SUPPORTED => Err(PtpError::OperationNotSupported(opcode)),
        other => Err(PtpError::ResponseError {
            code: other,
            operation: opcode,
        }),
    }
}

struct PtpCursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> PtpCursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn read_u8(&mut self) -> Result<u8, PtpError> {
        if self.pos + 1 > self.data.len() {
            return Err(PtpError::ProtocolError("Unexpected EOF reading u8".into()));
        }
        let v = self.data[self.pos];
        self.pos += 1;
        Ok(v)
    }

    fn read_u16(&mut self) -> Result<u16, PtpError> {
        if self.pos + 2 > self.data.len() {
            return Err(PtpError::ProtocolError("Unexpected EOF reading u16".into()));
        }
        let v = u16::from_le_bytes([self.data[self.pos], self.data[self.pos + 1]]);
        self.pos += 2;
        Ok(v)
    }

    fn read_u32(&mut self) -> Result<u32, PtpError> {
        if self.pos + 4 > self.data.len() {
            return Err(PtpError::ProtocolError("Unexpected EOF reading u32".into()));
        }
        let v = u32::from_le_bytes([
            self.data[self.pos],
            self.data[self.pos + 1],
            self.data[self.pos + 2],
            self.data[self.pos + 3],
        ]);
        self.pos += 4;
        Ok(v)
    }

    fn read_u64(&mut self) -> Result<u64, PtpError> {
        if self.pos + 8 > self.data.len() {
            return Err(PtpError::ProtocolError("Unexpected EOF reading u64".into()));
        }
        let v = u64::from_le_bytes([
            self.data[self.pos],
            self.data[self.pos + 1],
            self.data[self.pos + 2],
            self.data[self.pos + 3],
            self.data[self.pos + 4],
            self.data[self.pos + 5],
            self.data[self.pos + 6],
            self.data[self.pos + 7],
        ]);
        self.pos += 8;
        Ok(v)
    }

    fn read_u16_array(&mut self) -> Result<Vec<u16>, PtpError> {
        let count = self.read_u32()? as usize;
        if count > 4096 {
            return Err(PtpError::ProtocolError(format!(
                "Unreasonable PTP u16 array count {}",
                count
            )));
        }
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            out.push(self.read_u16()?);
        }
        Ok(out)
    }

    fn read_u32_array(&mut self) -> Result<Vec<u32>, PtpError> {
        let count = self.read_u32()? as usize;
        if count > 65536 {
            return Err(PtpError::ProtocolError(format!(
                "Unreasonable PTP u32 array count {}",
                count
            )));
        }
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            out.push(self.read_u32()?);
        }
        Ok(out)
    }

    fn read_string(&mut self) -> Result<String, PtpError> {
        let num_chars = self.read_u8()? as usize;
        if num_chars == 0 {
            return Ok(String::new());
        }
        let mut units = Vec::with_capacity(num_chars);
        for _ in 0..num_chars {
            units.push(self.read_u16()?);
        }
        while units.last() == Some(&0) {
            units.pop();
        }
        Ok(String::from_utf16_lossy(&units).trim().to_string())
    }
}

pub fn parse_device_info(data: &[u8]) -> Result<PtpDeviceInfo, PtpError> {
    let mut c = PtpCursor::new(data);
    Ok(PtpDeviceInfo {
        standard_version: c.read_u16()?,
        vendor_extension_id: c.read_u32()?,
        vendor_extension_version: c.read_u16()?,
        vendor_extension_desc: c.read_string()?,
        functional_mode: c.read_u16()?,
        operations_supported: c.read_u16_array()?,
        events_supported: c.read_u16_array()?,
        device_properties_supported: c.read_u16_array()?,
        capture_formats: c.read_u16_array()?,
        image_formats: c.read_u16_array()?,
        manufacturer: c.read_string()?,
        model: c.read_string()?,
        device_version: c.read_string()?,
        serial_number: c.read_string()?,
    })
}

pub fn parse_storage_info(data: &[u8]) -> Result<PtpStorageInfo, PtpError> {
    let mut c = PtpCursor::new(data);
    Ok(PtpStorageInfo {
        storage_type: c.read_u16()?,
        filesystem_type: c.read_u16()?,
        access_capability: c.read_u16()?,
        max_capacity: c.read_u64()?,
        free_space_bytes: c.read_u64()?,
        free_space_images: c.read_u32()?,
        storage_description: c.read_string()?,
        volume_label: c.read_string()?,
    })
}

pub fn parse_object_info(data: &[u8]) -> Result<PtpObjectInfo, PtpError> {
    let mut c = PtpCursor::new(data);
    Ok(PtpObjectInfo {
        storage_id: c.read_u32()?,
        object_format: c.read_u16()?,
        protection_status: c.read_u16()?,
        object_compressed_size: c.read_u32()?,
        thumb_format: c.read_u16()?,
        thumb_compressed_size: c.read_u32()?,
        thumb_pix_width: c.read_u32()?,
        thumb_pix_height: c.read_u32()?,
        image_pix_width: c.read_u32()?,
        image_pix_height: c.read_u32()?,
        image_bit_depth: c.read_u32()?,
        parent_object: c.read_u32()?,
        association_type: c.read_u16()?,
        association_desc: c.read_u32()?,
        sequence_number: c.read_u32()?,
        filename: c.read_string()?,
        capture_date: c.read_string()?,
        modification_date: c.read_string()?,
        keywords: c.read_string().unwrap_or_default(),
    })
}

fn non_empty(s: &str) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

// ---------------------------------------------------------------------------
// Image Validation, Atomic Local Storage & Embedded Preview Extraction
// ---------------------------------------------------------------------------

pub fn default_capture_dir() -> PathBuf {
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let pictures = PathBuf::from(&profile)
            .join("Pictures")
            .join("TetherDesk")
            .join("Captures");
        if fs::create_dir_all(&pictures).is_ok() {
            return pictures;
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let dir = PathBuf::from(&local).join("TetherDesk").join("Captures");
        if fs::create_dir_all(&dir).is_ok() {
            return dir;
        }
    }
    let fallback = std::env::temp_dir().join("TetherDesk").join("Captures");
    let _ = fs::create_dir_all(&fallback);
    fallback
}

/// Validate received image payload before writing to disk.
pub fn validate_image_payload(
    data: &[u8],
    expected_size: Option<u32>,
    format_label: &str,
) -> Result<(), String> {
    if data.is_empty() {
        return Err("Image payload is empty.".to_string());
    }
    if let Some(expected) = expected_size.filter(|&s| s > 0) {
        if data.len() != expected as usize {
            return Err(format!(
                "Payload length mismatch: expected {} bytes, received {} bytes.",
                expected,
                data.len()
            ));
        }
    }
    match format_label {
        "JPEG" => {
            if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
                return Err("Invalid JPEG header (missing SOI marker 0xFFD8).".to_string());
            }
        }
        "NEF" | "CR2" | "ARW" | "DNG" | "TIFF" => {
            let is_tiff_le = data.len() >= 4
                && data[0] == 0x49
                && data[1] == 0x49
                && data[2] == 0x2A
                && data[3] == 0x00;
            let is_tiff_be = data.len() >= 4
                && data[0] == 0x4D
                && data[1] == 0x4D
                && data[2] == 0x00
                && data[3] == 0x2A;
            if !is_tiff_le && !is_tiff_be {
                return Err("Invalid TIFF/RAW header signature.".to_string());
            }
        }
        "CR3" => {
            if data.len() < 12 || &data[4..12] != b"ftypcrx " {
                return Err("Invalid Canon CR3 ISO-BMFF header signature.".to_string());
            }
        }
        "RAF" if data.len() < 16 || &data[0..16] != b"FUJIFILMCCD-RAW " => {
            return Err("Invalid Fujifilm RAF header signature.".to_string());
        }
        _ => {}
    }
    Ok(())
}

/// Backoff retry schedule (ms) used when WPD burst shooting encounters `ERROR_BUSY`
/// or a partial SD card flush (`validate_image_payload` size mismatch).
pub const WPD_TRANSFER_RETRY_DELAYS_MS: [u64; 3] = [200, 500, 1000];

/// Returns true when a payload validation error looks like a transient partial write
/// during rapid burst shooting (empty buffer or size mismatch before SD card flush completes).
pub fn is_retryable_payload_error(err: &str) -> bool {
    err.contains("Payload length mismatch") || err.contains("Image payload is empty")
}

/// Pins RAW + JPEG pairs (sharing the same filename stem, e.g. `DSC_0001.NEF` and `DSC_0001.JPG`)
/// to the same destination folder even if the user changes the capture folder mid-shot, while
/// ensuring subsequent unstarted shots immediately adopt the new destination.
pub struct PairDestinationTracker {
    entries: HashMap<String, (PathBuf, PathBuf, Option<String>, Instant)>,
}

impl PairDestinationTracker {
    const PAIR_TTL: Duration = Duration::from_secs(30);

    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }

    pub fn resolve_for_filename(
        &mut self,
        filename: &str,
        live_settings: &CaptureSettings,
    ) -> (PathBuf, PathBuf, Option<String>) {
        let now = Instant::now();
        self.entries
            .retain(|_, (_, _, _, seen_at)| now.duration_since(*seen_at) <= Self::PAIR_TTL);

        let stem = Path::new(filename)
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty());

        if let Some(ref key) = stem {
            if let Some((root_dir, capture_dir, session_folder, _)) = self.entries.get(key) {
                return (root_dir.clone(), capture_dir.clone(), session_folder.clone());
            }
        }

        let root_dir = PathBuf::from(&live_settings.capture_dir);
        let capture_dir = live_settings.effective_capture_dir();
        let session_folder = live_settings.sanitized_session_name();

        if let Some(key) = stem {
            self.entries.insert(
                key,
                (root_dir.clone(), capture_dir.clone(), session_folder.clone(), now),
            );
        }

        (root_dir, capture_dir, session_folder)
    }
}

impl Default for PairDestinationTracker {
    fn default() -> Self {
        Self::new()
    }
}

/// Atomically save a verified image payload without ever overwriting an existing file,
/// guarding against disconnected/read-only paths and returning an optional low-disk-space warning.
pub fn save_photo_atomically_checked(
    dir: &Path,
    original_filename: &str,
    data: &[u8],
) -> Result<(PathBuf, Option<String>), String> {
    let space_status = crate::media::check_storage_ready(dir, data.len() as u64)?;

    let safe_name = Path::new(original_filename)
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| {
            s.chars()
                .map(|c| match c {
                    '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
                    _ => c,
                })
                .collect::<String>()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("CAPTURE_{}.JPG", now_epoch_ms()));

    let stem = Path::new(&safe_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("CAPTURE");
    let ext = Path::new(&safe_name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("JPG");

    let mut target = dir.join(&safe_name);
    let mut counter: u32 = 1;
    while target.exists() {
        target = dir.join(format!("{}_{}.{}", stem, counter, ext));
        counter += 1;
    }

    let tmp_path = dir.join(format!(
        ".{}.{}.part",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("capture"),
        now_epoch_ms()
    ));

    let write_res = (|| -> Result<(), String> {
        let mut file =
            File::create(&tmp_path).map_err(|e| format!("Failed to create temp file: {}", e))?;
        file.write_all(data)
            .map_err(|e| format!("Failed to write image data: {}", e))?;
        file.flush()
            .map_err(|e| format!("Failed to flush image data: {}", e))?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, &target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to finalize saved photo: {}", err));
    }

    Ok((target, space_status.low_space_warning))
}

/// Atomically save a verified image payload without ever overwriting an existing file.
pub fn save_photo_atomically(
    dir: &Path,
    original_filename: &str,
    data: &[u8],
) -> Result<PathBuf, String> {
    save_photo_atomically_checked(dir, original_filename, data).map(|(path, _)| path)
}

/// Extract raw JPEG preview bytes from a JPEG file or from the largest embedded
/// JPEG preview stream inside a RAW (`.NEF`, `.CR2`, `.CR3`, `.ARW`, `.DNG`, `.RAF`, `.TIFF`) file.
pub fn extract_embedded_jpeg_bytes<'a>(data: &'a [u8], format_label: &str) -> Option<&'a [u8]> {
    const MAX_PREVIEW_BYTES: usize = 6 * 1024 * 1024;
    if format_label == "JPEG" {
        if data.len() >= 4 && data[0] == 0xFF && data[1] == 0xD8 && data.len() <= MAX_PREVIEW_BYTES
        {
            return Some(data);
        }
        return None;
    }

    // O(1) direct embedded JPEG offset lookup for Fujifilm `.RAF` files
    if data.len() >= 92 && &data[0..16] == b"FUJIFILMCCD-RAW " {
        let jpeg_off = u32::from_be_bytes([data[84], data[85], data[86], data[87]]) as usize;
        let jpeg_len = u32::from_be_bytes([data[88], data[89], data[90], data[91]]) as usize;
        if jpeg_off < data.len() && jpeg_len > 0 && jpeg_len <= MAX_PREVIEW_BYTES {
            let end = jpeg_off.saturating_add(jpeg_len).min(data.len());
            let candidate = &data[jpeg_off..end];
            if candidate.len() >= 4 && candidate[0] == 0xFF && candidate[1] == 0xD8 {
                return Some(candidate);
            }
        }
    }

    // Scan RAW/TIFF for the largest embedded JPEG preview (SOI 0xFF 0xD8 0xFF .. EOI 0xFF 0xD9).
    let mut best_slice: Option<&[u8]> = None;
    let mut i = 0usize;
    while i + 3 < data.len() {
        if data[i] == 0xFF && data[i + 1] == 0xD8 && data[i + 2] == 0xFF {
            let mut j = i + 3;
            while j + 1 < data.len() {
                if data[j] == 0xFF && data[j + 1] == 0xD9 {
                    let candidate = &data[i..=j + 1];
                    if candidate.len() >= 4096
                        && candidate.len() <= MAX_PREVIEW_BYTES
                        && best_slice.is_none_or(|b| candidate.len() > b.len())
                    {
                        best_slice = Some(candidate);
                    }
                    i = j + 2;
                    break;
                }
                j += 1;
            }
            if j + 1 >= data.len() {
                break;
            }
        } else {
            i += 1;
        }
    }

    best_slice
}

/// Extract a browser-renderable `data:image/jpeg;base64,...` preview from a JPEG
/// or from the embedded JPEG preview stream inside a Nikon `.NEF` RAW file.
pub fn extract_preview_data_url(data: &[u8], format_label: &str) -> Option<String> {
    extract_embedded_jpeg_bytes(data, format_label)
        .map(|jpg| format!("data:image/jpeg;base64,{}", base64_encode(jpg)))
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Format PTP capture date (`YYYYMMDDTHHMMSS`) into human-readable time/date if present.
pub fn format_ptp_capture_date(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() >= 15 && trimmed.as_bytes()[8] == b'T' {
        let y = &trimmed[0..4];
        let m = &trimmed[4..6];
        let d = &trimmed[6..8];
        let hh = &trimmed[9..11];
        let mm = &trimmed[11..13];
        let ss = &trimmed[13..15];
        Some(format!("{}-{}-{} {}:{}:{}", y, m, d, hh, mm, ss))
    } else if !trimmed.is_empty() {
        Some(trimmed.to_string())
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Active Session & Single-Owner Physical Shutter Capture Monitor
// ---------------------------------------------------------------------------

enum SessionTransportKind {
    RawPtp {
        client: Mutex<PtpClient<Box<dyn PtpTransport>>>,
    },
    Wpd {
        device_info: Mutex<CameraDeviceInfo>,
    },
}

struct ActivePtpSession {
    session: CameraSession,
    device_id: String,
    backend_id: String,
    transport: SessionTransportKind,
    capabilities: Mutex<CameraCapabilities>,
    cancel_source: CancellationSource,
    monitor_thread: Mutex<Option<JoinHandle<()>>>,
}

/// Full USB/PTP session manager for physical DSLR hardware (Engine layer).
pub struct UsbPtpFoundation {
    next_session_seq: AtomicU64,
    active: Mutex<Option<Arc<ActivePtpSession>>>,
    capture_settings: SharedCaptureSettings,
}

impl UsbPtpFoundation {
    pub fn new() -> Self {
        Self::with_capture_settings(new_shared_capture_settings())
    }

    pub fn with_capture_settings(capture_settings: SharedCaptureSettings) -> Self {
        Self {
            next_session_seq: AtomicU64::new(1),
            active: Mutex::new(None),
            capture_settings,
        }
    }

    fn current_capture_settings(settings: &SharedCaptureSettings) -> CaptureSettings {
        settings
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// Open a genuine USB/PTP session:
    /// 1. Claim USB Still Image interface and identify Bulk/Interrupt endpoints.
    /// 2. Execute PTP `OpenSession (0x1002)`.
    /// 3. Execute PTP `GetDeviceInfo (0x1001)` and derive honest capabilities.
    /// 4. Snapshot existing object handles on storage so old photos are never re-downloaded.
    /// 5. Start the single-owner background physical-shutter capture monitor.
    pub fn open_session(
        &self,
        backend_id: &str,
        device: &CameraDevice,
        sink: Option<Arc<dyn BackendEventSink>>,
    ) -> Result<CameraSession, CameraError> {
        let (bus_number, device_address) = extract_usb_bus_address(device).ok_or_else(|| {
            CameraError::connection(
                "USB_TRANSPORT_METADATA_MISSING",
                "Camera USB address unavailable",
                "TetherDesk could not determine the USB bus address for the selected camera.",
                true,
                "Scan for cameras again and reconnect.",
                Some(format!("Missing busNumber/deviceAddress on {}", device.id)),
            )
        })?;

        // Close any leftover session before opening a new one.
        if let Some(prev) = self.active.lock().ok().and_then(|mut g| g.take()) {
            Self::teardown_active(prev);
        }

        // Try direct USB/PTP first; if Windows WPD/MTP driver owns the device
        // (DeviceBusy / DriverIncompatible), seamlessly use native Windows WPD!
        let raw_transport_res = RusbPtpTransport::open(bus_number, device_address);
        let transport: Box<dyn PtpTransport> = match raw_transport_res {
            Ok(t) => Box::new(t),
            Err(err @ PtpError::DeviceBusy(_)) | Err(err @ PtpError::DriverIncompatible(_)) => {
                #[cfg(windows)]
                {
                    let _ = err;
                    return self.open_wpd_session(backend_id, device, sink);
                }
                #[cfg(not(windows))]
                {
                    return Err(err.into_camera_error("USB interface claim"));
                }
            }
            Err(err) => return Err(err.into_camera_error("USB interface claim")),
        };
        let mut client = PtpClient::new(transport);

        // Step 1: Real PTP OpenSession (0x1002).
        client
            .open_session()
            .map_err(|e| e.into_camera_error("PTP OpenSession"))?;

        // Step 2: Real PTP GetDeviceInfo (0x1001).
        let ptp_info = match client.get_device_info() {
            Ok(info) => info,
            Err(err) => {
                let _ = client.close_session();
                return Err(err.into_camera_error("PTP GetDeviceInfo"));
            }
        };

        let capabilities = client.derive_capabilities();

        // Step 3: Snapshot existing object handles so only NEW physical captures are transferred.
        let mut seen_handles = HashSet::new();
        if capabilities.storage_enumeration == CapabilitySupport::Supported
            && capabilities.object_discovery == CapabilitySupport::Supported
        {
            if let Ok(storages) = client.get_storage_ids() {
                for storage_id in storages {
                    if let Ok(handles) = client.get_object_handles(storage_id) {
                        for h in handles {
                            seen_handles.insert(h);
                        }
                    }
                }
            }
        }

        let seq = self.next_session_seq.fetch_add(1, Ordering::Relaxed);
        let session = CameraSession {
            session_id: format!("usb-ptp-{}", seq),
            backend_id: backend_id.to_string(),
            device_id: device.id.clone(),
            opened_at_ms: now_epoch_ms(),
            status_summary: format!(
                "PTP session active ({})",
                if ptp_info.model.is_empty() {
                    device.display_name.clone()
                } else {
                    ptp_info.model.clone()
                }
            ),
        };

        let (cancel_source, cancel_token) = CancellationSource::new();
        let active_session = Arc::new(ActivePtpSession {
            session: session.clone(),
            device_id: device.id.clone(),
            backend_id: backend_id.to_string(),
            transport: SessionTransportKind::RawPtp {
                client: Mutex::new(client),
            },
            capabilities: Mutex::new(capabilities.clone()),
            cancel_source,
            monitor_thread: Mutex::new(None),
        });

        // Start physical shutter capture monitor only when tethered transfer is actually supported.
        if capabilities.tethered_transfer == CapabilitySupport::Supported {
            if let Some(event_sink) = sink {
                let active_for_thread = Arc::clone(&active_session);
                let capture_settings = Arc::clone(&self.capture_settings);
                let model_name = non_empty(&ptp_info.model)
                    .or_else(|| device.model.clone())
                    .or_else(|| Some(device.display_name.clone()));

                if let Ok(handle) = thread::Builder::new()
                    .name("tetherdesk-ptp-monitor".to_string())
                    .spawn(move || {
                        run_capture_monitor(
                            active_for_thread,
                            event_sink,
                            capture_settings,
                            seen_handles,
                            model_name,
                            cancel_token,
                        );
                    })
                {
                    if let Ok(mut slot) = active_session.monitor_thread.lock() {
                        *slot = Some(handle);
                    }
                }
            }
        }

        if let Ok(mut slot) = self.active.lock() {
            *slot = Some(active_session);
        }

        Ok(session)
    }

    /// Retrieve verified connection-time device information from the active PTP/WPD session.
    pub fn read_device_info(
        &self,
        session: &CameraSession,
        _device: &CameraDevice,
    ) -> Result<CameraDeviceInfo, CameraError> {
        let active = self.get_active_matching(session)?;
        match &active.transport {
            SessionTransportKind::RawPtp { client } => {
                let mut client = client.lock().map_err(|_| {
                    CameraError::operation(
                        "PTP_LOCK_ERROR",
                        "Camera session busy",
                        "Could not acquire the active PTP session lock.",
                        false,
                        "Try again in a moment.",
                        None,
                    )
                })?;
                let info = client
                    .get_device_info()
                    .map_err(|e| e.into_camera_error("PTP GetDeviceInfo"))?;
                let caps = client.derive_capabilities();
                if let Ok(mut cap_guard) = active.capabilities.lock() {
                    *cap_guard = caps;
                }
                Ok(info.to_camera_device_info(client.endpoint_summary()))
            }
            SessionTransportKind::Wpd { device_info } => {
                let mut info = device_info
                    .lock()
                    .map_err(|_| {
                        CameraError::operation(
                            "PTP_LOCK_ERROR",
                            "Camera session busy",
                            "Could not read WPD device info.",
                            false,
                            "Try again in a moment.",
                            None,
                        )
                    })?
                    .clone();
                info.retrieved_at_ms = now_epoch_ms();
                Ok(info)
            }
        }
    }

    /// Return verified capabilities derived strictly from the active PTP session's DeviceInfo.
    pub fn capabilities(&self) -> CameraCapabilities {
        if let Ok(guard) = self.active.lock() {
            if let Some(active) = guard.as_ref() {
                if let Ok(caps) = active.capabilities.lock() {
                    return caps.clone();
                }
            }
        }
        CameraCapabilities::unknown()
    }

    /// Trigger remote shutter capture (`OP_INITIATE_CAPTURE`) on the active raw PTP session.
    pub fn trigger_shutter(&self, session: &CameraSession) -> Result<(), CameraError> {
        let active = self.get_active_matching(session)?;
        match &active.transport {
            SessionTransportKind::RawPtp { client } => {
                let mut guard = client.lock().map_err(|_| {
                    CameraError::operation(
                        "PTP_LOCK_ERROR",
                        "Camera session busy",
                        "Could not acquire the camera session lock for remote shutter.",
                        false,
                        "Try again in a moment.",
                        None,
                    )
                })?;
                guard
                    .initiate_capture()
                    .map_err(|e| e.into_camera_error("InitiateCapture").with_scope(super::types::ErrorScope::Operation))
            }
            #[cfg(windows)]
            SessionTransportKind::Wpd { .. } => Err(CameraError::operation(
                "REMOTE_SHUTTER_UNSUPPORTED",
                "Remote shutter is not supported on WPD sessions",
                "Windows Portable Devices does not expose remote shutter capture for this camera.",
                false,
                "Press the physical shutter button on your camera.",
                None,
            )),
        }
    }

    pub fn close_session(&self, session: &CameraSession) -> Result<(), CameraError> {
        let active = self.active.lock().ok().and_then(|mut guard| {
            if guard
                .as_ref()
                .is_some_and(|a| a.session.session_id == session.session_id)
            {
                guard.take()
            } else {
                None
            }
        });
        if let Some(active) = active {
            Self::teardown_active(active);
        }
        Ok(())
    }

    fn get_active_matching(&self, session: &CameraSession) -> Result<Arc<ActivePtpSession>, CameraError> {
        let guard = self.active.lock().map_err(|_| {
            CameraError::operation(
                "PTP_LOCK_ERROR",
                "Camera state unavailable",
                "Internal camera session lock was poisoned.",
                false,
                "Restart TetherDesk.",
                None,
            )
        })?;
        guard
            .as_ref()
            .filter(|a| a.session.session_id == session.session_id)
            .cloned()
            .ok_or_else(|| {
                CameraError::operation(
                    "NOT_CONNECTED",
                    "No active PTP session",
                    "The camera PTP session is no longer active.",
                    true,
                    "Connect your camera in Studio and try again.",
                    None,
                )
            })
    }

    fn teardown_active(active: Arc<ActivePtpSession>) {
        active.cancel_source.cancel();
        if let Ok(mut handle_slot) = active.monitor_thread.lock() {
            if let Some(handle) = handle_slot.take() {
                let _ = handle.join();
            }
        }
        if let SessionTransportKind::RawPtp { client } = &active.transport {
            if let Ok(mut client) = client.lock() {
                let _ = client.close_session();
            }
        }
    }

    #[cfg(windows)]
    fn open_wpd_session(
        &self,
        backend_id: &str,
        device: &CameraDevice,
        sink: Option<Arc<dyn BackendEventSink>>,
    ) -> Result<CameraSession, CameraError> {
        let seq = self.next_session_seq.fetch_add(1, Ordering::Relaxed);
        let session_id = format!("win-wpd-{}", seq);
        let (cancel_source, cancel_token) = CancellationSource::new();

        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<
            Result<(CameraDeviceInfo, CameraCapabilities, String), CameraError>,
        >(1);

        let device_clone = device.clone();
        let backend_id_str = backend_id.to_string();
        let session_id_for_thread = session_id.clone();
        let capture_settings = Arc::clone(&self.capture_settings);

        let monitor_handle = thread::Builder::new()
            .name("tetherdesk-wpd-session".to_string())
            .spawn(move || {
                wpd_transport::run_wpd_session_thread(
                    device_clone,
                    backend_id_str,
                    session_id_for_thread,
                    capture_settings,
                    sink,
                    cancel_token,
                    ready_tx,
                );
            })
            .map_err(|e| {
                CameraError::connection(
                    "WPD_THREAD_FAILED",
                    "Could not start camera session",
                    "Failed to start the Windows Portable Devices session worker.",
                    false,
                    "Try connecting again.",
                    Some(e.to_string()),
                )
            })?;

        let (device_info, capabilities, summary) = match ready_rx.recv() {
            Ok(Ok(data)) => data,
            Ok(Err(err)) => {
                cancel_source.cancel();
                let _ = monitor_handle.join();
                return Err(err);
            }
            Err(_) => {
                cancel_source.cancel();
                let _ = monitor_handle.join();
                return Err(CameraError::connection(
                    "WPD_INIT_ABORTED",
                    "Camera session aborted",
                    "The Windows Portable Devices session closed before completing initialization.",
                    true,
                    "Reconnect the USB cable and try again.",
                    None,
                ));
            }
        };

        let session = CameraSession {
            session_id,
            backend_id: backend_id.to_string(),
            device_id: device.id.clone(),
            opened_at_ms: now_epoch_ms(),
            status_summary: summary,
        };

        let active_session = Arc::new(ActivePtpSession {
            session: session.clone(),
            device_id: device.id.clone(),
            backend_id: backend_id.to_string(),
            transport: SessionTransportKind::Wpd {
                device_info: Mutex::new(device_info),
            },
            capabilities: Mutex::new(capabilities),
            cancel_source,
            monitor_thread: Mutex::new(Some(monitor_handle)),
        });

        if let Ok(mut slot) = self.active.lock() {
            *slot = Some(active_session);
        }

        Ok(session)
    }
}

impl Default for UsbPtpFoundation {
    fn default() -> Self {
        Self::new()
    }
}

/// Single-owner capture monitor loop:
/// 1. Listens on USB Interrupt-IN for `ObjectAdded (0x4002)` events.
/// 2. Falls back to controlled object-handle enumeration every 1.5s to support
///    cameras (such as Nikon D5000 in card-save mode) that may not push Interrupt-IN events.
/// 3. Transfers, validates, and atomically saves each newly captured photo once.
fn run_capture_monitor(
    active: Arc<ActivePtpSession>,
    sink: Arc<dyn BackendEventSink>,
    capture_settings: SharedCaptureSettings,
    mut seen_handles: HashSet<u32>,
    camera_model: Option<String>,
    cancel: CancellationToken,
) {
    let mut last_enum_check = Instant::now();
    let mut last_telemetry_poll = Instant::now() - TELEMETRY_POLL_INTERVAL;
    let mut last_activity = Instant::now();
    let mut failed_retries: BTreeMap<u32, u8> = BTreeMap::new();
    let mut pair_tracker = PairDestinationTracker::new();

    while !cancel.is_cancelled() {
        let mut newly_detected: Vec<u32> = Vec::new();
        let mut disconnected_reason: Option<String> = None;

        // Acquire single-owner PTP client lock for this iteration.
        let SessionTransportKind::RawPtp { client: client_mutex } = &active.transport else {
            break;
        };
        if let Ok(mut client) = client_mutex.lock() {
            if !client.is_session_open() {
                break;
            }

            // Primary path: non-blocking / short-timeout Interrupt-IN event poll.
            match client.poll_interrupt_event(INTERRUPT_POLL_TIMEOUT) {
                Ok(Some(evt)) => {
                    if (evt.code == EVT_OBJECT_ADDED || evt.code == EVT_NIKON_OBJECT_ADDED_SDRAM)
                        && !evt.params.is_empty()
                    {
                        let handle = evt.params[0];
                        if !seen_handles.contains(&handle) {
                            newly_detected.push(handle);
                        }
                    } else if evt.code == EVT_OBJECT_REMOVED && !evt.params.is_empty() {
                        seen_handles.remove(&evt.params[0]);
                    }
                }
                Ok(None) => {}
                Err(err) if err.is_disconnect() => {
                    disconnected_reason = Some(err.to_string());
                }
                Err(_) => {}
            }

            // Controlled fallback enumeration if no event arrived recently.
            if disconnected_reason.is_none()
                && newly_detected.is_empty()
                && last_enum_check.elapsed() >= FALLBACK_ENUM_INTERVAL
            {
                last_enum_check = Instant::now();
                match client.get_storage_ids() {
                    Ok(storages) => {
                        for storage_id in storages {
                            if cancel.is_cancelled() {
                                break;
                            }
                            match client.get_object_handles(storage_id) {
                                Ok(handles) => {
                                    for h in handles {
                                        if !seen_handles.contains(&h)
                                            && failed_retries.get(&h).copied().unwrap_or(0) < 2
                                        {
                                            newly_detected.push(h);
                                        }
                                    }
                                }
                                Err(err) if err.is_disconnect() => {
                                    disconnected_reason = Some(err.to_string());
                                    break;
                                }
                                Err(_) => {}
                            }
                        }
                    }
                    Err(err) if err.is_disconnect() => {
                        disconnected_reason = Some(err.to_string());
                    }
                    Err(_) => {}
                }
            }

            // Periodic camera battery & SD card free space telemetry (every 45s)
            if disconnected_reason.is_none()
                && newly_detected.is_empty()
                && last_telemetry_poll.elapsed() >= TELEMETRY_POLL_INTERVAL
            {
                last_telemetry_poll = Instant::now();
                let battery_percent = client.get_battery_level().ok();
                let mut storage_free_bytes = None;
                let mut storage_max_bytes = None;
                let mut remaining_shots = None;
                if let Ok(storages) = client.get_storage_ids() {
                    if let Some(&sid) = storages.first() {
                        if let Ok(sinfo) = client.get_storage_info(sid) {
                            if sinfo.free_space_bytes > 0 && sinfo.free_space_bytes != u64::MAX {
                                storage_free_bytes = Some(sinfo.free_space_bytes);
                            }
                            if sinfo.max_capacity > 0 && sinfo.max_capacity != u64::MAX {
                                storage_max_bytes = Some(sinfo.max_capacity);
                            }
                            if sinfo.free_space_images > 0 && sinfo.free_space_images != u32::MAX {
                                remaining_shots = Some(sinfo.free_space_images);
                            }
                        }
                    }
                }
                if battery_percent.is_some()
                    || storage_free_bytes.is_some()
                    || remaining_shots.is_some()
                {
                    sink.emit(BackendSignal::TelemetryUpdated {
                        backend_id: active.backend_id.clone(),
                        session_id: active.session.session_id.clone(),
                        device_id: active.device_id.clone(),
                        telemetry: CameraTelemetry {
                            battery_percent,
                            storage_free_bytes,
                            storage_max_bytes,
                            remaining_shots,
                            updated_at_ms: now_epoch_ms(),
                        },
                    });
                }
            }

            // Retrieve each newly detected object sequentially (one PTP transaction at a time).
            // Re-read live capture settings per transfer so unstarted transfers adopt new
            // destinations immediately while in-progress transfers finish in their original folder.
            for handle in newly_detected {
                if cancel.is_cancelled() || disconnected_reason.is_some() {
                    break;
                }
                if seen_handles.contains(&handle) {
                    continue;
                }

                let live_settings = UsbPtpFoundation::current_capture_settings(&capture_settings);

                match transfer_single_object(
                    &mut client,
                    handle,
                    &live_settings,
                    &mut pair_tracker,
                    camera_model.as_deref(),
                    &active,
                    &sink,
                ) {
                    Ok(Some(photo)) => {
                        seen_handles.insert(handle);
                        failed_retries.remove(&handle);
                        last_activity = Instant::now();
                        sink.emit(BackendSignal::PhotoTransferred {
                            backend_id: active.backend_id.clone(),
                            session_id: active.session.session_id.clone(),
                            device_id: active.device_id.clone(),
                            photo: Box::new(photo),
                        });
                        sink.emit(BackendSignal::TransferStatusChanged {
                            backend_id: active.backend_id.clone(),
                            session_id: active.session.session_id.clone(),
                            device_id: active.device_id.clone(),
                            state: TransferState::Completed,
                            progress: 100,
                            filename: None,
                            detail: Some("Photograph saved and ready for review.".to_string()),
                        });
                    }
                    Ok(None) => {
                        // Non-image object (folder, video, etc.): mark seen so we don't re-query.
                        seen_handles.insert(handle);
                    }
                    Err(err) if err.is_disconnect() => {
                        sink.emit(BackendSignal::TransferStatusChanged {
                            backend_id: active.backend_id.clone(),
                            session_id: active.session.session_id.clone(),
                            device_id: active.device_id.clone(),
                            state: TransferState::Failed,
                            progress: 0,
                            filename: None,
                            detail: Some("Camera disconnected during image transfer.".to_string()),
                        });
                        disconnected_reason = Some(err.to_string());
                    }
                    Err(err) => {
                        let attempts = failed_retries.entry(handle).or_insert(0);
                        *attempts += 1;
                        sink.emit(BackendSignal::TransferStatusChanged {
                            backend_id: active.backend_id.clone(),
                            session_id: active.session.session_id.clone(),
                            device_id: active.device_id.clone(),
                            state: TransferState::Failed,
                            progress: 0,
                            filename: None,
                            detail: Some(format!("Image transfer failed: {}", err)),
                        });
                    }
                }
            }
        }

        if let Some(reason) = disconnected_reason {
            let final_reason = if last_activity.elapsed() >= STANDBY_IDLE_THRESHOLD {
                format!("Camera may have entered auto-sleep / standby ({})", reason)
            } else {
                reason
            };
            sink.emit(BackendSignal::DeviceDisconnected {
                backend_id: active.backend_id.clone(),
                session_id: active.session.session_id.clone(),
                device_id: active.device_id.clone(),
                reason: final_reason,
            });
            break;
        }

        // Brief yield so `read_device_info` or `disconnect` can acquire the lock promptly.
        thread::sleep(Duration::from_millis(60));
    }
}

/// Execute GetObjectInfo -> validate format -> GetObject -> validate payload -> atomic save.
fn transfer_single_object<T: PtpTransport>(
    client: &mut PtpClient<T>,
    handle: u32,
    live_settings: &CaptureSettings,
    pair_tracker: &mut PairDestinationTracker,
    camera_model: Option<&str>,
    active: &ActivePtpSession,
    sink: &Arc<dyn BackendEventSink>,
) -> Result<Option<TransferredPhoto>, PtpError> {
    let info = client.get_object_info(handle)?;
    if !info.is_supported_photo() {
        return Ok(None);
    }

    let format_label = info.format_label();
    if live_settings.transfer_mode == TransferMode::JpegOnly && format_label != "JPEG" {
        return Ok(None);
    }

    let filename = if info.filename.trim().is_empty() {
        format!("IMG_{:08X}.{}", handle, format_label)
    } else {
        info.filename.clone()
    };

    let (root_dir, capture_dir, session_folder) =
        pair_tracker.resolve_for_filename(&filename, live_settings);

    sink.emit(BackendSignal::TransferStatusChanged {
        backend_id: active.backend_id.clone(),
        session_id: active.session.session_id.clone(),
        device_id: active.device_id.clone(),
        state: TransferState::Detected,
        progress: 15,
        filename: Some(filename.clone()),
        detail: Some(format!("Detected new photograph: {}", filename)),
    });

    sink.emit(BackendSignal::TransferStatusChanged {
        backend_id: active.backend_id.clone(),
        session_id: active.session.session_id.clone(),
        device_id: active.device_id.clone(),
        state: TransferState::Transferring,
        progress: 40,
        filename: Some(filename.clone()),
        detail: Some(format!("Receiving {} from camera…", filename)),
    });

    let payload = client.get_object(handle)?;
    validate_image_payload(
        &payload,
        Some(info.object_compressed_size),
        &format_label,
    )
    .map_err(PtpError::ProtocolError)?;

    sink.emit(BackendSignal::TransferStatusChanged {
        backend_id: active.backend_id.clone(),
        session_id: active.session.session_id.clone(),
        device_id: active.device_id.clone(),
        state: TransferState::Saving,
        progress: 85,
        filename: Some(filename.clone()),
        detail: Some(format!("Saving {} locally…", filename)),
    });

    let (saved_path, storage_warning) =
        save_photo_atomically_checked(&capture_dir, &filename, &payload)
            .map_err(PtpError::Io)?;
    let saved_filename = saved_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&filename)
        .to_string();

    let exif = extract_exif_metadata(&payload);
    let preview_path = crate::media::cache_preview_from_bytes(
        &root_dir,
        &saved_path,
        &format_label,
        &payload,
        exif.orientation,
    )
    .map(|p| p.to_string_lossy().to_string());

    let transferred = TransferredPhoto {
        id: format!("ptp:{:08X}:{:08X}:{}", info.storage_id, handle, now_epoch_ms()),
        storage_id: info.storage_id,
        object_handle: handle,
        filename: saved_filename,
        file_path: saved_path.to_string_lossy().to_string(),
        folder: session_folder,
        preview_path,
        preview_data_url: None,
        format: format_label,
        file_size_bytes: payload.len() as u64,
        width: exif
            .width
            .or_else(|| (info.image_pix_width > 0).then_some(info.image_pix_width)),
        height: exif
            .height
            .or_else(|| (info.image_pix_height > 0).then_some(info.image_pix_height)),
        captured_at: exif
            .captured_at
            .or_else(|| format_ptp_capture_date(&info.capture_date)),
        camera_model: exif
            .camera_model
            .or_else(|| camera_model.map(ToString::to_string)),
        shutter_speed: exif.shutter_speed,
        aperture: exif.aperture,
        iso: exif.iso,
        focal_length: exif.focal_length,
        lens_model: exif.lens_model,
        orientation: exif.orientation,
        is_simulated: false,
        storage_warning,
    };
    crate::media::index_transferred_photo_in_db(&root_dir, &transferred);
    Ok(Some(transferred))
}

#[cfg(windows)]
mod wpd_transport {
    use std::collections::{BTreeMap, HashSet};
    use std::ffi::c_void;
    use std::hash::{Hash, Hasher};
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::SyncSender;
    use std::thread;
    use std::time::{Duration, Instant};

    use windows::Win32::Devices::PortableDevices::{
        IEnumPortableDeviceObjectIDs, IPortableDevice, IPortableDeviceContent,
        IPortableDeviceEventCallback, IPortableDeviceEventCallback_Impl,
        IPortableDeviceKeyCollection, IPortableDeviceManager, IPortableDeviceProperties,
        IPortableDeviceResources, IPortableDeviceValues, PortableDeviceFTM,
        PortableDeviceKeyCollection, PortableDeviceManager, PortableDeviceValues,
        WPD_CLIENT_MAJOR_VERSION, WPD_CLIENT_MINOR_VERSION, WPD_CLIENT_NAME,
        WPD_CLIENT_REVISION, WPD_CONTENT_TYPE_FOLDER, WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT,
        WPD_CONTENT_TYPE_IMAGE, WPD_DEVICE_FIRMWARE_VERSION, WPD_DEVICE_MANUFACTURER,
        WPD_DEVICE_MODEL, WPD_DEVICE_OBJECT_ID, WPD_DEVICE_POWER_LEVEL,
        WPD_DEVICE_SERIAL_NUMBER, WPD_EVENT_OBJECT_ADDED, WPD_EVENT_PARAMETER_EVENT_ID,
        WPD_MEDIA_HEIGHT, WPD_MEDIA_WIDTH, WPD_OBJECT_CONTENT_TYPE, WPD_OBJECT_DATE_CREATED,
        WPD_OBJECT_NAME, WPD_OBJECT_ORIGINAL_FILE_NAME, WPD_OBJECT_SIZE, WPD_RESOURCE_DEFAULT,
        WPD_STORAGE_CAPACITY, WPD_STORAGE_FREE_SPACE_IN_BYTES,
        WPD_STORAGE_FREE_SPACE_IN_OBJECTS,
    };
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize, IStream, STGM_READ,
    };
    use windows::core::{GUID, PCWSTR, PWSTR, Ref, implement};

    use super::{
        PairDestinationTracker, STANDBY_IDLE_THRESHOLD, TELEMETRY_POLL_INTERVAL, UsbPtpFoundation,
        WPD_TRANSFER_RETRY_DELAYS_MS, is_retryable_payload_error, non_empty,
        save_photo_atomically_checked, validate_image_payload,
    };
    use crate::camera::backend::{BackendEventSink, BackendSignal, CancellationToken};
    use crate::camera::exif::extract_exif_metadata;
    use crate::camera::types::{
        CameraCapabilities, CameraDevice, CameraDeviceInfo, CameraError, CameraTelemetry,
        CapabilitySupport, TransferState, TransferredPhoto, TransportDiagnostics, now_epoch_ms,
    };
    use crate::media::{CaptureSettings, SharedCaptureSettings, TransferMode};

    const WPD_POLL_INTERVAL: Duration = Duration::from_millis(250);
    const WPD_EVENT_FALLBACK_POLL_INTERVAL: Duration = Duration::from_millis(1500);
    const WPD_SLEEP_SLICE: Duration = Duration::from_millis(50);

    /// Event-driven WPD callback registered via `IPortableDevice::Advise` so new
    /// photographs trigger immediate transfer without waiting for the fallback poll.
    #[implement(IPortableDeviceEventCallback)]
    struct WpdObjectAddedCallback {
        object_added: Arc<AtomicBool>,
    }

    impl IPortableDeviceEventCallback_Impl for WpdObjectAddedCallback_Impl {
        fn OnEvent(&self, peventparameters: Ref<'_, IPortableDeviceValues>) -> windows::core::Result<()> {
            if let Some(params) = peventparameters.as_ref() {
                if let Some(event_id) = get_guid_prop(params, &WPD_EVENT_PARAMETER_EVENT_ID) {
                    if event_id == WPD_EVENT_OBJECT_ADDED {
                        self.object_added.store(true, Ordering::Release);
                    }
                }
            }
            Ok(())
        }
    }

    fn read_wpd_telemetry(
        props: &IPortableDeviceProperties,
        known_containers: &HashSet<String>,
    ) -> Option<CameraTelemetry> {
        let mut battery_percent: Option<u8> = None;
        if let Ok(power_keys) = make_key_collection(&[WPD_DEVICE_POWER_LEVEL]) {
            if let Ok(vals) = unsafe { props.GetValues(WPD_DEVICE_OBJECT_ID, &power_keys) } {
                if let Some(level) = get_u32_prop(&vals, &WPD_DEVICE_POWER_LEVEL) {
                    battery_percent = Some(level.min(100) as u8);
                }
            }
        }

        let mut storage_free_bytes: Option<u64> = None;
        let mut storage_max_bytes: Option<u64> = None;
        let mut remaining_shots: Option<u32> = None;
        if let Ok(storage_keys) = make_key_collection(&[
            WPD_STORAGE_FREE_SPACE_IN_BYTES,
            WPD_STORAGE_CAPACITY,
            WPD_STORAGE_FREE_SPACE_IN_OBJECTS,
        ]) {
            for container_id in known_containers {
                let wide = to_wide(container_id);
                if let Ok(vals) = unsafe { props.GetValues(PCWSTR(wide.as_ptr()), &storage_keys) } {
                    let free = get_u64_prop(&vals, &WPD_STORAGE_FREE_SPACE_IN_BYTES)
                        .filter(|&v| v > 0 && v != u64::MAX);
                    let cap = get_u64_prop(&vals, &WPD_STORAGE_CAPACITY)
                        .filter(|&v| v > 0 && v != u64::MAX);
                    let objs = get_u64_prop(&vals, &WPD_STORAGE_FREE_SPACE_IN_OBJECTS)
                        .and_then(|v| u32::try_from(v).ok())
                        .filter(|&v| v > 0 && v != u32::MAX);
                    if free.is_some() || cap.is_some() || objs.is_some() {
                        storage_free_bytes = free;
                        storage_max_bytes = cap;
                        remaining_shots = objs;
                        break;
                    }
                }
            }
        }

        if battery_percent.is_some() || storage_free_bytes.is_some() || remaining_shots.is_some() {
            Some(CameraTelemetry {
                battery_percent,
                storage_free_bytes,
                storage_max_bytes,
                remaining_shots,
                updated_at_ms: now_epoch_ms(),
            })
        } else {
            None
        }
    }

    struct ComGuard;
    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe {
                CoUninitialize();
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn stable_hash_u32(s: &str) -> u32 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        s.hash(&mut hasher);
        (hasher.finish() & 0xFFFF_FFFF) as u32
    }

    fn is_disconnect_hresult(err: &windows::core::Error) -> bool {
        let code = err.code().0 as u32;
        matches!(
            code,
            0x8007_048F // HRESULT_FROM_WIN32(ERROR_DEVICE_NOT_CONNECTED)
                | 0x8007_0037 // ERROR_DEV_NOT_EXIST
                | 0x802A_0002 // WPD_E_DEVICE_NOT_OPEN
        )
    }

    fn is_retryable_wpd_hresult(err: &windows::core::Error) -> bool {
        let code = err.code().0 as u32;
        matches!(
            code,
            0x8007_00AA // HRESULT_FROM_WIN32(ERROR_BUSY)
                | 0x802A_0006 // WPD_E_DEVICE_BUSY
                | 0x8007_0020 // ERROR_SHARING_VIOLATION
                | 0x8007_0021 // ERROR_LOCK_VIOLATION
                | 0x8007_0015 // ERROR_NOT_READY
                | 0x8007_0079 // ERROR_SEM_TIMEOUT
        )
    }

    enum WpdTransferError {
        Disconnected(String),
        Failed(String),
        Cancelled,
    }

    fn sleep_interruptible(duration: Duration, cancel: &CancellationToken) -> bool {
        let start = Instant::now();
        while start.elapsed() < duration {
            if cancel.is_cancelled() {
                return false;
            }
            let remaining = duration.saturating_sub(start.elapsed());
            thread::sleep(remaining.min(WPD_SLEEP_SLICE));
        }
        !cancel.is_cancelled()
    }

    fn list_wpd_device_ids(manager: &IPortableDeviceManager) -> Result<Vec<String>, String> {
        unsafe {
            let _ = manager.RefreshDeviceList();
            let mut out = Vec::new();
            let mut seen = HashSet::new();

            // Query standard WPD devices.
            let mut count: u32 = 0;
            manager
                .GetDevices(std::ptr::null_mut(), &mut count)
                .map_err(|e| format!("IPortableDeviceManager::GetDevices(count) failed: {}", e))?;
            if count > 0 {
                let mut raw_ids = vec![PWSTR::null(); count as usize];
                manager
                    .GetDevices(raw_ids.as_mut_ptr(), &mut count)
                    .map_err(|e| {
                        format!("IPortableDeviceManager::GetDevices(list) failed: {}", e)
                    })?;
                for raw in raw_ids.into_iter().take(count as usize) {
                    if !raw.is_null() {
                        if let Ok(s) = raw.to_string() {
                            if seen.insert(s.clone()) {
                                out.push(s);
                            }
                        }
                        CoTaskMemFree(Some(raw.0 as *const c_void));
                    }
                }
            }

            // Also query private WPD devices (some PTP cameras register as private WPD devices).
            let mut priv_count: u32 = 0;
            if manager
                .GetPrivateDevices(std::ptr::null_mut(), &mut priv_count)
                .is_ok()
                && priv_count > 0
            {
                let mut raw_priv = vec![PWSTR::null(); priv_count as usize];
                if manager
                    .GetPrivateDevices(raw_priv.as_mut_ptr(), &mut priv_count)
                    .is_ok()
                {
                    for raw in raw_priv.into_iter().take(priv_count as usize) {
                        if !raw.is_null() {
                            if let Ok(s) = raw.to_string() {
                                if seen.insert(s.clone()) {
                                    out.push(s);
                                }
                            }
                            CoTaskMemFree(Some(raw.0 as *const c_void));
                        }
                    }
                }
            }

            Ok(out)
        }
    }

    fn query_wpd_friendly_info(
        manager: &IPortableDeviceManager,
        wpd_id: &str,
    ) -> (Option<String>, Option<String>) {
        let wide_id = to_wide(wpd_id);
        let friendly = unsafe {
            let mut len: u32 = 0;
            if manager
                .GetDeviceFriendlyName(PCWSTR(wide_id.as_ptr()), PWSTR::null(), &mut len)
                .is_ok()
                && len > 0
            {
                let mut buf = vec![0u16; len as usize];
                if manager
                    .GetDeviceFriendlyName(
                        PCWSTR(wide_id.as_ptr()),
                        PWSTR(buf.as_mut_ptr()),
                        &mut len,
                    )
                    .is_ok()
                {
                    while buf.last() == Some(&0) {
                        buf.pop();
                    }
                    non_empty(&String::from_utf16_lossy(&buf))
                } else {
                    None
                }
            } else {
                None
            }
        };

        let manufacturer = unsafe {
            let mut len: u32 = 0;
            if manager
                .GetDeviceManufacturer(PCWSTR(wide_id.as_ptr()), PWSTR::null(), &mut len)
                .is_ok()
                && len > 0
            {
                let mut buf = vec![0u16; len as usize];
                if manager
                    .GetDeviceManufacturer(
                        PCWSTR(wide_id.as_ptr()),
                        PWSTR(buf.as_mut_ptr()),
                        &mut len,
                    )
                    .is_ok()
                {
                    while buf.last() == Some(&0) {
                        buf.pop();
                    }
                    non_empty(&String::from_utf16_lossy(&buf))
                } else {
                    None
                }
            } else {
                None
            }
        };

        (friendly, manufacturer)
    }

    fn select_matching_wpd_id(
        manager: &IPortableDeviceManager,
        device: &CameraDevice,
        wpd_ids: &[String],
    ) -> Result<String, String> {
        if wpd_ids.is_empty() {
            return Err("No Windows Portable Devices found.".to_string());
        }

        // 1. Strict VID/PID match in WPD PnP device ID (most reliable).
        if let Some(meta) = device
            .transport_diagnostics
            .as_ref()
            .map(|d| &d.metadata)
        {
            if let (Some(vid), Some(pid)) = (meta.get("vendorId"), meta.get("productId")) {
                let vid_hex = vid.trim_start_matches("0x").to_ascii_lowercase();
                let pid_hex = pid.trim_start_matches("0x").to_ascii_lowercase();
                let needle = format!("vid_{}&pid_{}", vid_hex, pid_hex);
                if let Some(found) = wpd_ids
                    .iter()
                    .find(|id| id.to_ascii_lowercase().contains(&needle))
                {
                    return Ok(found.clone());
                }
            }
        }

        // 2. Serial number match in WPD PnP device ID.
        if let Some(sn) = device.serial_number.as_ref() {
            let sn_low = sn.to_ascii_lowercase();
            if let Some(found) = wpd_ids
                .iter()
                .find(|id| id.to_ascii_lowercase().contains(&sn_low))
            {
                return Ok(found.clone());
            }
        }

        // 3. Friendly name / manufacturer match (never match unrelated devices like PCIE CardReader!).
        let model_tokens: Vec<String> = [
            device.model.as_deref(),
            Some(device.display_name.as_str()),
        ]
        .into_iter()
        .flatten()
        .map(|s| s.to_ascii_lowercase())
        .collect();
        let mfg_low = device
            .manufacturer
            .as_deref()
            .map(|s| s.to_ascii_lowercase());

        let mut inspected = Vec::new();
        for id in wpd_ids {
            let (friendly, mfg) = query_wpd_friendly_info(manager, id);
            let f_low = friendly.as_deref().unwrap_or("").to_ascii_lowercase();
            let m_low = mfg.as_deref().unwrap_or("").to_ascii_lowercase();
            inspected.push(format!(
                "{} ({})",
                friendly.as_deref().unwrap_or("unnamed"),
                mfg.as_deref().unwrap_or("unknown")
            ));

            let matches_model = !f_low.is_empty()
                && model_tokens
                    .iter()
                    .any(|tok| tok.contains(&f_low) || f_low.contains(tok));
            let matches_mfg = mfg_low.as_ref().is_some_and(|want| {
                !m_low.is_empty() && (want.contains(&m_low) || m_low.contains(want))
            });

            if matches_model || matches_mfg {
                return Ok(id.clone());
            }
        }

        Err(format!(
            "No matching WPD camera found for {}. WPD devices seen: [{}]",
            device.display_name,
            inspected.join(", ")
        ))
    }

    fn get_string_prop(values: &IPortableDeviceValues, key: &PROPERTYKEY) -> Option<String> {
        unsafe {
            let pwstr = values.GetStringValue(key).ok()?;
            let result = pwstr.to_string().ok();
            CoTaskMemFree(Some(pwstr.0 as *const c_void));
            result.and_then(|s| non_empty(&s))
        }
    }

    fn get_u64_prop(values: &IPortableDeviceValues, key: &PROPERTYKEY) -> Option<u64> {
        unsafe { values.GetUnsignedLargeIntegerValue(key).ok() }
    }

    fn get_u32_prop(values: &IPortableDeviceValues, key: &PROPERTYKEY) -> Option<u32> {
        unsafe { values.GetUnsignedIntegerValue(key).ok() }
    }

    fn get_guid_prop(values: &IPortableDeviceValues, key: &PROPERTYKEY) -> Option<GUID> {
        unsafe { values.GetGuidValue(key).ok() }
    }

    fn make_key_collection(keys: &[PROPERTYKEY]) -> Result<IPortableDeviceKeyCollection, String> {
        unsafe {
            let coll: IPortableDeviceKeyCollection =
                CoCreateInstance(&PortableDeviceKeyCollection, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| format!("Create PortableDeviceKeyCollection failed: {}", e))?;
            for k in keys {
                coll.Add(k)
                    .map_err(|e| format!("KeyCollection::Add failed: {}", e))?;
            }
            Ok(coll)
        }
    }

    fn read_wpd_device_info(
        props: &IPortableDeviceProperties,
        wpd_id: &str,
        fallback_device: &CameraDevice,
    ) -> CameraDeviceInfo {
        let keys = make_key_collection(&[
            WPD_DEVICE_MANUFACTURER,
            WPD_DEVICE_MODEL,
            WPD_DEVICE_SERIAL_NUMBER,
            WPD_DEVICE_FIRMWARE_VERSION,
        ]);

        let (manufacturer, model, serial_number, firmware_version) = match keys {
            Ok(k) => unsafe {
                match props.GetValues(WPD_DEVICE_OBJECT_ID, &k) {
                    Ok(vals) => (
                        get_string_prop(&vals, &WPD_DEVICE_MANUFACTURER),
                        get_string_prop(&vals, &WPD_DEVICE_MODEL),
                        get_string_prop(&vals, &WPD_DEVICE_SERIAL_NUMBER),
                        get_string_prop(&vals, &WPD_DEVICE_FIRMWARE_VERSION),
                    ),
                    Err(_) => (None, None, None, None),
                }
            },
            Err(_) => (None, None, None, None),
        };

        let mut metadata = BTreeMap::new();
        metadata.insert("transport".to_string(), "Windows Portable Devices (WPD/MTP)".to_string());
        metadata.insert("wpdDeviceId".to_string(), wpd_id.to_string());

        CameraDeviceInfo {
            manufacturer: manufacturer.or_else(|| fallback_device.manufacturer.clone()),
            model: model.or_else(|| fallback_device.model.clone()),
            serial_number: serial_number.or_else(|| fallback_device.serial_number.clone()),
            firmware_version,
            verified_by_device: true,
            retrieved_at_ms: now_epoch_ms(),
            transport_diagnostics: Some(TransportDiagnostics {
                transport_kind: "win-wpd".to_string(),
                endpoint_summary: Some("Windows Portable Devices (WPD/MTP)".to_string()),
                metadata,
            }),
        }
    }

    fn enumerate_children(
        content: &IPortableDeviceContent,
        parent_id: &str,
    ) -> Result<Vec<String>, windows::core::Error> {
        let wide_parent = to_wide(parent_id);
        let enum_ids: IEnumPortableDeviceObjectIDs = unsafe {
            content.EnumObjects(0, PCWSTR(wide_parent.as_ptr()), None)?
        };
        let mut out = Vec::new();
        let mut batch = [PWSTR::null(); 32];
        loop {
            let mut fetched: u32 = 0;
            let hr = unsafe { enum_ids.Next(&mut batch, &mut fetched) };
            for raw in batch.iter_mut().take(fetched as usize) {
                if !raw.is_null() {
                    if let Ok(s) = unsafe { raw.to_string() } {
                        out.push(s);
                    }
                    unsafe {
                        CoTaskMemFree(Some(raw.0 as *const c_void));
                    }
                    *raw = PWSTR::null();
                }
            }
            if fetched == 0 || hr.is_err() {
                break;
            }
        }
        Ok(out)
    }

    /// Fast incremental scan: skips `GetValues(WPD_OBJECT_CONTENT_TYPE)` for any
    /// already-known leaf object ID in `seen_ids`, eliminating hundreds of redundant
    /// USB/WPD round-trips on SD cards with existing photos.
    fn collect_new_leaf_object_ids(
        content: &IPortableDeviceContent,
        props: &IPortableDeviceProperties,
        type_key: &IPortableDeviceKeyCollection,
        seen_ids: &HashSet<String>,
        known_containers: &mut HashSet<String>,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>, windows::core::Error> {
        let mut stack = vec!["DEVICE".to_string()];
        let mut visited_this_pass = HashSet::new();
        let mut new_leaves = Vec::new();

        while let Some(parent) = stack.pop() {
            if cancel.is_cancelled() {
                break;
            }
            if !visited_this_pass.insert(parent.clone()) {
                continue;
            }
            let children = enumerate_children(content, &parent)?;
            for child in children {
                if cancel.is_cancelled() {
                    break;
                }
                // Fast path 1: already-seen leaf photo -> zero WPD property calls!
                if seen_ids.contains(&child) {
                    continue;
                }
                // Fast path 2: known folder/storage -> recurse without querying type again!
                if known_containers.contains(&child) {
                    stack.push(child);
                    continue;
                }
                // Unknown new object: query content type once to classify folder vs leaf.
                let wide_child = to_wide(&child);
                let content_type = unsafe {
                    props
                        .GetValues(PCWSTR(wide_child.as_ptr()), type_key)
                        .ok()
                        .and_then(|v| get_guid_prop(&v, &WPD_OBJECT_CONTENT_TYPE))
                };
                if content_type == Some(WPD_CONTENT_TYPE_FOLDER)
                    || content_type == Some(WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT)
                {
                    known_containers.insert(child.clone());
                    stack.push(child);
                } else {
                    new_leaves.push(child);
                }
            }
        }
        Ok(new_leaves)
    }

    fn read_stream_bytes(
        stream: &IStream,
        chunk_size: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, String> {
        let buf_len = chunk_size.clamp(16 * 1024, 1024 * 1024);
        let mut buf = vec![0u8; buf_len];
        let mut out = Vec::new();

        loop {
            if cancel.is_cancelled() {
                return Err("Transfer cancelled.".to_string());
            }
            let mut bytes_read: u32 = 0;
            let hr = unsafe {
                stream.Read(
                    buf.as_mut_ptr() as *mut c_void,
                    buf.len() as u32,
                    Some(&mut bytes_read),
                )
            };
            if bytes_read > 0 {
                out.extend_from_slice(&buf[..bytes_read as usize]);
            }
            if hr.is_err() {
                return Err(format!("IStream::Read failed: 0x{:08X}", hr.0 as u32));
            }
            if bytes_read == 0 {
                break;
            }
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn transfer_wpd_object(
        props: &IPortableDeviceProperties,
        resources: &IPortableDeviceResources,
        object_id: &str,
        live_settings: &CaptureSettings,
        pair_tracker: &mut PairDestinationTracker,
        camera_model: Option<&str>,
        backend_id: &str,
        session_id: &str,
        device_id: &str,
        sink: &Option<Arc<dyn BackendEventSink>>,
        cancel: &CancellationToken,
    ) -> Result<Option<TransferredPhoto>, WpdTransferError> {
        let keys = make_key_collection(&[
            WPD_OBJECT_CONTENT_TYPE,
            WPD_OBJECT_ORIGINAL_FILE_NAME,
            WPD_OBJECT_NAME,
            WPD_OBJECT_SIZE,
            WPD_MEDIA_WIDTH,
            WPD_MEDIA_HEIGHT,
            WPD_OBJECT_DATE_CREATED,
        ])
        .map_err(WpdTransferError::Failed)?;

        let wide_id = to_wide(object_id);
        let values = unsafe {
            props
                .GetValues(PCWSTR(wide_id.as_ptr()), &keys)
                .map_err(|e| {
                    if is_disconnect_hresult(&e) {
                        WpdTransferError::Disconnected(format!("WPD GetValues({}) disconnected: {}", object_id, e))
                    } else {
                        WpdTransferError::Failed(format!("WPD GetValues({}) failed: {}", object_id, e))
                    }
                })?
        };

        let content_type = get_guid_prop(&values, &WPD_OBJECT_CONTENT_TYPE);
        let filename = get_string_prop(&values, &WPD_OBJECT_ORIGINAL_FILE_NAME)
            .or_else(|| get_string_prop(&values, &WPD_OBJECT_NAME))
            .unwrap_or_else(|| format!("CAPTURE_{}.JPG", now_epoch_ms()));

        let ext = Path::new(&filename)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_uppercase())
            .unwrap_or_default();

        let is_image = content_type == Some(WPD_CONTENT_TYPE_IMAGE)
            || matches!(
                ext.as_str(),
                "NEF" | "CR2" | "CR3" | "ARW" | "DNG" | "RAF" | "JPG" | "JPEG" | "TIF" | "TIFF"
            );
        if !is_image {
            return Ok(None);
        }

        let format_label = if ext == "NEF" {
            "NEF".to_string()
        } else if matches!(ext.as_str(), "CR2" | "CR3" | "ARW" | "DNG" | "RAF") {
            ext.clone()
        } else if ext == "JPG" || ext == "JPEG" {
            "JPEG".to_string()
        } else if ext == "TIF" || ext == "TIFF" {
            "TIFF".to_string()
        } else {
            "JPEG".to_string()
        };

        if live_settings.transfer_mode == TransferMode::JpegOnly && format_label != "JPEG" {
            return Ok(None);
        }

        let (root_dir, capture_dir, session_folder) =
            pair_tracker.resolve_for_filename(&filename, live_settings);

        let mut expected_size =
            get_u64_prop(&values, &WPD_OBJECT_SIZE).and_then(|s| u32::try_from(s).ok());
        let width = get_u32_prop(&values, &WPD_MEDIA_WIDTH).filter(|&w| w > 0);
        let height = get_u32_prop(&values, &WPD_MEDIA_HEIGHT).filter(|&h| h > 0);
        let captured_at = get_string_prop(&values, &WPD_OBJECT_DATE_CREATED);

        if let Some(s) = sink.as_ref() {
            s.emit(BackendSignal::TransferStatusChanged {
                backend_id: backend_id.to_string(),
                session_id: session_id.to_string(),
                device_id: device_id.to_string(),
                state: TransferState::Detected,
                progress: 15,
                filename: Some(filename.clone()),
                detail: Some(format!("Detected new photograph: {}", filename)),
            });
            s.emit(BackendSignal::TransferStatusChanged {
                backend_id: backend_id.to_string(),
                session_id: session_id.to_string(),
                device_id: device_id.to_string(),
                state: TransferState::Transferring,
                progress: 40,
                filename: Some(filename.clone()),
                detail: Some(format!("Receiving {} from camera…", filename)),
            });
        }

        // Backoff retry loop (200ms -> 500ms -> 1000ms) for rapid burst shooting where WPD
        // enumerates the new object before the camera finishes flushing it to the SD card.
        let mut attempt: usize = 0;
        let (payload, verified_format) = loop {
            if cancel.is_cancelled() {
                return Err(WpdTransferError::Cancelled);
            }

            if attempt > 0 {
                // Re-read expected object size in case the camera finalized the SD card write.
                if let Ok(fresh_vals) = unsafe { props.GetValues(PCWSTR(wide_id.as_ptr()), &keys) }
                {
                    if let Some(fresh_size) = get_u64_prop(&fresh_vals, &WPD_OBJECT_SIZE)
                        .and_then(|s| u32::try_from(s).ok())
                    {
                        expected_size = Some(fresh_size);
                    }
                }
            }

            let mut optimal_buf_size: u32 = 1024 * 1024;
            let mut stream_opt: Option<IStream> = None;
            let stream_res = unsafe {
                resources.GetStream(
                    PCWSTR(wide_id.as_ptr()),
                    &WPD_RESOURCE_DEFAULT,
                    STGM_READ.0,
                    &mut optimal_buf_size,
                    &mut stream_opt,
                )
            };

            let stream = match stream_res {
                Ok(()) => match stream_opt {
                    Some(s) => s,
                    None => {
                        if let Some(&delay_ms) = WPD_TRANSFER_RETRY_DELAYS_MS.get(attempt) {
                            attempt += 1;
                            if !sleep_interruptible(Duration::from_millis(delay_ms), cancel) {
                                return Err(WpdTransferError::Cancelled);
                            }
                            continue;
                        }
                        return Err(WpdTransferError::Failed(
                            "WPD GetStream returned null IStream".to_string(),
                        ));
                    }
                },
                Err(e) => {
                    if is_disconnect_hresult(&e) {
                        return Err(WpdTransferError::Disconnected(format!(
                            "WPD GetStream({}) disconnected: {}",
                            object_id, e
                        )));
                    }
                    if is_retryable_wpd_hresult(&e) {
                        if let Some(&delay_ms) = WPD_TRANSFER_RETRY_DELAYS_MS.get(attempt) {
                            attempt += 1;
                            if let Some(s) = sink.as_ref() {
                                s.emit(BackendSignal::TransferStatusChanged {
                                    backend_id: backend_id.to_string(),
                                    session_id: session_id.to_string(),
                                    device_id: device_id.to_string(),
                                    state: TransferState::Transferring,
                                    progress: 40,
                                    filename: Some(filename.clone()),
                                    detail: Some(format!(
                                        "Camera busy flushing {} — retrying ({}/{})…",
                                        filename,
                                        attempt,
                                        WPD_TRANSFER_RETRY_DELAYS_MS.len()
                                    )),
                                });
                            }
                            if !sleep_interruptible(Duration::from_millis(delay_ms), cancel) {
                                return Err(WpdTransferError::Cancelled);
                            }
                            continue;
                        }
                    }
                    return Err(WpdTransferError::Failed(format!(
                        "WPD GetStream({}) failed: {}",
                        object_id, e
                    )));
                }
            };

            let payload = match read_stream_bytes(&stream, optimal_buf_size as usize, cancel) {
                Ok(bytes) => bytes,
                Err(err) => {
                    if cancel.is_cancelled() {
                        return Err(WpdTransferError::Cancelled);
                    }
                    if let Some(&delay_ms) = WPD_TRANSFER_RETRY_DELAYS_MS.get(attempt) {
                        attempt += 1;
                        if !sleep_interruptible(Duration::from_millis(delay_ms), cancel) {
                            return Err(WpdTransferError::Cancelled);
                        }
                        continue;
                    }
                    return Err(WpdTransferError::Failed(err));
                }
            };

            // Detect actual image format from payload magic bytes when extension is missing or ambiguous,
            // preserving specific TIFF-based RAW labels (CR2, ARW, DNG, NEF).
            let verified_format = if payload.len() >= 4 && payload[0] == 0xFF && payload[1] == 0xD8
            {
                "JPEG".to_string()
            } else if payload.len() >= 16 && &payload[0..16] == b"FUJIFILMCCD-RAW " {
                "RAF".to_string()
            } else if payload.len() >= 12 && &payload[4..12] == b"ftypcrx " {
                "CR3".to_string()
            } else if payload.len() >= 4
                && ((payload[0] == 0x49
                    && payload[1] == 0x49
                    && payload[2] == 0x2A
                    && payload[3] == 0x00)
                    || (payload[0] == 0x4D
                        && payload[1] == 0x4D
                        && payload[2] == 0x00
                        && payload[3] == 0x2A))
            {
                if ext == "TIF" || ext == "TIFF" {
                    "TIFF".to_string()
                } else if matches!(ext.as_str(), "NEF" | "CR2" | "ARW" | "DNG") {
                    ext.clone()
                } else {
                    "NEF".to_string()
                }
            } else {
                format_label.clone()
            };

            match validate_image_payload(&payload, expected_size, &verified_format) {
                Ok(()) => break (payload, verified_format),
                Err(err) if is_retryable_payload_error(&err) => {
                    if let Some(&delay_ms) = WPD_TRANSFER_RETRY_DELAYS_MS.get(attempt) {
                        attempt += 1;
                        if let Some(s) = sink.as_ref() {
                            s.emit(BackendSignal::TransferStatusChanged {
                                backend_id: backend_id.to_string(),
                                session_id: session_id.to_string(),
                                device_id: device_id.to_string(),
                                state: TransferState::Transferring,
                                progress: 45,
                                filename: Some(filename.clone()),
                                detail: Some(format!(
                                    "Waiting for {} to finish writing — retry {}/{}…",
                                    filename,
                                    attempt,
                                    WPD_TRANSFER_RETRY_DELAYS_MS.len()
                                )),
                            });
                        }
                        if !sleep_interruptible(Duration::from_millis(delay_ms), cancel) {
                            return Err(WpdTransferError::Cancelled);
                        }
                        continue;
                    }
                    return Err(WpdTransferError::Failed(err));
                }
                Err(err) => return Err(WpdTransferError::Failed(err)),
            }
        };

        if let Some(s) = sink.as_ref() {
            s.emit(BackendSignal::TransferStatusChanged {
                backend_id: backend_id.to_string(),
                session_id: session_id.to_string(),
                device_id: device_id.to_string(),
                state: TransferState::Saving,
                progress: 85,
                filename: Some(filename.clone()),
                detail: Some(format!("Saving {} locally…", filename)),
            });
        }

        let (saved_path, storage_warning) =
            save_photo_atomically_checked(&capture_dir, &filename, &payload)
                .map_err(WpdTransferError::Failed)?;
        let saved_filename = saved_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&filename)
            .to_string();
        let exif = extract_exif_metadata(&payload);
        let preview_path = crate::media::cache_preview_from_bytes(
            &root_dir,
            &saved_path,
            &verified_format,
            &payload,
            exif.orientation,
        )
        .map(|p| p.to_string_lossy().to_string());

        let transferred = TransferredPhoto {
            id: format!("wpd:{}:{}", stable_hash_u32(object_id), now_epoch_ms()),
            storage_id: 1,
            object_handle: stable_hash_u32(object_id),
            filename: saved_filename,
            file_path: saved_path.to_string_lossy().to_string(),
            folder: session_folder,
            preview_path,
            preview_data_url: None,
            format: verified_format,
            file_size_bytes: payload.len() as u64,
            width: exif.width.or(width),
            height: exif.height.or(height),
            captured_at: exif.captured_at.or(captured_at),
            camera_model: exif
                .camera_model
                .or_else(|| camera_model.map(ToString::to_string)),
            shutter_speed: exif.shutter_speed,
            aperture: exif.aperture,
            iso: exif.iso,
            focal_length: exif.focal_length,
            lens_model: exif.lens_model,
            orientation: exif.orientation,
            is_simulated: false,
            storage_warning,
        };
        crate::media::index_transferred_photo_in_db(&root_dir, &transferred);
        Ok(Some(transferred))
    }

    fn is_wpd_jpeg_hint(
        props: &IPortableDeviceProperties,
        name_keys: &IPortableDeviceKeyCollection,
        object_id: &str,
    ) -> bool {
        let wide_id = to_wide(object_id);
        let filename = unsafe {
            props
                .GetValues(PCWSTR(wide_id.as_ptr()), name_keys)
                .ok()
                .and_then(|v| {
                    get_string_prop(&v, &WPD_OBJECT_ORIGINAL_FILE_NAME)
                        .or_else(|| get_string_prop(&v, &WPD_OBJECT_NAME))
                })
        };
        filename.is_some_and(|name| {
            let up = name.to_ascii_uppercase();
            up.ends_with(".JPG") || up.ends_with(".JPEG")
        })
    }

    pub fn run_wpd_session_thread(
        device: CameraDevice,
        backend_id: String,
        session_id: String,
        capture_settings: SharedCaptureSettings,
        sink: Option<Arc<dyn BackendEventSink>>,
        cancel: CancellationToken,
        ready_tx: SyncSender<Result<(CameraDeviceInfo, CameraCapabilities, String), CameraError>>,
    ) {
        let init_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if init_hr.is_err() {
            let _ = ready_tx.send(Err(CameraError::connection(
                "WPD_COM_INIT_FAILED",
                "Could not initialize Windows camera service",
                "Windows COM initialization failed for Portable Devices.",
                false,
                "Restart TetherDesk and try again.",
                Some(format!("CoInitializeEx failed: 0x{:08X}", init_hr.0 as u32)),
            )));
            return;
        }
        let _com_guard = ComGuard;

        let manager: IPortableDeviceManager = match unsafe {
            CoCreateInstance(&PortableDeviceManager, None, CLSCTX_INPROC_SERVER)
        } {
            Ok(m) => m,
            Err(e) => {
                let missing_wpd = !crate::os_compat::is_wpd_dll_available();
                let (what, action) = if missing_wpd {
                    (
                        "Windows Portable Devices (PortableDeviceApi.dll) is missing on this Windows N/KN edition.",
                        "Install the free 'Media Feature Pack' under Windows Settings → Optional features and restart Windows.",
                    )
                } else {
                    (
                        "Could not access the Windows Portable Devices manager.",
                        "Verify the camera is powered on and recognized in Windows Device Manager.",
                    )
                };
                let _ = ready_tx.send(Err(CameraError::connection(
                    "WPD_MANAGER_FAILED",
                    "Windows Portable Devices unavailable",
                    what,
                    missing_wpd,
                    action,
                    Some(e.to_string()),
                )));
                return;
            }
        };

        let wpd_ids = match list_wpd_device_ids(&manager) {
            Ok(ids) => ids,
            Err(detail) => {
                let _ = ready_tx.send(Err(CameraError::connection(
                    "WPD_ENUM_FAILED",
                    "Could not list Windows camera devices",
                    "Windows Portable Devices failed to enumerate connected cameras.",
                    true,
                    "Reconnect the USB cable and try again.",
                    Some(detail),
                )));
                return;
            }
        };

        let wpd_id = match select_matching_wpd_id(&manager, &device, &wpd_ids) {
            Ok(id) => id,
            Err(detail) => {
                let _ = ready_tx.send(Err(CameraError::connection(
                    "WPD_DEVICE_NOT_FOUND",
                    "Camera not ready in Windows Portable Devices",
                    "The camera was detected on USB, but Windows Portable Devices has not exposed it yet.",
                    true,
                    "Ensure the camera is switched ON, wait 2 seconds, and click Connect Camera again.",
                    Some(detail),
                )));
                return;
            }
        };

        let client_info: IPortableDeviceValues = match unsafe {
            CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER)
        } {
            Ok(v) => v,
            Err(e) => {
                let _ = ready_tx.send(Err(CameraError::connection(
                    "WPD_CLIENT_INFO_FAILED",
                    "Camera session setup failed",
                    "Could not create Windows Portable Devices client info.",
                    false,
                    "Try connecting again.",
                    Some(e.to_string()),
                )));
                return;
            }
        };

        unsafe {
            let client_name = to_wide("TetherDesk");
            let _ = client_info.SetStringValue(&WPD_CLIENT_NAME, PCWSTR(client_name.as_ptr()));
            let _ = client_info.SetUnsignedIntegerValue(&WPD_CLIENT_MAJOR_VERSION, 1);
            let _ = client_info.SetUnsignedIntegerValue(&WPD_CLIENT_MINOR_VERSION, 0);
            let _ = client_info.SetUnsignedIntegerValue(&WPD_CLIENT_REVISION, 0);
        }

        let portable_device: IPortableDevice = match unsafe {
            CoCreateInstance(&PortableDeviceFTM, None, CLSCTX_INPROC_SERVER)
        } {
            Ok(d) => d,
            Err(e) => {
                let _ = ready_tx.send(Err(CameraError::connection(
                    "WPD_CREATE_FAILED",
                    "Camera session setup failed",
                    "Could not create Windows Portable Device handle.",
                    false,
                    "Try connecting again.",
                    Some(e.to_string()),
                )));
                return;
            }
        };

        let wide_wpd_id = to_wide(&wpd_id);
        if let Err(e) = unsafe { portable_device.Open(PCWSTR(wide_wpd_id.as_ptr()), &client_info) }
        {
            let _ = ready_tx.send(Err(CameraError::connection(
                "PTP_E_DEVICE_BUSY",
                "Could not open camera session",
                "Windows Portable Devices could not open the camera session.",
                true,
                "Close other photo apps (such as Windows Photos or Nikon Transfer), ensure the camera is awake, and try again.",
                Some(format!("IPortableDevice::Open failed: {}", e)),
            )));
            return;
        }

        let content: IPortableDeviceContent = match unsafe { portable_device.Content() } {
            Ok(c) => c,
            Err(e) => {
                let _ = unsafe { portable_device.Close() };
                let _ = ready_tx.send(Err(CameraError::connection(
                    "WPD_CONTENT_FAILED",
                    "Could not access camera storage",
                    "Connected to camera, but could not access its storage content interface.",
                    true,
                    "Ensure an SD card is inserted in your camera and reconnect.",
                    Some(e.to_string()),
                )));
                return;
            }
        };

        let props: IPortableDeviceProperties = match unsafe { content.Properties() } {
            Ok(p) => p,
            Err(e) => {
                let _ = unsafe { portable_device.Close() };
                let _ = ready_tx.send(Err(CameraError::connection(
                    "WPD_PROPS_FAILED",
                    "Could not access camera properties",
                    "Connected to camera, but could not read its property interface.",
                    true,
                    "Reconnect the camera and try again.",
                    Some(e.to_string()),
                )));
                return;
            }
        };

        let resources: IPortableDeviceResources = match unsafe { content.Transfer() } {
            Ok(r) => r,
            Err(e) => {
                let _ = unsafe { portable_device.Close() };
                let _ = ready_tx.send(Err(CameraError::connection(
                    "WPD_TRANSFER_FAILED",
                    "Could not access camera transfer interface",
                    "Connected to camera, but Windows did not expose its image transfer interface.",
                    true,
                    "Reconnect the camera and try again.",
                    Some(e.to_string()),
                )));
                return;
            }
        };

        let type_key = match make_key_collection(&[WPD_OBJECT_CONTENT_TYPE]) {
            Ok(k) => k,
            Err(detail) => {
                let _ = unsafe { portable_device.Close() };
                let _ = ready_tx.send(Err(CameraError::connection(
                    "WPD_KEY_FAILED",
                    "Camera session setup failed",
                    "Could not prepare WPD property query keys.",
                    false,
                    "Try connecting again.",
                    Some(detail),
                )));
                return;
            }
        };

        let device_info = read_wpd_device_info(&props, &wpd_id, &device);

        // Snapshot existing objects on the SD card so pre-existing photos are never re-downloaded.
        let mut seen_ids: HashSet<String> = HashSet::new();
        let mut known_containers: HashSet<String> = HashSet::new();
        let initial_objects = collect_new_leaf_object_ids(
            &content,
            &props,
            &type_key,
            &seen_ids,
            &mut known_containers,
            &cancel,
        )
        .unwrap_or_default();
        for id in initial_objects {
            seen_ids.insert(id);
        }

        let capabilities = CameraCapabilities {
            ptp_session: CapabilitySupport::Supported,
            device_info: CapabilitySupport::Supported,
            storage_enumeration: CapabilitySupport::Supported,
            object_discovery: CapabilitySupport::Supported,
            image_retrieval: CapabilitySupport::Supported,
            physical_shutter_detection: CapabilitySupport::Supported,
            tethered_transfer: CapabilitySupport::Supported,
            live_view: CapabilitySupport::Unsupported,
            remote_shutter: CapabilitySupport::Unsupported,
            video_capture: CapabilitySupport::Unsupported,
            battery_level: CapabilitySupport::Unknown,
            storage_info: CapabilitySupport::Supported,
        };

        let model_label = device_info
            .model
            .clone()
            .unwrap_or_else(|| device.display_name.clone());
        let summary = format!("WPD/PTP session active ({})", model_label);

        if ready_tx
            .send(Ok((device_info, capabilities, summary)))
            .is_err()
        {
            let _ = unsafe { portable_device.Close() };
            return;
        }

        // Register event-driven WPD object notifications (`IPortableDevice::Advise`)
        // to cut shutter-to-detection latency and reduce idle USB polling traffic.
        let object_added_flag = Arc::new(AtomicBool::new(false));
        let callback: IPortableDeviceEventCallback = WpdObjectAddedCallback {
            object_added: Arc::clone(&object_added_flag),
        }
        .into();
        let advise_cookie: Option<PWSTR> =
            unsafe { portable_device.Advise(0, &callback, None).ok() };
        let effective_poll_interval = if advise_cookie.is_some() {
            WPD_EVENT_FALLBACK_POLL_INTERVAL
        } else {
            WPD_POLL_INTERVAL
        };

        // Controlled physical-shutter capture monitor loop on this dedicated COM thread.
        let mut last_poll = Instant::now();
        let mut last_telemetry_poll = Instant::now() - TELEMETRY_POLL_INTERVAL;
        let mut last_activity = Instant::now();
        let mut failed_retries: BTreeMap<String, u8> = BTreeMap::new();
        let mut pair_tracker = PairDestinationTracker::new();

        while !cancel.is_cancelled() {
            let triggered_by_event = object_added_flag.swap(false, Ordering::AcqRel);
            if !triggered_by_event && last_poll.elapsed() < effective_poll_interval {
                // Poll battery & SD card telemetry every 45s while idle.
                if last_telemetry_poll.elapsed() >= TELEMETRY_POLL_INTERVAL {
                    last_telemetry_poll = Instant::now();
                    if let Some(telemetry) = read_wpd_telemetry(&props, &known_containers) {
                        if let Some(s) = sink.as_ref() {
                            s.emit(BackendSignal::TelemetryUpdated {
                                backend_id: backend_id.clone(),
                                session_id: session_id.clone(),
                                device_id: device.id.clone(),
                                telemetry,
                            });
                        }
                    }
                }
                thread::sleep(WPD_SLEEP_SLICE);
                continue;
            }
            last_poll = Instant::now();

            match collect_new_leaf_object_ids(
                &content,
                &props,
                &type_key,
                &seen_ids,
                &mut known_containers,
                &cancel,
            ) {
                Ok(mut new_ids) => {
                    let initial_settings =
                        UsbPtpFoundation::current_capture_settings(&capture_settings);

                    if new_ids.len() > 1 && initial_settings.transfer_mode == TransferMode::JpegFirst
                    {
                        if let Ok(name_keys) = make_key_collection(&[
                            WPD_OBJECT_ORIGINAL_FILE_NAME,
                            WPD_OBJECT_NAME,
                        ]) {
                            new_ids.sort_by_key(|id| !is_wpd_jpeg_hint(&props, &name_keys, id));
                        }
                    }

                    for obj_id in new_ids {
                        if cancel.is_cancelled() {
                            break;
                        }
                        if seen_ids.contains(&obj_id)
                            || failed_retries.get(&obj_id).copied().unwrap_or(0) >= 6
                        {
                            continue;
                        }

                        // Re-read live capture settings before each transfer starts so newly
                        // chosen folders apply immediately to unstarted transfers without
                        // affecting in-progress transfers or splitting RAW+JPEG pairs.
                        let live_settings =
                            UsbPtpFoundation::current_capture_settings(&capture_settings);

                        match transfer_wpd_object(
                            &props,
                            &resources,
                            &obj_id,
                            &live_settings,
                            &mut pair_tracker,
                            Some(&model_label),
                            &backend_id,
                            &session_id,
                            &device.id,
                            &sink,
                            &cancel,
                        ) {
                            Ok(Some(photo)) => {
                                seen_ids.insert(obj_id.clone());
                                failed_retries.remove(&obj_id);
                                last_activity = Instant::now();
                                if let Some(s) = sink.as_ref() {
                                    s.emit(BackendSignal::PhotoTransferred {
                                        backend_id: backend_id.clone(),
                                        session_id: session_id.clone(),
                                        device_id: device.id.clone(),
                                        photo: Box::new(photo),
                                    });
                                    s.emit(BackendSignal::TransferStatusChanged {
                                        backend_id: backend_id.clone(),
                                        session_id: session_id.clone(),
                                        device_id: device.id.clone(),
                                        state: TransferState::Completed,
                                        progress: 100,
                                        filename: None,
                                        detail: Some(
                                            "Photograph saved and ready for review.".to_string(),
                                        ),
                                    });
                                }
                            }
                            Ok(None) => {
                                // Non-image object: remember so we don't re-query.
                                seen_ids.insert(obj_id);
                            }
                            Err(WpdTransferError::Cancelled) => {
                                break;
                            }
                            Err(WpdTransferError::Disconnected(reason)) => {
                                if let Some(s) = sink.as_ref() {
                                    s.emit(BackendSignal::TransferStatusChanged {
                                        backend_id: backend_id.clone(),
                                        session_id: session_id.clone(),
                                        device_id: device.id.clone(),
                                        state: TransferState::Failed,
                                        progress: 0,
                                        filename: None,
                                        detail: Some(
                                            "Camera disconnected during image transfer.".to_string(),
                                        ),
                                    });
                                    s.emit(BackendSignal::DeviceDisconnected {
                                        backend_id: backend_id.clone(),
                                        session_id: session_id.clone(),
                                        device_id: device.id.clone(),
                                        reason,
                                    });
                                }
                                let _ = unsafe { portable_device.Close() };
                                return;
                            }
                            Err(WpdTransferError::Failed(err_msg)) => {
                                let attempts = failed_retries.entry(obj_id).or_insert(0);
                                *attempts += 1;
                                if let Some(s) = sink.as_ref() {
                                    s.emit(BackendSignal::TransferStatusChanged {
                                        backend_id: backend_id.clone(),
                                        session_id: session_id.clone(),
                                        device_id: device.id.clone(),
                                        state: TransferState::Failed,
                                        progress: 0,
                                        filename: None,
                                        detail: Some(format!("Image transfer failed: {}", err_msg)),
                                    });
                                }
                            }
                        }
                    }
                }
                Err(err) => {
                    if is_disconnect_hresult(&err) {
                        if let Some(s) = sink.as_ref() {
                            let reason = if last_activity.elapsed() >= STANDBY_IDLE_THRESHOLD {
                                format!(
                                    "Camera may have entered auto-sleep / standby (WPD: {})",
                                    err
                                )
                            } else {
                                format!("WPD device disconnected: {}", err)
                            };
                            s.emit(BackendSignal::DeviceDisconnected {
                                backend_id: backend_id.clone(),
                                session_id: session_id.clone(),
                                device_id: device.id.clone(),
                                reason,
                            });
                        }
                        break;
                    }
                }
            }
        }

        if let Some(cookie) = advise_cookie {
            unsafe {
                let _ = portable_device.Unadvise(PCWSTR(cookie.0));
                CoTaskMemFree(Some(cookie.0 as *const c_void));
            }
        }
        let _ = unsafe { portable_device.Close() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    fn encode_ptp_string(s: &str) -> Vec<u8> {
        if s.is_empty() {
            return vec![0];
        }
        let mut units: Vec<u16> = s.encode_utf16().collect();
        units.push(0);
        let mut out = vec![units.len() as u8];
        for u in units {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out
    }

    fn encode_u16_array(vals: &[u16]) -> Vec<u8> {
        let mut out = (vals.len() as u32).to_le_bytes().to_vec();
        for v in vals {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }

    fn encode_u32_array(vals: &[u32]) -> Vec<u8> {
        let mut out = (vals.len() as u32).to_le_bytes().to_vec();
        for v in vals {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }

    fn build_container(ctype: u16, code: u16, tx_id: u32, payload: &[u8]) -> Vec<u8> {
        let len = (PTP_HEADER_LEN + payload.len()) as u32;
        let mut out = Vec::with_capacity(len as usize);
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&ctype.to_le_bytes());
        out.extend_from_slice(&code.to_le_bytes());
        out.extend_from_slice(&tx_id.to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn build_d5000_device_info_payload(ops: &[u16], events: &[u16], props: &[u16]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&100u16.to_le_bytes()); // standard_version
        out.extend_from_slice(&0x0000000Au32.to_le_bytes()); // Nikon vendor_extension_id
        out.extend_from_slice(&100u16.to_le_bytes()); // vendor_extension_version
        out.extend_from_slice(&encode_ptp_string("Nikon PTP Extensions"));
        out.extend_from_slice(&0u16.to_le_bytes()); // functional_mode
        out.extend_from_slice(&encode_u16_array(ops));
        out.extend_from_slice(&encode_u16_array(events));
        out.extend_from_slice(&encode_u16_array(props));
        out.extend_from_slice(&encode_u16_array(&[FMT_EXIF_JPEG, FMT_UNDEFINED]));
        out.extend_from_slice(&encode_u16_array(&[FMT_EXIF_JPEG, FMT_UNDEFINED]));
        out.extend_from_slice(&encode_ptp_string("Nikon Corporation"));
        out.extend_from_slice(&encode_ptp_string("D5000"));
        out.extend_from_slice(&encode_ptp_string("V1.00"));
        out.extend_from_slice(&encode_ptp_string("6012345"));
        out
    }

    fn build_object_info_payload(
        storage_id: u32,
        format: u16,
        size: u32,
        width: u32,
        height: u32,
        filename: &str,
        capture_date: &str,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&storage_id.to_le_bytes());
        out.extend_from_slice(&format.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // protection
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // thumb_format
        out.extend_from_slice(&0u32.to_le_bytes()); // thumb_size
        out.extend_from_slice(&0u32.to_le_bytes()); // thumb_w
        out.extend_from_slice(&0u32.to_le_bytes()); // thumb_h
        out.extend_from_slice(&width.to_le_bytes());
        out.extend_from_slice(&height.to_le_bytes());
        out.extend_from_slice(&24u32.to_le_bytes()); // bit_depth
        out.extend_from_slice(&0u32.to_le_bytes()); // parent
        out.extend_from_slice(&0u16.to_le_bytes()); // assoc_type
        out.extend_from_slice(&0u32.to_le_bytes()); // assoc_desc
        out.extend_from_slice(&0u32.to_le_bytes()); // seq
        out.extend_from_slice(&encode_ptp_string(filename));
        out.extend_from_slice(&encode_ptp_string(capture_date));
        out.extend_from_slice(&encode_ptp_string(capture_date));
        out.extend_from_slice(&encode_ptp_string(""));
        out
    }

    struct MockPtpTransport {
        reads: VecDeque<Result<Vec<u8>, PtpError>>,
        interrupts: VecDeque<Result<Option<Vec<u8>>, PtpError>>,
        written_commands: Vec<Vec<u8>>,
    }

    impl MockPtpTransport {
        fn new() -> Self {
            Self {
                reads: VecDeque::new(),
                interrupts: VecDeque::new(),
                written_commands: Vec::new(),
            }
        }

        fn queue_ok_response(&mut self, tx_id: u32) {
            self.reads
                .push_back(Ok(build_container(CONTAINER_RESPONSE, RESP_OK, tx_id, &[])));
        }

        fn queue_data_and_ok(&mut self, opcode: u16, tx_id: u32, payload: &[u8]) {
            self.reads.push_back(Ok(build_container(
                CONTAINER_DATA,
                opcode,
                tx_id,
                payload,
            )));
            self.queue_ok_response(tx_id);
        }
    }

    impl PtpTransport for MockPtpTransport {
        fn write_bulk(&mut self, data: &[u8], _timeout: Duration) -> Result<usize, PtpError> {
            self.written_commands.push(data.to_vec());
            Ok(data.len())
        }

        fn read_bulk(&mut self, buf: &mut [u8], _timeout: Duration) -> Result<usize, PtpError> {
            let next = self
                .reads
                .pop_front()
                .unwrap_or_else(|| Err(PtpError::Timeout("mock queue empty".into())))?;
            let n = next.len().min(buf.len());
            buf[..n].copy_from_slice(&next[..n]);
            Ok(n)
        }

        fn read_interrupt(
            &mut self,
            buf: &mut [u8],
            _timeout: Duration,
        ) -> Result<Option<usize>, PtpError> {
            let Some(next) = self.interrupts.pop_front() else {
                return Ok(None);
            };
            match next? {
                Some(data) => {
                    let n = data.len().min(buf.len());
                    buf[..n].copy_from_slice(&data[..n]);
                    Ok(Some(n))
                }
                None => Ok(None),
            }
        }

        fn endpoint_summary(&self) -> String {
            "MockPTP (OUT 0x01, IN 0x82, INT 0x83)".to_string()
        }
    }

    #[test]
    fn ptp_session_open_device_info_and_honest_capability_derivation() {
        let mut transport = MockPtpTransport::new();
        // OpenSession (tx 0)
        transport.queue_ok_response(0);
        // GetDeviceInfo (tx 1)
        let info_payload = build_d5000_device_info_payload(
            &[
                OP_GET_DEVICE_INFO,
                OP_OPEN_SESSION,
                OP_CLOSE_SESSION,
                OP_GET_STORAGE_IDS,
                OP_GET_STORAGE_INFO,
                OP_GET_OBJECT_HANDLES,
                OP_GET_OBJECT_INFO,
                OP_GET_OBJECT,
            ],
            &[EVT_OBJECT_ADDED, EVT_CAPTURE_COMPLETE],
            &[PROP_BATTERY_LEVEL],
        );
        transport.queue_data_and_ok(OP_GET_DEVICE_INFO, 1, &info_payload);
        // CloseSession (tx 2)
        transport.queue_ok_response(2);

        let mut client = PtpClient::new(transport);
        client.open_session().expect("OpenSession should succeed");
        assert!(client.is_session_open());

        let info = client.get_device_info().expect("GetDeviceInfo should parse");
        assert_eq!(info.manufacturer, "Nikon Corporation");
        assert_eq!(info.model, "D5000");
        assert_eq!(info.device_version, "V1.00");
        assert_eq!(info.serial_number, "6012345");

        let caps = client.derive_capabilities();
        assert_eq!(caps.ptp_session, CapabilitySupport::Supported);
        assert_eq!(caps.device_info, CapabilitySupport::Supported);
        assert_eq!(caps.storage_enumeration, CapabilitySupport::Supported);
        assert_eq!(caps.object_discovery, CapabilitySupport::Supported);
        assert_eq!(caps.image_retrieval, CapabilitySupport::Supported);
        assert_eq!(caps.physical_shutter_detection, CapabilitySupport::Supported);
        assert_eq!(caps.tethered_transfer, CapabilitySupport::Supported);
        assert_eq!(caps.remote_shutter, CapabilitySupport::Unsupported);
        assert_eq!(caps.live_view, CapabilitySupport::Unsupported);
        assert_eq!(caps.battery_level, CapabilitySupport::Supported);

        client.close_session().expect("CloseSession should succeed");
        assert!(!client.is_session_open());
    }

    #[test]
    fn ptp_unsupported_operation_is_rejected_and_not_marked_supported() {
        let mut transport = MockPtpTransport::new();
        transport.queue_ok_response(0);
        // Camera omits OP_GET_OBJECT
        let info_payload = build_d5000_device_info_payload(
            &[OP_GET_DEVICE_INFO, OP_OPEN_SESSION, OP_GET_STORAGE_IDS],
            &[],
            &[],
        );
        transport.queue_data_and_ok(OP_GET_DEVICE_INFO, 1, &info_payload);

        let mut client = PtpClient::new(transport);
        client.open_session().unwrap();
        client.get_device_info().unwrap();

        let caps = client.derive_capabilities();
        assert_eq!(caps.image_retrieval, CapabilitySupport::Unsupported);
        assert_eq!(caps.tethered_transfer, CapabilitySupport::Unsupported);

        let err = client.get_object(0x0001).unwrap_err();
        assert_eq!(err, PtpError::OperationNotSupported(OP_GET_OBJECT));
    }

    #[test]
    fn ptp_detects_transaction_id_mismatch_partial_transfer_and_timeout() {
        // Transaction ID mismatch
        let mut t1 = MockPtpTransport::new();
        t1.reads.push_back(Ok(build_container(
            CONTAINER_RESPONSE,
            RESP_OK,
            999,
            &[],
        )));
        let mut c1 = PtpClient::new(t1);
        let err = c1.open_session().unwrap_err();
        assert!(matches!(err, PtpError::ProtocolError(_)));

        // Partial transfer (declares 200 bytes, only provides 40 then 0)
        let mut t2 = MockPtpTransport::new();
        let mut truncated = Vec::new();
        truncated.extend_from_slice(&200u32.to_le_bytes());
        truncated.extend_from_slice(&CONTAINER_DATA.to_le_bytes());
        truncated.extend_from_slice(&OP_GET_OBJECT.to_le_bytes());
        truncated.extend_from_slice(&1u32.to_le_bytes());
        truncated.extend_from_slice(&[0xFF; 28]);
        t2.reads.push_back(Ok(truncated));
        t2.reads.push_back(Ok(Vec::new()));
        let mut c2 = PtpClient::new(t2);
        let err2 = c2.get_object(0x10).unwrap_err();
        assert!(matches!(err2, PtpError::PartialTransfer { .. }));

        // Timeout
        let t3 = MockPtpTransport::new();
        let mut c3 = PtpClient::new(t3);
        let err3 = c3.open_session().unwrap_err();
        assert!(matches!(err3, PtpError::Timeout(_)));
    }

    #[test]
    fn ptp_object_discovery_deduplicates_handles_and_filters_folders() {
        let mut transport = MockPtpTransport::new();
        transport.queue_data_and_ok(OP_GET_STORAGE_IDS, 1, &encode_u32_array(&[0x00010001]));
        transport.queue_data_and_ok(
            OP_GET_OBJECT_HANDLES,
            2,
            &encode_u32_array(&[0x10, 0x20, 0x10, 0x30]),
        );
        // Folder object (Association)
        let folder_info =
            build_object_info_payload(0x00010001, FMT_ASSOCIATION, 0, 0, 0, "DCIM", "");
        transport.queue_data_and_ok(OP_GET_OBJECT_INFO, 3, &folder_info);
        // Nikon NEF reported with FMT_UNDEFINED
        let nef_info = build_object_info_payload(
            0x00010001,
            FMT_UNDEFINED,
            1024,
            4288,
            2848,
            "DSC_0001.NEF",
            "20261225T161500",
        );
        transport.queue_data_and_ok(OP_GET_OBJECT_INFO, 4, &nef_info);

        let mut client = PtpClient::new(transport);
        let storages = client.get_storage_ids().unwrap();
        assert_eq!(storages, vec![0x00010001]);

        let handles = client.get_object_handles(0x00010001).unwrap();
        assert_eq!(handles, vec![0x10, 0x20, 0x30]);

        let folder = client.get_object_info(0x10).unwrap();
        assert!(!folder.is_supported_photo());

        let nef = client.get_object_info(0x20).unwrap();
        assert!(nef.is_supported_photo());
        assert_eq!(nef.format_label(), "NEF");
        assert_eq!(
            format_ptp_capture_date(&nef.capture_date).as_deref(),
            Some("2026-12-25 16:15:00")
        );
    }

    #[test]
    fn ptp_interrupt_event_and_local_atomic_save_with_collision_handling() {
        let mut transport = MockPtpTransport::new();
        transport.interrupts.push_back(Ok(Some(build_container(
            CONTAINER_EVENT,
            EVT_OBJECT_ADDED,
            0,
            &0x00000042u32.to_le_bytes(),
        ))));

        let mut client = PtpClient::new(transport);
        let evt = client
            .poll_interrupt_event(Duration::from_millis(50))
            .unwrap()
            .expect("Expected ObjectAdded event");
        assert_eq!(evt.code, EVT_OBJECT_ADDED);
        assert_eq!(evt.params, vec![0x00000042]);

        // Image validation: JPEG valid vs corrupted vs wrong length
        let valid_jpg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0xFF, 0xD9];
        assert!(validate_image_payload(&valid_jpg, Some(valid_jpg.len() as u32), "JPEG").is_ok());
        assert!(validate_image_payload(&valid_jpg, Some(999), "JPEG").is_err());
        assert!(validate_image_payload(&[0x00, 0x01, 0x02, 0x03], None, "JPEG").is_err());
        assert!(validate_image_payload(&[], None, "JPEG").is_err());
        assert!(extract_preview_data_url(&valid_jpg, "JPEG").is_some());

        // Atomic save + collision avoidance
        let temp_dir = std::env::temp_dir().join(format!("tetherdesk_ptp_test_{}", now_epoch_ms()));
        let first = save_photo_atomically(&temp_dir, "DSC_0001.JPG", &valid_jpg).unwrap();
        let second = save_photo_atomically(&temp_dir, "DSC_0001.JPG", &valid_jpg).unwrap();
        assert_ne!(first, second);
        assert!(first.exists());
        assert!(second.exists());
        assert!(second.file_name().unwrap().to_string_lossy().contains("DSC_0001_1.JPG"));
        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn wpd_burst_retry_classifies_partial_flush_errors_and_schedule() {
        assert_eq!(WPD_TRANSFER_RETRY_DELAYS_MS, [200, 500, 1000]);

        let mismatch_err =
            validate_image_payload(&[0xFF, 0xD8, 0xFF, 0xD9], Some(4096), "JPEG").unwrap_err();
        assert!(is_retryable_payload_error(&mismatch_err));

        let empty_err = validate_image_payload(&[], Some(4096), "JPEG").unwrap_err();
        assert!(is_retryable_payload_error(&empty_err));

        let bad_magic_err =
            validate_image_payload(&[0x00, 0x01, 0x02, 0x03], None, "JPEG").unwrap_err();
        assert!(!is_retryable_payload_error(&bad_magic_err));
    }

    #[test]
    fn pair_destination_tracker_pins_raw_jpeg_pairs_and_routes_new_shots_to_updated_folder() {
        let mut tracker = PairDestinationTracker::new();

        let settings_a = CaptureSettings {
            capture_dir: r"C:\Shoots\SessionA".to_string(),
            transfer_mode: TransferMode::All,
            session_name: Some("Look1".to_string()),
        };
        let settings_b = CaptureSettings {
            capture_dir: r"C:\Shoots\SessionB".to_string(),
            transfer_mode: TransferMode::All,
            session_name: Some("Look2".to_string()),
        };

        // First half of RAW + JPEG pair starts under SessionA
        let (_, dir_jpg_1, folder_1) = tracker.resolve_for_filename("DSC_0001.JPG", &settings_a);
        assert_eq!(dir_jpg_1, PathBuf::from(r"C:\Shoots\SessionA").join("Look1"));
        assert_eq!(folder_1.as_deref(), Some("Look1"));

        // User switches destination to SessionB mid-pair: matching NEF must stay in SessionA!
        let (_, dir_nef_1, folder_nef_1) =
            tracker.resolve_for_filename("DSC_0001.NEF", &settings_b);
        assert_eq!(dir_nef_1, dir_jpg_1);
        assert_eq!(folder_nef_1.as_deref(), Some("Look1"));

        // Next unstarted shot immediately adopts SessionB for both JPEG and RAW
        let (_, dir_jpg_2, folder_2) = tracker.resolve_for_filename("DSC_0002.JPG", &settings_b);
        let (_, dir_nef_2, _) = tracker.resolve_for_filename("DSC_0002.NEF", &settings_b);
        assert_eq!(dir_jpg_2, PathBuf::from(r"C:\Shoots\SessionB").join("Look2"));
        assert_eq!(dir_nef_2, dir_jpg_2);
        assert_eq!(folder_2.as_deref(), Some("Look2"));
    }

    #[test]
    fn ptp_battery_level_and_remote_shutter_initiate_capture() {
        let mut transport = MockPtpTransport::new();
        transport.queue_ok_response(0); // OpenSession
        let info_payload = build_d5000_device_info_payload(
            &[
                OP_GET_DEVICE_INFO,
                OP_OPEN_SESSION,
                OP_INITIATE_CAPTURE,
                OP_GET_DEVICE_PROP_VALUE,
            ],
            &[EVT_OBJECT_ADDED],
            &[PROP_BATTERY_LEVEL],
        );
        transport.queue_data_and_ok(OP_GET_DEVICE_INFO, 1, &info_payload);
        // Battery level 84%
        transport.queue_data_and_ok(OP_GET_DEVICE_PROP_VALUE, 2, &[84u8]);
        // InitiateCapture OK
        transport.queue_ok_response(3);

        let mut client = PtpClient::new(transport);
        client.open_session().unwrap();
        client.get_device_info().unwrap();

        let caps = client.derive_capabilities();
        assert_eq!(caps.battery_level, CapabilitySupport::Supported);
        assert_eq!(caps.remote_shutter, CapabilitySupport::Supported);

        assert_eq!(client.get_battery_level().unwrap(), 84);
        client.initiate_capture().unwrap();
    }
}
