use anyhow::{anyhow, Result};
use image::DynamicImage;
use std::path::Path;

use super::archive::{decode_embedded_image, read_prefix};
use super::save_thumb;

/// Little- and big-endian TIFF signatures; an EPS preview is a baseline TIFF.
const TIFF_LITTLE_ENDIAN: [u8; 4] = [b'I', b'I', 0x2A, 0x00];
const TIFF_BIG_ENDIAN: [u8; 4] = [b'M', b'M', 0x00, 0x2A];

/// EPS previews sit in front of the PostScript program, so a bounded prefix
/// covers the DOS EPS binary header and the whole preview section.
const EPS_SCAN_BYTES: u64 = 8 * 1024 * 1024;

/// Upper bound on TIFF candidates decoded, so a stray signature in the
/// PostScript text cannot turn into a long decode chain.
const MAX_CANDIDATES: usize = 8;

/// Extract the embedded preview of an EPS file and write a resized thumbnail.
///
/// PC EPS files start with a 30-byte binary header whose TIFF preview follows
/// the PostScript section; Apple's EPSI variant inlines the TIFF. Both are found
/// by their signature. A miss returns `Err`, so the caller completes without a
/// thumbnail rather than stalling.
pub(crate) fn extract_eps_thumb(source: &Path, output: &Path) -> Result<()> {
    let head = read_prefix(source, EPS_SCAN_BYTES)?;

    let img = tiff_preview(&head)
        .or_else(|| decode_embedded_image(&head))
        .ok_or_else(|| anyhow!("No embedded preview image found in EPS file"))?;

    save_thumb(&img, output)
}

/// Decode the first baseline TIFF in the buffer.
fn tiff_preview(bytes: &[u8]) -> Option<DynamicImage> {
    tiff_offsets(bytes)
        .take(MAX_CANDIDATES)
        .find_map(|offset| image::load_from_memory(&bytes[offset..]).ok())
}

/// Offsets of both TIFF byte-order signatures, in file order.
fn tiff_offsets(bytes: &[u8]) -> impl Iterator<Item = usize> + '_ {
    bytes
        .windows(4)
        .enumerate()
        .filter(|(_, window)| {
            window.starts_with(&TIFF_LITTLE_ENDIAN) || window.starts_with(&TIFF_BIG_ENDIAN)
        })
        .map(|(offset, _)| offset)
}

#[cfg(test)]
mod tests {
    use super::extract_eps_thumb;
    use std::io::{Cursor, Write};
    use std::path::{Path, PathBuf};

    /// A fresh, empty temp directory for one test.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("polystash_eps_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A solid-colour TIFF encoded by the `image` crate.
    fn tiff(color: [u8; 3]) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(4, 4, image::Rgb(color));
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut bytes, image::ImageFormat::Tiff)
            .unwrap();
        bytes.into_inner()
    }

    /// Centre pixel of the written thumbnail.
    fn pixel(path: &Path) -> image::Rgba<u8> {
        let img = image::open(path).unwrap().to_rgba8();
        img.get_pixel(img.width() / 2, img.height() / 2).to_owned()
    }

    /// An EPS banner followed by a binary TIFF preview section decodes.
    #[test]
    fn decodes_tiff_preview_section() {
        let dir = temp_dir("tiff");
        let source = dir.join("art.eps");
        let output = dir.join("thumb.png");
        let mut file = Vec::new();
        file.extend_from_slice(b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 64 64\n");
        file.extend_from_slice(&[0xC5, 0xD0, 0xD3, 0xC6, 0, 0, 0, 0]);
        file.extend_from_slice(&tiff([0, 0, 255]));
        std::fs::write(&source, file).unwrap();

        extract_eps_thumb(&source, &output).unwrap();
        assert_eq!(pixel(&output), image::Rgba([0, 0, 255, 0xFF]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A PostScript program with no preview returns an error.
    #[test]
    fn text_only_eps_is_an_error() {
        let dir = temp_dir("missing");
        let source = dir.join("plain.eps");
        let output = dir.join("thumb.png");
        let mut file = std::fs::File::create(&source).unwrap();
        file.write_all(b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 64 64\nshowpage\n").unwrap();

        assert!(extract_eps_thumb(&source, &output).is_err());
        assert!(!output.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
