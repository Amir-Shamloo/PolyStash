use anyhow::{anyhow, Result};
use image::DynamicImage;
use std::io::Read;
use std::path::Path;

use super::archive::decode_embedded_image;
use super::save_thumb;

/// The classic `BITMAPINFOHEADER`, tried before any other variant.
const CLASSIC_HEADER: u32 = 40;

/// DIB header sizes this decoder accepts: OS/2 core, the classic info header,
/// and the V4/V5 extensions Rhino and OLE containers may emit.
const DIB_HEADER_SIZES: [u32; 4] = [12, CLASSIC_HEADER, 108, 124];

/// Upper bound on either dimension of an embedded preview, in pixels.
const MAX_DIMENSION: u32 = 20_000;

/// Header-derived layout needed to turn a bare DIB into a BMP file.
struct DibLayout {
    header_size: u32,
    width: u32,
    height: i32,
    bit_count: u16,
    compression: u32,
}

impl DibLayout {
    /// Parse a DIB header, accepting the core, info, and V4/V5 layouts.
    fn parse(dib: &[u8]) -> Option<Self> {
        let header_size = read_u32(dib, 0)?;
        if !DIB_HEADER_SIZES.contains(&header_size) || dib.len() < header_size as usize {
            return None;
        }

        if header_size == 12 {
            let width = u32::from(read_u16(dib, 4)?);
            let height = i32::from(read_u16(dib, 6)?);
            let bit_count = read_u16(dib, 10)?;
            return Some(Self {
                header_size,
                width,
                height,
                bit_count,
                compression: 0,
            });
        }

        let width = i32::from_le_bytes(dib.get(4..8)?.try_into().ok()?);
        let height = i32::from_le_bytes(dib.get(8..12)?.try_into().ok()?);
        let bit_count = read_u16(dib, 14)?;
        let compression = read_u32(dib, 16)?;
        let width = u32::try_from(width).ok()?;

        Some(Self {
            header_size,
            width,
            height,
            bit_count,
            compression,
        })
    }

    /// Bytes between the BMP file header and the pixel data.
    fn pixel_offset(&self) -> u64 {
        let palette_entries = if self.bit_count <= 8 {
            1u64 << self.bit_count
        } else {
            0
        };
        let palette_entry_size = if self.header_size == 12 { 3 } else { 4 };
        // BITMAPINFOHEADER bitfields store their colour masks after the header;
        // V4/V5 keep them inside it, and core headers have none.
        let masks = match (self.header_size, self.compression) {
            (CLASSIC_HEADER, 3) => 12, // BI_BITFIELDS
            (CLASSIC_HEADER, 6) => 16, // BI_ALPHABITFIELDS
            _ => 0,
        };

        14 + u64::from(self.header_size) + masks + palette_entries * palette_entry_size
    }

    /// Bytes of row-padded pixel data.
    fn pixel_bytes(&self) -> u64 {
        let row = (u64::from(self.width) * u64::from(self.bit_count)).div_ceil(32) * 4;
        row * u64::from(self.height.unsigned_abs())
    }
}

pub(crate) fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let raw: [u8; 2] = bytes.get(offset..offset + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(raw))
}

pub(crate) fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let raw: [u8; 4] = bytes.get(offset..offset + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(raw))
}

/// Sane embedded-DIB dimensions (biHeight may be negative for top-down DIBs).
fn plausible_layout(layout: DibLayout) -> bool {
    (1..=MAX_DIMENSION).contains(&layout.width)
        && layout.height != 0
        && layout.height.unsigned_abs() <= MAX_DIMENSION
        && supported_bit_count(&layout)
}

/// Bit depths the `image` crate can decode for the given header variant.
fn supported_bit_count(layout: &DibLayout) -> bool {
    if layout.header_size == 12 {
        matches!(layout.bit_count, 1 | 4 | 8 | 24)
    } else {
        matches!(layout.bit_count, 1 | 2 | 4 | 8 | 16 | 24 | 32)
    }
}

/// True when the four bytes at `index` are a supported DIB header size.
fn is_dib_header(bytes: &[u8], index: usize) -> bool {
    read_u32(bytes, index).is_some_and(|size| DIB_HEADER_SIZES.contains(&size))
}

