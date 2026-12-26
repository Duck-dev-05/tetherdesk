//! Pure-Rust EXIF metadata extractor for JPEG (APP1) and TIFF/NEF still photographs.
//!
//! Extracts real camera exposure settings (shutter speed, aperture, ISO, focal length),
//! lens model, camera model, capture timestamp, and pixel dimensions without external crates.

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExifMetadata {
    pub shutter_speed: Option<String>,
    pub aperture: Option<String>,
    pub iso: Option<String>,
    pub focal_length: Option<String>,
    pub lens_model: Option<String>,
    pub camera_model: Option<String>,
    pub captured_at: Option<String>,
    pub orientation: Option<u16>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

// TIFF / EXIF Tag IDs
const TAG_IMAGE_WIDTH: u16 = 0x0100;
const TAG_IMAGE_LENGTH: u16 = 0x0101;
const TAG_MODEL: u16 = 0x0110;
const TAG_ORIENTATION: u16 = 0x0112;
const TAG_DATETIME: u16 = 0x0132;
const TAG_SUB_IFDS: u16 = 0x014A;
const TAG_EXPOSURE_TIME: u16 = 0x829A;
const TAG_F_NUMBER: u16 = 0x829D;
const TAG_EXIF_IFD_POINTER: u16 = 0x8769;
const TAG_ISO_SPEED_RATINGS: u16 = 0x8827;
const TAG_DATETIME_ORIGINAL: u16 = 0x9003;
const TAG_FOCAL_LENGTH: u16 = 0x920A;
const TAG_MAKER_NOTE: u16 = 0x927C;
const TAG_PIXEL_X_DIMENSION: u16 = 0xA002;
const TAG_PIXEL_Y_DIMENSION: u16 = 0xA003;
const TAG_LENS_MODEL: u16 = 0xA434;

// Nikon Type 3 MakerNote Tag IDs
const TAG_NIKON_LENS: u16 = 0x0084;

// TIFF Field Types
const TYPE_ASCII: u16 = 2;
const TYPE_SHORT: u16 = 3;
const TYPE_LONG: u16 = 4;
const TYPE_RATIONAL: u16 = 5;
const TYPE_UNDEFINED: u16 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Endian {
    Little,
    Big,
}

/// Extract EXIF metadata from raw `.JPG`, `.NEF`/`.CR2`/`.ARW`/`.DNG`/`.TIF`,
/// Canon `.CR3` (ISO-BMFF `CMT1`/`CMT2`), or Fujifilm `.RAF` bytes.
pub fn extract_exif_metadata(data: &[u8]) -> ExifMetadata {
    if data.len() < 12 {
        return ExifMetadata::default();
    }

    // JPEG: starts with SOI 0xFF 0xD8
    if data[0] == 0xFF && data[1] == 0xD8 {
        return parse_jpeg_exif(data);
    }

    // TIFF / Nikon NEF / Canon CR2 / Sony ARW / Adobe DNG: starts with "II*\0" or "MM\0*"
    if is_tiff_header(data) {
        return parse_tiff_exif(data);
    }

    // Fujifilm RAF: 16-byte magic "FUJIFILMCCD-RAW ", big-endian u32 JPEG offset at 0x54 (84)
    if is_raf_header(data) {
        return parse_raf_exif(data);
    }

    // Canon CR3: ISO-BMFF container starting with `ftypcrx ` box -> `moov` -> Canon EXIF `uuid` -> `CMT1` / `CMT2`
    if is_cr3_header(data) {
        return parse_cr3_exif(data);
    }

    ExifMetadata::default()
}

fn is_raf_header(data: &[u8]) -> bool {
    data.len() >= 92 && &data[0..16] == b"FUJIFILMCCD-RAW "
}

fn parse_raf_exif(data: &[u8]) -> ExifMetadata {
    if data.len() < 92 {
        return ExifMetadata::default();
    }
    let jpeg_offset = u32::from_be_bytes([data[84], data[85], data[86], data[87]]) as usize;
    let jpeg_len = u32::from_be_bytes([data[88], data[89], data[90], data[91]]) as usize;
    if jpeg_offset >= data.len() {
        return ExifMetadata::default();
    }
    let end = if jpeg_len > 0 {
        jpeg_offset.saturating_add(jpeg_len).min(data.len())
    } else {
        data.len()
    };
    let slice = &data[jpeg_offset..end];
    if slice.len() >= 4 && slice[0] == 0xFF && slice[1] == 0xD8 {
        parse_jpeg_exif(slice)
    } else {
        ExifMetadata::default()
    }
}

/// Canon CR3 EXIF UUID (`85c0b687-820f-11e0-8111-f4ce462b6a48`) inside `moov`.
const CANON_CR3_EXIF_UUID: [u8; 16] = [
    0x85, 0xC0, 0xB6, 0x87, 0x82, 0x0F, 0x11, 0xE0, 0x81, 0x11, 0xF4, 0xCE, 0x46, 0x2B, 0x6A, 0x48,
];

fn is_cr3_header(data: &[u8]) -> bool {
    data.len() >= 16 && &data[4..8] == b"ftyp" && &data[8..12] == b"crx "
}

fn next_bmff_box(buf: &[u8], pos: usize) -> Option<([u8; 4], &[u8], usize)> {
    if pos + 8 > buf.len() {
        return None;
    }
    let raw_size = u32::from_be_bytes([buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]]) as usize;
    let box_type = [buf[pos + 4], buf[pos + 5], buf[pos + 6], buf[pos + 7]];

    let (header_len, total_size) = if raw_size == 1 {
        if pos + 16 > buf.len() {
            return None;
        }
        let ext = u64::from_be_bytes([
            buf[pos + 8],
            buf[pos + 9],
            buf[pos + 10],
            buf[pos + 11],
            buf[pos + 12],
            buf[pos + 13],
            buf[pos + 14],
            buf[pos + 15],
        ]);
        let sz = usize::try_from(ext).ok()?;
        (16usize, sz)
    } else if raw_size == 0 {
        (8usize, buf.len() - pos)
    } else {
        (8usize, raw_size)
    };

    if total_size < header_len {
        return None;
    }
    let end = pos.saturating_add(total_size).min(buf.len());
    if pos + header_len > end {
        return None;
    }
    Some((box_type, &buf[pos + header_len..end], end))
}

