use anyhow::{anyhow, Result};
use image::{DynamicImage, RgbImage, RgbaImage};
use std::path::Path;

use super::archive::{decode_embedded_image, read_prefix};
use super::save_thumb;

/// IFF previews sit near the front of the file; the header is the only part
/// worth reading, so a very large model never pays for a full load.
const IFF_SCAN_BYTES: u64 = 8 * 1024 * 1024;

/// Container nesting deeper than this is treated as malformed rather than
/// walked, which bounds the recursion on corrupt input.
const MAX_DEPTH: usize = 8;

/// Upper bound on chunks visited, so a corrupt length cannot keep the walk
/// going for the whole buffer.
const MAX_CHUNKS: usize = 4096;

/// FourCC of a preview chunk carrying a raw width/height-prefixed bitmap.
const THMB: [u8; 4] = *b"THMB";

/// FourCC of a legacy icon chunk carrying a complete image file.
const ICON: [u8; 4] = *b"ICON";

/// Extract the first `THMB`/`ICON` preview from an IFF container.
///
/// LightWave, Modo, and their exporters write a `FORM` tree with an even-padded
/// chunk table; the preview is usually a raw bitmap but some tools store a
/// JPEG or PNG in the same chunk. A miss returns `Err` so the caller completes
/// without a thumbnail.
pub(crate) fn extract_iff_thumb(source: &Path, output: &Path) -> Result<()> {
    let head = read_prefix(source, IFF_SCAN_BYTES)?;

    let mut scan = PreviewScan {
        chunks: 0,
        image: None,
    };
    scan.walk(&head, 0);

    let img = scan
        .image
        .ok_or_else(|| anyhow!("No embedded IFF preview found"))?;
    save_thumb(&img, output)
}

/// One IFF chunk: a four-byte id and its data, without the even-padding byte.
struct Chunk<'a> {
    id: [u8; 4],
    data: &'a [u8],
}

impl Chunk<'_> {
    /// `FORM`, `LIST`, and `CAT ` chunk tables start with a four-byte type id.
    fn is_container(&self) -> bool {
        self.id == *b"FORM" || self.id == *b"LIST" || self.id == *b"CAT "
    }
}

/// Depth-first walk that stops at the first decodable preview chunk.
struct PreviewScan {
    chunks: usize,
    image: Option<DynamicImage>,
}

impl PreviewScan {
    /// Walk one chunk table, in file order.
    fn walk(&mut self, bytes: &[u8], depth: usize) {
        let mut offset = 0;
        while self.image.is_none() && self.chunks < MAX_CHUNKS {
            let Some(chunk) = chunk_at(bytes, offset) else {
                return;
            };
            self.chunks += 1;
            self.visit(&chunk, depth);
            offset += 8 + chunk.data.len() + (chunk.data.len() & 1);
        }
    }

    /// Decode a preview chunk or recurse into a container.
    fn visit(&mut self, chunk: &Chunk<'_>, depth: usize) {
        if chunk.id == THMB || chunk.id == ICON {
            self.image = decode_chunk(chunk.data);
        } else if chunk.is_container() && depth < MAX_DEPTH {
            if let Some(children) = chunk.data.get(4..) {
                self.walk(children, depth + 1);
            }
        }
    }
}

/// Read the chunk at `offset`, or `None` when no complete header is present.
///
/// Only a prefix of the file is read, so the outermost `FORM` of a large model
/// usually declares more bytes than are buffered; the data is clamped to the
/// buffer and the walk simply ends there.
fn chunk_at(bytes: &[u8], offset: usize) -> Option<Chunk<'_>> {
    let id: [u8; 4] = bytes.get(offset..offset + 4)?.try_into().ok()?;
    let declared = u32::from_be_bytes(bytes.get(offset + 4..offset + 8)?.try_into().ok()?);
    let start = offset + 8;
    let end = start.saturating_add(declared as usize).min(bytes.len());
    Some(Chunk {
        id,
        data: &bytes[start..end],
    })
}

/// Decode a `THMB`/`ICON` payload: a raw bitmap, an image file, or an embedded
/// PNG/BMP payload.
fn decode_chunk(data: &[u8]) -> Option<DynamicImage> {
    raw_bitmap(data)
        .or_else(|| image::load_from_memory(data).ok())
        .or_else(|| decode_embedded_image(data))
}