/// Wrap a raw DIB (no file header) into a full BMP so the `image` crate can
/// decode it. Palette and colour-mask sizes depend on the header variant.
pub(crate) fn dib_to_bmp(dib: &[u8]) -> Result<Vec<u8>> {
    let layout = DibLayout::parse(dib).ok_or_else(|| anyhow!("Unsupported DIB header"))?;
    let offset = layout.pixel_offset();
    // Copy only the header, palette, and pixel rows the layout describes, so a
    // DIB found in the middle of a large file does not drag the rest along.
    let dib_bytes = offset.saturating_sub(14) + layout.pixel_bytes();
    let needed = usize::try_from(dib_bytes).unwrap_or(dib.len()).min(dib.len());
    write_bmp(&[&dib[..needed]], offset)
}

/// Wrap an already-split DIB header, palette, and pixel bytes into a BMP file.
/// Compressed 3dm previews deliver the three parts separately, so the palette
/// size is known instead of being inferred from the header.
pub(crate) fn dib_parts_to_bmp(header: &[u8], palette: &[u8], pixels: &[u8]) -> Result<Vec<u8>> {
    let offset = 14 + header.len() + palette.len();
    write_bmp(&[header, palette, pixels], offset as u64)
}

/// Assemble a BMP file from the DIB parts, given the absolute pixel-data offset.
fn write_bmp(parts: &[&[u8]], offset: u64) -> Result<Vec<u8>> {
    let file_size = 14usize
        .checked_add(parts.iter().map(|part| part.len()).sum())
        .ok_or_else(|| anyhow!("DIB too large"))?;
    let bf_size = u32::try_from(file_size).map_err(|_| anyhow!("DIB too large"))?;
    let bf_off_bits = u32::try_from(offset).map_err(|_| anyhow!("DIB too large"))?;

    let mut bmp = Vec::with_capacity(file_size);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&bf_size.to_le_bytes());
    bmp.extend_from_slice(&[0u8; 4]); // reserved
    bmp.extend_from_slice(&bf_off_bits.to_le_bytes());
    for part in parts {
        bmp.extend_from_slice(part);
    }
    Ok(bmp)
}

/// Every plausible DIB header offset, classic `BITMAPINFOHEADER` matches first
/// so a stray core-header match cannot shadow the layout older files used.
pub(crate) fn dib_offsets(bytes: &[u8]) -> impl Iterator<Item = usize> + '_ {
    let is_classic = |index: usize| read_u32(bytes, index) == Some(CLASSIC_HEADER);
    let classic = dib_candidates(bytes).filter(move |&index| is_classic(index));
    let others = dib_candidates(bytes).filter(move |&index| !is_classic(index));
    classic.chain(others)
}

fn dib_candidates(bytes: &[u8]) -> impl Iterator<Item = usize> + '_ {
    (0..bytes.len()).filter(move |&index| {
        is_dib_header(bytes, index)
            && DibLayout::parse(&bytes[index..]).is_some_and(plausible_layout)
    })
}

/// Locate a supported DIB header with sane dimensions inside a byte buffer.
/// Used to find embedded DIB thumbnails in OLE summary streams and 3dm files.
pub(crate) fn find_dib(bytes: &[u8]) -> Option<usize> {
    dib_offsets(bytes).next()
}

/// Extract the embedded OLE thumbnail from a compound file and write a resized
/// thumbnail.
///
/// Revit keeps a PNG in `RevitPreview4.0`, 3ds Max keeps a DIB in
/// `\x05SummaryInformation`, and most other CAD tools name their preview stream
/// `PreviewImage`, `Preview`, `Thumbnail`, or `Thumbnails`. Streams are tried in
/// that order, then every remaining stream in walk order until one decodes.
pub(crate) fn extract_ole_thumb(source: &Path, output: &Path) -> Result<()> {
    // OLE files are compound-binary; spurious files fail at open
    let mut cf = cfb::open(source)?;
    let streams = compound_streams(&cf);

    for preferred in PREFERRED_STREAMS {
        let Some((path, _)) = streams
            .iter()
            .find(|(_, name)| name.eq_ignore_ascii_case(preferred))
        else {
            continue;
        };
        if let Some(img) = stream_image(&mut cf, path) {
            return save_thumb(&img, output);
        }
    }

    let others = streams
        .iter()
        .filter(|(_, name)| !is_preferred_stream(name))
        .take(MAX_FALLBACK_STREAMS);
    for (path, _) in others {
        if let Some(img) = stream_image(&mut cf, path) {
            return save_thumb(&img, output);
        }
    }

    Err(anyhow!("No embedded thumbnail found in OLE file"))
}