fn merge_exif(dst: &mut ExifMetadata, src: ExifMetadata) {
    if src.shutter_speed.is_some() {
        dst.shutter_speed = src.shutter_speed;
    }
    if src.aperture.is_some() {
        dst.aperture = src.aperture;
    }
    if src.iso.is_some() {
        dst.iso = src.iso;
    }
    if src.focal_length.is_some() {
        dst.focal_length = src.focal_length;
    }
    if src.lens_model.is_some() {
        dst.lens_model = src.lens_model;
    }
    if dst.camera_model.is_none() && src.camera_model.is_some() {
        dst.camera_model = src.camera_model;
    }
    if src.captured_at.is_some() {
        dst.captured_at = src.captured_at;
    }
    if dst.orientation.is_none() && src.orientation.is_some() {
        dst.orientation = src.orientation;
    }
    if let (Some(sw), Some(sh)) = (src.width, src.height) {
        let cur_area = dst
            .width
            .zip(dst.height)
            .map(|(w, h)| w as u64 * h as u64)
            .unwrap_or(0);
        if (sw as u64 * sh as u64) > cur_area {
            dst.width = Some(sw);
            dst.height = Some(sh);
        }
    }
}

fn parse_cr3_exif(data: &[u8]) -> ExifMetadata {
    let mut meta = ExifMetadata::default();
    let mut top_pos = 0usize;

    while let Some((box_type, payload, next_pos)) = next_bmff_box(data, top_pos) {
        if &box_type == b"moov" {
            let mut moov_pos = 0usize;
            while let Some((child_type, child_payload, next_child)) =
                next_bmff_box(payload, moov_pos)
            {
                if &child_type == b"uuid"
                    && child_payload.len() > 16
                    && child_payload[0..16] == CANON_CR3_EXIF_UUID
                {
                    let inner = &child_payload[16..];
                    let mut cmt_pos = 0usize;
                    while let Some((cmt_type, cmt_payload, next_cmt)) =
                        next_bmff_box(inner, cmt_pos)
                    {
                        if (&cmt_type == b"CMT1" || &cmt_type == b"CMT2")
                            && is_tiff_header(cmt_payload)
                        {
                            let parsed = parse_tiff_exif(cmt_payload);
                            merge_exif(&mut meta, parsed);
                        }
                        if next_cmt <= cmt_pos {
                            break;
                        }
                        cmt_pos = next_cmt;
                    }
                }
                if next_child <= moov_pos {
                    break;
                }
                moov_pos = next_child;
            }
            break;
        }
        if next_pos <= top_pos {
            break;
        }
        top_pos = next_pos;
    }

    meta
}

fn is_tiff_header(data: &[u8]) -> bool {
    if data.len() < 8 {
        return false;
    }
    (data[0] == b'I' && data[1] == b'I' && data[2] == 0x2A && data[3] == 0x00)
        || (data[0] == b'M' && data[1] == b'M' && data[2] == 0x00 && data[3] == 0x2A)
}