/// `THMB` carries big-endian `u16` width and height followed by 8-bit RGBA or
/// RGB triplet pixels.
fn raw_bitmap(data: &[u8]) -> Option<DynamicImage> {
    let width = u32::from(u16::from_be_bytes(data.get(0..2)?.try_into().ok()?));
    let height = u32::from(u16::from_be_bytes(data.get(2..4)?.try_into().ok()?));
    if width == 0 || height == 0 {
        return None;
    }

    let pixels = usize::try_from(u64::from(width) * u64::from(height)).ok()?;
    let body = data.get(4..)?;
    let rgba_len = pixels.checked_mul(4)?;
    let rgb_len = pixels.checked_mul(3)?;

    if body.len() >= rgba_len {
        RgbaImage::from_raw(width, height, body[..rgba_len].to_vec()).map(DynamicImage::ImageRgba8)
    } else if body.len() >= rgb_len {
        RgbImage::from_raw(width, height, body[..rgb_len].to_vec()).map(DynamicImage::ImageRgb8)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::extract_iff_thumb;
    use std::io::{Cursor, Write};
    use std::path::{Path, PathBuf};

    /// A fresh, empty temp directory for one test.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("polystash_iff_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Append one chunk with the header, payload, and even-padding byte.
    fn push_chunk(bytes: &mut Vec<u8>, id: &[u8; 4], payload: &[u8]) {
        bytes.extend_from_slice(id);
        bytes.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        bytes.extend_from_slice(payload);
        if payload.len() % 2 == 1 {
            bytes.push(0);
        }
    }

    /// Wrap `children` in a `FORM` container of the given type.
    fn form(form_type: &[u8; 4], children: &[u8]) -> Vec<u8> {
        let mut payload = form_type.to_vec();
        payload.extend_from_slice(children);
        let mut bytes = Vec::new();
        push_chunk(&mut bytes, b"FORM", &payload);
        bytes
    }

    /// A `THMB` payload: big-endian dimensions then tightly packed pixels.
    fn thmb(width: u16, height: u16, channels: u8) -> Vec<u8> {
        let mut payload = Vec::new();
        payload.extend_from_slice(&width.to_be_bytes());
        payload.extend_from_slice(&height.to_be_bytes());
        let pixel_count = width as usize * height as usize;
        match channels {
            3 => payload.extend(vec![0x40_u8; pixel_count * 3]),
            4 => {
                for _ in 0..pixel_count {
                    payload.extend_from_slice(&[0x40, 0x40, 0x40, 0xFF]);
                }
            }
            _ => payload.extend(vec![0x40_u8; pixel_count * channels as usize]),
        }
        payload
    }

    /// Centre pixel of the written thumbnail, clear of any resampling edge.
    fn pixel(path: &Path) -> image::Rgba<u8> {
        let img = image::open(path).unwrap().to_rgba8();
        img.get_pixel(img.width() / 2, img.height() / 2).to_owned()
    }

    /// Extract a thumbnail from a synthetic IFF file and return its centre pixel.
    fn thumb_pixel(name: &str, form_type: &[u8; 4], children: &[u8]) -> image::Rgba<u8> {
        let dir = temp_dir(name);
        let source = dir.join("scene.lwo");
        let output = dir.join("thumb.png");
        std::fs::write(&source, form(form_type, children)).unwrap();
        extract_iff_thumb(&source, &output).unwrap();

        let pixel = pixel(&output);
        let _ = std::fs::remove_dir_all(&dir);
        pixel
    }

    /// An RGB triplet `THMB` is decoded from a nested container.
    #[test]
    fn decodes_nested_rgb_thumbnail() {
        let mut children = Vec::new();
        push_chunk(&mut children, b"THMB", &thmb(4, 4, 3));
        assert_eq!(
            thumb_pixel("rgb", b"LWOB", &children),
            image::Rgba([0x40, 0x40, 0x40, 0xFF])
        );
    }

    /// An RGBA `THMB` is decoded through a `LIST` inside the `FORM`.
    #[test]
    fn decodes_rgba_thumbnail_inside_a_list() {
        let mut list_payload = b"PREV".to_vec();
        push_chunk(&mut list_payload, b"THMB", &thmb(2, 2, 4));
        let mut children = Vec::new();
        push_chunk(&mut children, b"LIST", &list_payload);
        assert_eq!(
            thumb_pixel("rgba", b"LWO2", &children),
            image::Rgba([0x40, 0x40, 0x40, 0xFF])
        );
    }

    /// An `ICON` chunk holding a PNG file decodes as an image.
    #[test]
    fn decodes_png_icon_chunk() {
        let img = image::RgbImage::from_pixel(2, 2, image::Rgb([0, 0, 255]));
        let mut png = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let mut children = Vec::new();
        push_chunk(&mut children, b"ICON", &png.into_inner());
        assert_eq!(
            thumb_pixel("icon", b"MAYA", &children),
            image::Rgba([0, 0, 255, 0xFF])
        );
    }

    /// A file with no IFF chunks returns an error and writes nothing.
    #[test]
    fn missing_preview_is_an_error() {
        let dir = temp_dir("missing");
        let source = dir.join("plain.ma");
        let output = dir.join("thumb.png");
        let mut file = std::fs::File::create(&source).unwrap();
        file.write_all(b"//Maya ASCII 2024 scene\nrequires maya \"2024\";\n").unwrap();

        assert!(extract_iff_thumb(&source, &output).is_err());
        assert!(!output.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