/// Stream names checked before the exhaustive scan, most specific first.
const PREFERRED_STREAMS: [&str; 6] = [
    "RevitPreview4.0",
    "\u{5}SummaryInformation",
    "PreviewImage",
    "Preview",
    "Thumbnail",
    "Thumbnails",
];

/// Upper bound on one stream read. A preview is small, so a larger stream is
/// skipped rather than truncated: its first megabyte is not the preview either.
const MAX_STREAM_BYTES: u64 = 8 * 1024 * 1024;

/// Upper bound on streams inspected by the exhaustive fallback.
const MAX_FALLBACK_STREAMS: usize = 16;

/// Every stream in the compound file as `(path, leaf name)`, in walk order.
fn compound_streams(cf: &cfb::CompoundFile<std::fs::File>) -> Vec<(String, String)> {
    cf.walk()
        .filter(|entry| entry.is_stream())
        .filter_map(|entry| {
            let path = entry.path().to_str()?.to_string();
            Some((path, entry.name().to_string()))
        })
        .collect()
}

/// True for a stream already covered by [`PREFERRED_STREAMS`].
fn is_preferred_stream(name: &str) -> bool {
    PREFERRED_STREAMS
        .iter()
        .any(|preferred| name.eq_ignore_ascii_case(preferred))
}

/// Decode the first embedded image in one stream.
fn stream_image(cf: &mut cfb::CompoundFile<std::fs::File>, path: &str) -> Option<DynamicImage> {
    let size = cf.entry(path).ok()?.len();
    if size == 0 || size > MAX_STREAM_BYTES {
        return None;
    }

    let mut raw = Vec::with_capacity(usize::try_from(size).ok()?);
    cf.open_stream(path).ok()?.read_to_end(&mut raw).ok()?;
    decode_embedded_image(&raw)
}

#[cfg(test)]
mod tests {
    use super::extract_ole_thumb;
    use std::io::{Cursor, Write};
    use std::path::{Path, PathBuf};

    /// A fresh, empty temp directory for one test.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("polystash_ole_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A tiny PNG encoded by the `image` crate.
    fn png_bytes() -> Vec<u8> {
        let img = image::DynamicImage::new_rgba8(2, 2);
        let mut bytes = Cursor::new(Vec::new());
        img.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    /// Write a compound file holding one stream per `(name, payload)` pair.
    fn write_compound(path: &Path, streams: &[(&str, &[u8])]) {
        let mut cf = cfb::create(path).unwrap();
        for (name, payload) in streams {
            cf.create_stream(*name)
                .unwrap()
                .write_all(payload)
                .unwrap();
        }
    }

    /// A stream carrying a preferred preview name is scanned first.
    #[test]
    fn finds_preview_stream_by_name() {
        let dir = temp_dir("named");
        let source = dir.join("part.rvt");
        let output = dir.join("thumb.png");
        write_compound(&source, &[("PreviewImage", &png_bytes())]);

        extract_ole_thumb(&source, &output).unwrap();
        assert!(output.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A preview in an unrecognised stream is still found by the fallback scan.
    #[test]
    fn falls_back_to_any_stream_holding_an_image() {
        let dir = temp_dir("fallback");
        let source = dir.join("part.ipt");
        let output = dir.join("thumb.png");
        write_compound(
            &source,
            &[("Geometry", b"not an image"), ("Payload", &png_bytes())],
        );

        extract_ole_thumb(&source, &output).unwrap();
        assert!(output.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// No decodable stream yields an error, so the job completes without a thumb.
    #[test]
    fn missing_preview_is_an_error() {
        let dir = temp_dir("missing");
        let source = dir.join("part.pln");
        let output = dir.join("thumb.png");
        write_compound(&source, &[("Geometry", b"still not an image")]);

        assert!(extract_ole_thumb(&source, &output).is_err());
        assert!(!output.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