fn parse_jpeg_exif(data: &[u8]) -> ExifMetadata {
    let mut meta = ExifMetadata::default();
    let mut sof_dims: Option<(u32, u32)> = None;
    let mut pos = 2usize;

    while pos + 4 <= data.len() {
        // Skip fill bytes (0xFF)
        if data[pos] != 0xFF {
            break;
        }
        while pos < data.len() && data[pos] == 0xFF {
            pos += 1;
        }
        if pos >= data.len() {
            break;
        }
        let marker = data[pos];
        pos += 1;

        // Start of Scan or End of Image: stop scanning metadata segments
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        // Standalone markers without length
        if matches!(marker, 0x01 | 0xD0..=0xD8) {
            continue;
        }

        if pos + 2 > data.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > data.len() {
            break;
        }
        let seg_data = &data[pos + 2..pos + seg_len];

        // APP1 EXIF segment
        if marker == 0xE1 && seg_data.len() > 6 && &seg_data[0..6] == b"Exif\0\0" {
            meta = parse_tiff_exif(&seg_data[6..]);
        }

        // SOF0 / SOF1 / SOF2 for authoritative JPEG pixel dimensions
        if matches!(marker, 0xC0..=0xC3) && seg_data.len() >= 5 && sof_dims.is_none() {
            let h = u16::from_be_bytes([seg_data[1], seg_data[2]]) as u32;
            let w = u16::from_be_bytes([seg_data[3], seg_data[4]]) as u32;
            if w > 0 && h > 0 {
                sof_dims = Some((w, h));
            }
        }

        pos += seg_len;
    }

    if let Some((w, h)) = sof_dims {
        if meta.width.is_none() || meta.height.is_none() {
            meta.width = Some(w);
            meta.height = Some(h);
        }
    }

    meta
}

fn parse_tiff_exif(tiff: &[u8]) -> ExifMetadata {
    let mut meta = ExifMetadata::default();
    if tiff.len() < 8 {
        return meta;
    }

    let endian = if tiff[0] == b'I' && tiff[1] == b'I' && tiff[2] == 0x2A && tiff[3] == 0x00 {
        Endian::Little
    } else if tiff[0] == b'M' && tiff[1] == b'M' && tiff[2] == 0x00 && tiff[3] == 0x2A {
        Endian::Big
    } else {
        return meta;
    };

    let ifd0_offset = read_u32(tiff, 4, endian).unwrap_or(0) as usize;
    if ifd0_offset == 0 || ifd0_offset >= tiff.len() {
        return meta;
    }

    let mut exif_ifd_offset: Option<usize> = None;
    let mut sub_ifd_offsets: Vec<usize> = Vec::new();
    let mut best_dims: Option<(u32, u32)> = None;

    parse_ifd(
        tiff,
        ifd0_offset,
        endian,
        &mut meta,
        &mut exif_ifd_offset,
        &mut sub_ifd_offsets,
        &mut best_dims,
    );

    if let Some(exif_off) = exif_ifd_offset {
        let mut ignored_exif = None;
        let mut ignored_sub = Vec::new();
        parse_ifd(
            tiff,
            exif_off,
            endian,
            &mut meta,
            &mut ignored_exif,
            &mut ignored_sub,
            &mut best_dims,
        );
    }

    // Nikon NEF stores full-resolution sensor dimensions inside SubIFDs (IFD0 often has thumbnail size).
    for sub_off in sub_ifd_offsets.into_iter().take(4) {
        let mut ignored_exif = None;
        let mut ignored_sub = Vec::new();
        let mut sub_dims: Option<(u32, u32)> = None;
        let mut sub_meta = ExifMetadata::default();
        parse_ifd(
            tiff,
            sub_off,
            endian,
            &mut sub_meta,
            &mut ignored_exif,
            &mut ignored_sub,
            &mut sub_dims,
        );
        if let Some((w, h)) = sub_dims {
            let is_larger = best_dims.is_none_or(|(bw, bh)| (w as u64 * h as u64) > (bw as u64 * bh as u64));
            if is_larger {
                best_dims = Some((w, h));
            }
        }
    }

    if let Some((w, h)) = best_dims {
        let current_area = meta
            .width
            .zip(meta.height)
            .map(|(cw, ch)| cw as u64 * ch as u64)
            .unwrap_or(0);
        if (w as u64 * h as u64) > current_area {
            meta.width = Some(w);
            meta.height = Some(h);
        }
    }

    meta
}

fn parse_ifd(
    tiff: &[u8],
    offset: usize,
    endian: Endian,
    meta: &mut ExifMetadata,
    exif_ifd_offset: &mut Option<usize>,
    sub_ifd_offsets: &mut Vec<usize>,
    ifd_dims: &mut Option<(u32, u32)>,
) {
    let Some(entry_count) = read_u16(tiff, offset, endian) else {
        return;
    };
    let count = (entry_count as usize).min(256);
    let mut local_width: Option<u32> = None;
    let mut local_height: Option<u32> = None;

    for i in 0..count {
        let entry_pos = offset + 2 + i * 12;
        if entry_pos + 12 > tiff.len() {
            break;
        }
        let tag = read_u16(tiff, entry_pos, endian).unwrap_or(0);
        let field_type = read_u16(tiff, entry_pos + 2, endian).unwrap_or(0);
        let value_count = read_u32(tiff, entry_pos + 4, endian).unwrap_or(0) as usize;
        let value_or_offset = &tiff[entry_pos + 8..entry_pos + 12];

        match tag {
            TAG_EXIF_IFD_POINTER => {
                if let Some(off) = read_scalar_u32(field_type, value_or_offset, endian) {
                    *exif_ifd_offset = Some(off as usize);
                }
            }
            TAG_SUB_IFDS => {
                for off in read_u32_list(tiff, field_type, value_count, value_or_offset, endian) {
                    if off > 0 && (off as usize) < tiff.len() {
                        sub_ifd_offsets.push(off as usize);
                    }
                }
            }
            TAG_IMAGE_WIDTH => {
                local_width = read_scalar_u32(field_type, value_or_offset, endian).filter(|&v| v > 0);
            }
            TAG_IMAGE_LENGTH => {
                local_height = read_scalar_u32(field_type, value_or_offset, endian).filter(|&v| v > 0);
            }
            TAG_PIXEL_X_DIMENSION => {
                if let Some(w) = read_scalar_u32(field_type, value_or_offset, endian).filter(|&v| v > 0) {
                    meta.width = Some(w);
                }
            }
            TAG_PIXEL_Y_DIMENSION => {
                if let Some(h) = read_scalar_u32(field_type, value_or_offset, endian).filter(|&v| v > 0) {
                    meta.height = Some(h);
                }
            }
            TAG_MODEL => {
                if meta.camera_model.is_none() {
                    meta.camera_model = read_ascii(tiff, field_type, value_count, value_or_offset, endian);
                }
            }
            TAG_ORIENTATION => {
                if meta.orientation.is_none() {
                    meta.orientation = read_scalar_u32(field_type, value_or_offset, endian)
                        .filter(|&v| (1..=8).contains(&v))
                        .map(|v| v as u16);
                }
            }
            TAG_DATETIME => {
                if meta.captured_at.is_none() {
                    meta.captured_at = read_ascii(tiff, field_type, value_count, value_or_offset, endian)
                        .map(|s| normalize_exif_datetime(&s));
                }
            }
            TAG_DATETIME_ORIGINAL => {
                if let Some(s) = read_ascii(tiff, field_type, value_count, value_or_offset, endian) {
                    meta.captured_at = Some(normalize_exif_datetime(&s));
                }
            }
            TAG_EXPOSURE_TIME => {
                if let Some((num, den)) = read_rational(tiff, field_type, value_or_offset, endian) {
                    meta.shutter_speed = format_shutter_speed(num, den);
                }
            }
            TAG_F_NUMBER => {
                if let Some((num, den)) = read_rational(tiff, field_type, value_or_offset, endian) {
                    meta.aperture = format_aperture(num, den);
                }
            }
            TAG_ISO_SPEED_RATINGS => {
                if let Some(iso) = read_scalar_u32(field_type, value_or_offset, endian).filter(|&v| v > 0) {
                    meta.iso = Some(format!("ISO {}", iso));
                }
            }
            TAG_FOCAL_LENGTH => {
                if let Some((num, den)) = read_rational(tiff, field_type, value_or_offset, endian) {
                    meta.focal_length = format_focal_length(num, den);
                }
            }
            TAG_LENS_MODEL => {
                if meta.lens_model.is_none() {
                    meta.lens_model = read_ascii(tiff, field_type, value_count, value_or_offset, endian);
                }
            }
            TAG_MAKER_NOTE
                if meta.lens_model.is_none()
                    && (field_type == TYPE_UNDEFINED || field_type == TYPE_ASCII) =>
            {
                if let Some(off) = read_u32(value_or_offset, 0, endian).map(|v| v as usize) {
                    let end = off.saturating_add(value_count).min(tiff.len());
                    if off < end {
                        meta.lens_model = parse_nikon_makernote_lens(&tiff[off..end]);
                    }
                }
            }
            _ => {}
        }
    }

    if let (Some(w), Some(h)) = (local_width, local_height) {
        let is_larger = ifd_dims.is_none_or(|(bw, bh)| (w as u64 * h as u64) > (bw as u64 * bh as u64));
        if is_larger {
            *ifd_dims = Some((w, h));
        }
    }
}

fn read_u16(data: &[u8], pos: usize, endian: Endian) -> Option<u16> {
    if pos + 2 > data.len() {
        return None;
    }
    Some(match endian {
        Endian::Little => u16::from_le_bytes([data[pos], data[pos + 1]]),
        Endian::Big => u16::from_be_bytes([data[pos], data[pos + 1]]),
    })
}

fn read_u32(data: &[u8], pos: usize, endian: Endian) -> Option<u32> {
    if pos + 4 > data.len() {
        return None;
    }
    Some(match endian {
        Endian::Little => u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]),
        Endian::Big => u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]),
    })
}

fn read_scalar_u32(field_type: u16, value_or_offset: &[u8], endian: Endian) -> Option<u32> {
    match field_type {
        TYPE_SHORT => read_u16(value_or_offset, 0, endian).map(|v| v as u32),
        TYPE_LONG => read_u32(value_or_offset, 0, endian),
        _ => None,
    }
}

fn read_u32_list(
    tiff: &[u8],
    field_type: u16,
    value_count: usize,
    value_or_offset: &[u8],
    endian: Endian,
) -> Vec<u32> {
    if field_type != TYPE_LONG || value_count == 0 {
        return Vec::new();
    }
    if value_count == 1 {
        return read_u32(value_or_offset, 0, endian).into_iter().collect();
    }
    let Some(off) = read_u32(value_or_offset, 0, endian) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let count = value_count.min(16);
    for i in 0..count {
        if let Some(v) = read_u32(tiff, off as usize + i * 4, endian) {
            out.push(v);
        }
    }
    out
}

fn read_rational(
    tiff: &[u8],
    field_type: u16,
    value_or_offset: &[u8],
    endian: Endian,
) -> Option<(u32, u32)> {
    if field_type != TYPE_RATIONAL {
        return None;
    }
    let off = read_u32(value_or_offset, 0, endian)? as usize;
    let num = read_u32(tiff, off, endian)?;
    let den = read_u32(tiff, off + 4, endian)?;
    if den == 0 {
        return None;
    }
    Some((num, den))
}

fn read_ascii(
    tiff: &[u8],
    field_type: u16,
    value_count: usize,
    value_or_offset: &[u8],
    endian: Endian,
) -> Option<String> {
    if field_type != TYPE_ASCII || value_count == 0 || value_count > 256 {
        return None;
    }
    let slice = if value_count <= 4 {
        &value_or_offset[..value_count]
    } else {
        let off = read_u32(value_or_offset, 0, endian)? as usize;
        if off + value_count > tiff.len() {
            return None;
        }
        &tiff[off..off + value_count]
    };

    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    let s = String::from_utf8_lossy(&slice[..end]).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn normalize_exif_datetime(raw: &str) -> String {
    // Standard EXIF DateTime format: "YYYY:MM:DD HH:MM:SS" -> "YYYY-MM-DD HH:MM:SS"
    let trimmed = raw.trim();
    if trimmed.len() >= 19
        && trimmed.as_bytes()[4] == b':'
        && trimmed.as_bytes()[7] == b':'
    {
        format!(
            "{}-{}-{} {}",
            &trimmed[0..4],
            &trimmed[5..7],
            &trimmed[8..10],
            &trimmed[11..19]
        )
    } else {
        trimmed.to_string()
    }
}

pub fn format_shutter_speed(num: u32, den: u32) -> Option<String> {
    if num == 0 || den == 0 {
        return None;
    }
    let secs = num as f64 / den as f64;
    if secs >= 1.0 {
        if (secs - secs.round()).abs() < 0.05 {
            Some(format!("{}s", secs.round() as u32))
        } else {
            Some(format!("{:.1}s", secs))
        }
    } else {
        let inv = (den as f64 / num as f64).round() as u32;
        if inv >= 2 {
            Some(format!("1/{}s", inv))
        } else {
            Some(format!("{:.1}s", secs))
        }
    }
}

pub fn format_aperture(num: u32, den: u32) -> Option<String> {
    if num == 0 || den == 0 {
        return None;
    }
    let f = num as f64 / den as f64;
    if (f - f.round()).abs() < 0.05 && f >= 8.0 {
        Some(format!("f/{}", f.round() as u32))
    } else {
        Some(format!("f/{:.1}", f))
    }
}

/// Parse Nikon Type 3 MakerNote (`"Nikon\0" + 4-byte version + embedded TIFF`)
/// and extract tag `0x0084` (`Lens`: 4 rationals `[min_fl, max_fl, min_ap, max_ap]`).
fn parse_nikon_makernote_lens(mn: &[u8]) -> Option<String> {
    if mn.len() < 20 || &mn[0..6] != b"Nikon\0" {
        return None;
    }
    let nested = &mn[10..];
    if nested.len() < 10 {
        return None;
    }
    let endian = if nested[0] == b'I' && nested[1] == b'I' && nested[2] == 0x2A && nested[3] == 0x00 {
        Endian::Little
    } else if nested[0] == b'M' && nested[1] == b'M' && nested[2] == 0x00 && nested[3] == 0x2A {
        Endian::Big
    } else {
        return None;
    };

    let ifd_off = read_u32(nested, 4, endian)? as usize;
    let entry_count = read_u16(nested, ifd_off, endian)? as usize;
    let count = entry_count.min(256);

    for i in 0..count {
        let pos = ifd_off + 2 + i * 12;
        if pos + 12 > nested.len() {
            break;
        }
        let tag = read_u16(nested, pos, endian)?;
        if tag != TAG_NIKON_LENS {
            continue;
        }
        let field_type = read_u16(nested, pos + 2, endian)?;
        let value_count = read_u32(nested, pos + 4, endian)? as usize;
        if field_type != TYPE_RATIONAL || value_count < 4 {
            return None;
        }
        let val_off = read_u32(nested, pos + 8, endian)? as usize;
        if val_off + 32 > nested.len() {
            return None;
        }
        let r0 = read_rational_at(nested, val_off, endian)?;
        let r1 = read_rational_at(nested, val_off + 8, endian)?;
        let r2 = read_rational_at(nested, val_off + 16, endian)?;
        let r3 = read_rational_at(nested, val_off + 24, endian)?;
        return format_nikon_lens_spec(r0, r1, r2, r3);
    }
    None
}

fn read_rational_at(data: &[u8], off: usize, endian: Endian) -> Option<f64> {
    let num = read_u32(data, off, endian)?;
    let den = read_u32(data, off + 4, endian)?;
    if den == 0 {
        return None;
    }
    Some(num as f64 / den as f64)
}

fn format_nikon_lens_spec(min_fl: f64, max_fl: f64, min_ap: f64, max_ap: f64) -> Option<String> {
    if min_fl <= 0.0 || min_ap <= 0.0 {
        return None;
    }
    let fl_str = if (max_fl - min_fl).abs() < 0.5 || max_fl <= 0.0 {
        format!("{}mm", min_fl.round() as u32)
    } else {
        format!("{}-{}mm", min_fl.round() as u32, max_fl.round() as u32)
    };
    let ap_str = if (max_ap - min_ap).abs() < 0.05 || max_ap <= 0.0 {
        format!("f/{:.1}", min_ap)
    } else {
        format!("f/{:.1}-{:.1}", min_ap, max_ap)
    };
    Some(format!("{} {}", fl_str, ap_str))
}

/// Inject a minimal EXIF APP1 Orientation segment right after a JPEG's `0xFF 0xD8` SOI marker
/// when a RAW file's outer TIFF specifies rotation (`orientation` in `2..=8`) but its extracted
/// embedded JPEG preview lacks an EXIF Orientation tag.
pub fn ensure_jpeg_orientation(jpeg: &[u8], orientation: Option<u16>) -> Vec<u8> {
    let Some(orient) = orientation.filter(|&o| (2..=8).contains(&o)) else {
        return jpeg.to_vec();
    };
    if jpeg.len() < 4 || jpeg[0] != 0xFF || jpeg[1] != 0xD8 {
        return jpeg.to_vec();
    }
    // If the embedded JPEG already carries an EXIF Orientation tag, keep it untouched.
    if extract_exif_metadata(jpeg).orientation.is_some() {
        return jpeg.to_vec();
    }

    // Build minimal little-endian EXIF APP1 segment containing IFD0 with 1 entry (Orientation).
    let mut app1 = Vec::with_capacity(42);
    app1.extend_from_slice(&[0xFF, 0xE1]);
    // Length = 2 (len) + 6 ("Exif\0\0") + 8 (TIFF hdr) + 2 (count) + 12 (entry) + 4 (next IFD) = 34
    app1.extend_from_slice(&34u16.to_be_bytes());
    app1.extend_from_slice(b"Exif\0\0");
    app1.extend_from_slice(b"II");
    app1.extend_from_slice(&42u16.to_le_bytes());
    app1.extend_from_slice(&8u32.to_le_bytes());
    app1.extend_from_slice(&1u16.to_le_bytes());
    app1.extend_from_slice(&TAG_ORIENTATION.to_le_bytes());
    app1.extend_from_slice(&TYPE_SHORT.to_le_bytes());
    app1.extend_from_slice(&1u32.to_le_bytes());
    app1.extend_from_slice(&orient.to_le_bytes());
    app1.extend_from_slice(&0u16.to_le_bytes());
    app1.extend_from_slice(&0u32.to_le_bytes());

    let mut out = Vec::with_capacity(jpeg.len() + app1.len());
    out.extend_from_slice(&jpeg[..2]); // 0xFF 0xD8
    out.extend_from_slice(&app1);
    out.extend_from_slice(&jpeg[2..]);
    out
}

pub fn format_focal_length(num: u32, den: u32) -> Option<String> {
    if num == 0 || den == 0 {
        return None;
    }
    let mm = num as f64 / den as f64;
    if (mm - mm.round()).abs() < 0.05 {
        Some(format!("{}mm", mm.round() as u32))
    } else {
        Some(format!("{:.1}mm", mm))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_synthetic_tiff_le() -> Vec<u8> {
        let mut buf = Vec::new();
        // TIFF header: little-endian, magic 42, IFD0 at offset 8
        buf.extend_from_slice(b"II");
        buf.extend_from_slice(&42u16.to_le_bytes());
        buf.extend_from_slice(&8u32.to_le_bytes());

        // IFD0 at offset 8: 4 entries (Model, DateTime, ImageWidth, ImageLength, ExifIFD) -> 5 entries
        let ifd0_count: u16 = 5;
        buf.extend_from_slice(&ifd0_count.to_le_bytes());
        // Size of IFD0: 2 + 5*12 + 4 = 66 bytes -> ends at 8 + 66 = 74
        let model_off: u32 = 74;
        let model_bytes = b"NIKON D5000\0"; // 12 bytes -> ends at 86
        let dt_off: u32 = 86;
        let dt_bytes = b"2026:12:25 09:14:22\0"; // 20 bytes -> ends at 106
        let exif_ifd_off: u32 = 106;

        // Entry 1: Model
        buf.extend_from_slice(&TAG_MODEL.to_le_bytes());
        buf.extend_from_slice(&TYPE_ASCII.to_le_bytes());
        buf.extend_from_slice(&(model_bytes.len() as u32).to_le_bytes());
        buf.extend_from_slice(&model_off.to_le_bytes());

        // Entry 2: DateTime
        buf.extend_from_slice(&TAG_DATETIME.to_le_bytes());
        buf.extend_from_slice(&TYPE_ASCII.to_le_bytes());
        buf.extend_from_slice(&(dt_bytes.len() as u32).to_le_bytes());
        buf.extend_from_slice(&dt_off.to_le_bytes());

        // Entry 3: ImageWidth = 4288
        buf.extend_from_slice(&TAG_IMAGE_WIDTH.to_le_bytes());
        buf.extend_from_slice(&TYPE_LONG.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&4288u32.to_le_bytes());

        // Entry 4: ImageLength = 2848
        buf.extend_from_slice(&TAG_IMAGE_LENGTH.to_le_bytes());
        buf.extend_from_slice(&TYPE_LONG.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&2848u32.to_le_bytes());

        // Entry 5: ExifIFDPointer
        buf.extend_from_slice(&TAG_EXIF_IFD_POINTER.to_le_bytes());
        buf.extend_from_slice(&TYPE_LONG.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&exif_ifd_off.to_le_bytes());

        // Next IFD offset = 0
        buf.extend_from_slice(&0u32.to_le_bytes());

        assert_eq!(buf.len(), model_off as usize);
        buf.extend_from_slice(model_bytes);
        assert_eq!(buf.len(), dt_off as usize);
        buf.extend_from_slice(dt_bytes);
        assert_eq!(buf.len(), exif_ifd_off as usize);

        // ExifIFD: 5 entries -> 2 + 5*12 + 4 = 66 bytes -> ends at 172
        let exp_off: u32 = 172;
        let fnum_off: u32 = 180;
        let focal_off: u32 = 188;
        let lens_off: u32 = 196;
        let lens_bytes = b"AF-S DX 35mm f/1.8G\0";

        buf.extend_from_slice(&5u16.to_le_bytes());

        // ExposureTime = 1/250
        buf.extend_from_slice(&TAG_EXPOSURE_TIME.to_le_bytes());
        buf.extend_from_slice(&TYPE_RATIONAL.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&exp_off.to_le_bytes());

        // FNumber = 28/10 (f/2.8)
        buf.extend_from_slice(&TAG_F_NUMBER.to_le_bytes());
        buf.extend_from_slice(&TYPE_RATIONAL.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&fnum_off.to_le_bytes());

        // ISO = 400 (SHORT inline)
        buf.extend_from_slice(&TAG_ISO_SPEED_RATINGS.to_le_bytes());
        buf.extend_from_slice(&TYPE_SHORT.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&400u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());

        // FocalLength = 350/10 (35mm)
        buf.extend_from_slice(&TAG_FOCAL_LENGTH.to_le_bytes());
        buf.extend_from_slice(&TYPE_RATIONAL.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&focal_off.to_le_bytes());

        // LensModel
        buf.extend_from_slice(&TAG_LENS_MODEL.to_le_bytes());
        buf.extend_from_slice(&TYPE_ASCII.to_le_bytes());
        buf.extend_from_slice(&(lens_bytes.len() as u32).to_le_bytes());
        buf.extend_from_slice(&lens_off.to_le_bytes());

        buf.extend_from_slice(&0u32.to_le_bytes());

        assert_eq!(buf.len(), exp_off as usize);
        buf.extend_from_slice(&10u32.to_le_bytes());
        buf.extend_from_slice(&2500u32.to_le_bytes());

        assert_eq!(buf.len(), fnum_off as usize);
        buf.extend_from_slice(&28u32.to_le_bytes());
        buf.extend_from_slice(&10u32.to_le_bytes());

        assert_eq!(buf.len(), focal_off as usize);
        buf.extend_from_slice(&350u32.to_le_bytes());
        buf.extend_from_slice(&10u32.to_le_bytes());

        assert_eq!(buf.len(), lens_off as usize);
        buf.extend_from_slice(lens_bytes);

        buf
    }

    #[test]
    fn parses_tiff_nef_exif_metadata() {
        let tiff = build_synthetic_tiff_le();
        let meta = extract_exif_metadata(&tiff);
        assert_eq!(meta.camera_model.as_deref(), Some("NIKON D5000"));
        assert_eq!(meta.captured_at.as_deref(), Some("2026-12-25 09:14:22"));
        assert_eq!(meta.shutter_speed.as_deref(), Some("1/250s"));
        assert_eq!(meta.aperture.as_deref(), Some("f/2.8"));
        assert_eq!(meta.iso.as_deref(), Some("ISO 400"));
        assert_eq!(meta.focal_length.as_deref(), Some("35mm"));
        assert_eq!(meta.lens_model.as_deref(), Some("AF-S DX 35mm f/1.8G"));
        assert_eq!(meta.width, Some(4288));
        assert_eq!(meta.height, Some(2848));
    }

    #[test]
    fn parses_jpeg_app1_exif_metadata() {
        let tiff = build_synthetic_tiff_le();
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        let seg_len = (2 + 6 + tiff.len()) as u16;
        jpeg.extend_from_slice(&seg_len.to_be_bytes());
        jpeg.extend_from_slice(b"Exif\0\0");
        jpeg.extend_from_slice(&tiff);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);

        let meta = extract_exif_metadata(&jpeg);
        assert_eq!(meta.shutter_speed.as_deref(), Some("1/250s"));
        assert_eq!(meta.aperture.as_deref(), Some("f/2.8"));
        assert_eq!(meta.iso.as_deref(), Some("ISO 400"));
        assert_eq!(meta.focal_length.as_deref(), Some("35mm"));
        assert_eq!(meta.width, Some(4288));
        assert_eq!(meta.height, Some(2848));
    }

    #[test]
    fn parses_nikon_makernote_lens_and_injects_orientation() {
        // Build a minimal Nikon Type 3 MakerNote with tag 0x0084 (18-55mm f/3.5-5.6)
        let mut mn = Vec::new();
        mn.extend_from_slice(b"Nikon\0\x02\x10\x00\x00");
        // Nested TIFF header (LE), IFD at offset 8
        mn.extend_from_slice(b"II");
        mn.extend_from_slice(&42u16.to_le_bytes());
        mn.extend_from_slice(&8u32.to_le_bytes());
        // IFD: 1 entry -> 2 + 12 + 4 = 18 bytes -> values start at 8 + 18 = 26
        mn.extend_from_slice(&1u16.to_le_bytes());
        mn.extend_from_slice(&TAG_NIKON_LENS.to_le_bytes());
        mn.extend_from_slice(&TYPE_RATIONAL.to_le_bytes());
        mn.extend_from_slice(&4u32.to_le_bytes());
        mn.extend_from_slice(&26u32.to_le_bytes());
        mn.extend_from_slice(&0u32.to_le_bytes());
        // 4 rationals: 180/10, 550/10, 35/10, 56/10
        for (n, d) in [(180u32, 10u32), (550, 10), (35, 10), (56, 10)] {
            mn.extend_from_slice(&n.to_le_bytes());
            mn.extend_from_slice(&d.to_le_bytes());
        }
        assert_eq!(
            parse_nikon_makernote_lens(&mn).as_deref(),
            Some("18-55mm f/3.5-5.6")
        );

        // Verify orientation injection on a bare JPEG without EXIF
        let bare_jpg = vec![0xFF, 0xD8, 0xFF, 0xD9];
        let oriented = ensure_jpeg_orientation(&bare_jpg, Some(6));
        assert_eq!(extract_exif_metadata(&oriented).orientation, Some(6));
    }

    fn make_bmff_box(box_type: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let total = (8 + payload.len()) as u32;
        let mut out = Vec::with_capacity(total as usize);
        out.extend_from_slice(&total.to_be_bytes());
        out.extend_from_slice(box_type);
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn parses_canon_cr3_bmff_cmt1_cmt2_and_fujifilm_raf_exif() {
        let tiff = build_synthetic_tiff_le();

        // 1. Canon CR3 ISO-BMFF container: ftyp("crx ") + moov -> uuid(CANON_CR3_EXIF_UUID) -> CMT1
        let ftyp = make_bmff_box(b"ftyp", b"crx \0\0\0\x01crx isom");
        let cmt1 = make_bmff_box(b"CMT1", &tiff);
        let mut uuid_payload = CANON_CR3_EXIF_UUID.to_vec();
        uuid_payload.extend_from_slice(&cmt1);
        let uuid_box = make_bmff_box(b"uuid", &uuid_payload);
        let moov = make_bmff_box(b"moov", &uuid_box);

        let mut cr3 = Vec::new();
        cr3.extend_from_slice(&ftyp);
        cr3.extend_from_slice(&moov);

        let cr3_meta = extract_exif_metadata(&cr3);
        assert_eq!(cr3_meta.shutter_speed.as_deref(), Some("1/250s"));
        assert_eq!(cr3_meta.aperture.as_deref(), Some("f/2.8"));
        assert_eq!(cr3_meta.iso.as_deref(), Some("ISO 400"));
        assert_eq!(cr3_meta.focal_length.as_deref(), Some("35mm"));
        assert_eq!(cr3_meta.width, Some(4288));
        assert_eq!(cr3_meta.height, Some(2848));

        // 2. Fujifilm RAF container: 160-byte header with embedded JPEG offset at 0x54 (84)
        let mut embedded_jpg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        let seg_len = (2 + 6 + tiff.len()) as u16;
        embedded_jpg.extend_from_slice(&seg_len.to_be_bytes());
        embedded_jpg.extend_from_slice(b"Exif\0\0");
        embedded_jpg.extend_from_slice(&tiff);
        embedded_jpg.extend_from_slice(&[0xFF, 0xD9]);

        let mut raf = vec![0u8; 160];
        raf[0..16].copy_from_slice(b"FUJIFILMCCD-RAW ");
        raf[84..88].copy_from_slice(&160u32.to_be_bytes());
        raf[88..92].copy_from_slice(&(embedded_jpg.len() as u32).to_be_bytes());
        raf.extend_from_slice(&embedded_jpg);

        let raf_meta = extract_exif_metadata(&raf);
        assert_eq!(raf_meta.shutter_speed.as_deref(), Some("1/250s"));
        assert_eq!(raf_meta.aperture.as_deref(), Some("f/2.8"));
        assert_eq!(raf_meta.iso.as_deref(), Some("ISO 400"));
    }
}
