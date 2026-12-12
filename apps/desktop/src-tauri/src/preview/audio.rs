//! Embedded artwork and waveform thumbnails for audio files.
//!
//! Audio containers usually do not need a decoder: MP3, M4A, and FLAC can carry
//! cover art in their metadata, and everything else gets a waveform rendered by
//! ffmpeg. Both paths fail soft, so an unreadable file simply yields no
//! thumbnail and the job completes.

use anyhow::{anyhow, Result};
use image::DynamicImage;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::Stdio;

use super::archive::read_prefix;
use super::save_thumb;

/// Audio extensions from the format contract. `.mp2` is deliberately absent:
/// it is an MPEG video container and routes through `preview::video`.
const AUDIO_EXTENSIONS: [&str; 9] = [
    "mp3", "m4a", "flac", "wav", "aiff", "alac", "aac", "wma", "ogg",
];

/// Containers that can carry a cover image.
const ARTWORK_EXTENSIONS: [&str; 3] = ["mp3", "m4a", "flac"];

/// Upper bound on a metadata block or tag read. Artwork is a few hundred
/// kilobytes, so anything larger is either not artwork or not worth decoding.
const MAX_ARTWORK_BYTES: u64 = 32 * 1024 * 1024;

/// Upper bound on ID3 frames walked, so a corrupt tag cannot keep the scan
/// going for the whole buffer.
const MAX_FRAMES: usize = 256;

/// Upper bound on FLAC metadata blocks walked.
const MAX_BLOCKS: usize = 128;

/// FLAC metadata block header: one flag/type byte and a three-byte size.
const FLAC_BLOCK_HEADER: usize = 4;

/// The block type that holds `METADATA_BLOCK_PICTURE`.
const FLAC_PICTURE_TYPE: u8 = 6;

/// `METADATA_BLOCK_PICTURE` starts with the picture type, then the MIME type.
const PICTURE_TYPE_BYTES: usize = 4;

/// Width, height, colour depth, and palette size, four `u32` fields.
const DIMENSION_BYTES: usize = 16;

/// Header layout of one ID3v2 version: ids and frame headers changed size
/// between v2.2 and v2.3/v2.4.
#[derive(Clone, Copy)]
struct FrameFormat {
    major: u8,
    id_len: usize,
    header_len: usize,
    /// Offset of the frame flag byte, absent in v2.2.
    flags_at: Option<usize>,
}

impl FrameFormat {
    /// Layout for the tag's major version, or `None` for a version we do not
    /// read.
    fn of(tag: &[u8]) -> Option<Self> {
        let major = *tag.get(3)?;
        let (id_len, header_len, flags_at) = match major {
            2 => (3, 6, None),
            3 | 4 => (4, 10, Some(8)),
            _ => return None,
        };
        Some(Self {
            major,
            id_len,
            header_len,
            flags_at,
        })
    }
}

/// Syncsafe integer: seven bits per byte, high bit always clear.
fn syncsafe(bytes: &[u8]) -> Option<u32> {
    bytes.iter().try_fold(0_u32, |value, byte| {
        (*byte < 0x80).then_some((value << 7) | u32::from(*byte))
    })
}

/// True for the audio extensions the format contract lists.
pub(crate) fn is_audio(ext: &str) -> bool {
    AUDIO_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
}

/// Thumbnail an audio asset: its embedded cover art first, a rendered waveform
/// second. Returns the same library-relative path shape as
/// `native_image_thumb`.
pub(crate) async fn thumbnail(
    source: &Path,
    ext: &str,
    file_stem: &str,
    thumb_dir: &Path,
) -> Result<String> {
    let thumb_file_name = format!("{file_stem}_thumb.png");
    let output = thumb_dir.join(&thumb_file_name);

    if let Some(img) = artwork(source, ext) {
        save_thumb(&img, &output)?;
        return Ok(relative_thumb(&thumb_file_name));
    }

    waveform_thumb(source, &output).await?;
    Ok(relative_thumb(&thumb_file_name))
}

/// Library-relative path for a thumbnail in the shared thumbs folder.
fn relative_thumb(file_name: &str) -> String {
    format!(".polystash/thumbs/{file_name}")
}

/// Cover art for the containers that store it, without opening files that
/// cannot carry any.
fn artwork(source: &Path, ext: &str) -> Option<DynamicImage> {
    if !ARTWORK_EXTENSIONS.contains(&ext) {
        return None;
    }
    embedded_art(source)
}

/// Decode the container's cover image: ID3v2 `APIC` for MP3, the `covr` atom
/// for M4A, and a `METADATA_BLOCK_PICTURE` block for FLAC.
pub(crate) fn embedded_art(source: &Path) -> Option<DynamicImage> {
    match source.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "mp3" => id3_artwork(source),
        "m4a" => mp4_artwork(source),
        "flac" => flac_artwork(source),
        _ => None,
    }
}

/// Render the file's waveform with ffmpeg's `showwavespic` filter.
///
/// ffmpeg is an external tool that may not be installed; the caller completes
/// the job without a thumbnail rather than stalling on it.
pub(crate) async fn waveform_thumb(source: &Path, output: &Path) -> Result<()> {
    if let Some(parent) = output.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }

    let out = super::spawn_command("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(source)
        .args(["-filter_complex", "showwavespic=s=512x256"])
        .args(["-frames:v", "1", "-y"])
        .arg(output)
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| anyhow!("Could not run ffmpeg: {e}"))?;

    if !out.status.success() {
        return Err(anyhow!(
            "ffmpeg waveform failed for {}: {}",
            source.display(),
            String::from_utf8_lossy(&out.stderr)
        ));
    }

    Ok(())
}

/// Bytes of the fixed ID3v2 header that precede the frames.
const ID3_HEADER_BYTES: u64 = 10;

/// Read an MP3's first `APIC` frame and decode its picture.
fn id3_artwork(source: &Path) -> Option<DynamicImage> {
    Id3Tag::read(source)?.artwork()
}

/// ID3v2 tag parser holding the raw tag data.
struct Id3Tag {
    tag_data: Vec<u8>,
    format: FrameFormat,
}

impl Id3Tag {
    /// Read and parse an ID3v2 tag from the given file.
    fn read(source: &Path) -> Option<Self> {
        let header = read_prefix(source, ID3_HEADER_BYTES).ok()?;
        let tag_size = Self::tag_size(&header)?;
        let tag_data = read_prefix(source, tag_size).ok()?;
        let format = FrameFormat::of(&tag_data)?;
        Some(Self { tag_data, format })
    }

    /// Total size of the ID3v2 tag, or `None` when the file does not start with one.
    fn tag_size(header: &[u8]) -> Option<u64> {
        if header.get(..3)? != b"ID3" {
            return None;
        }

        let major = *header.get(3)?;
        let flags = *header.get(5)?;
        let size = u64::from(syncsafe(header.get(6..10)?)?);
        let footer = if major >= 4 && flags & 0x10 != 0 {
            10
        } else {
            0
        };

        let total = ID3_HEADER_BYTES + size + footer;
        (total <= MAX_ARTWORK_BYTES).then_some(total)
    }

    /// Extract the first picture frame from the tag.
    fn artwork(&self) -> Option<DynamicImage> {
        let flags = *self.tag_data.get(5)?;
        let mut body = self.tag_data.get(ID3_HEADER_BYTES as usize..)?;

        if flags & 0x80 != 0 {
            return None;
        }
        if flags & 0x40 != 0 {
            body = self.skip_extended_header(body)?;
        }

        self.scan_frames(body)
    }

    /// Skip extended header if present.
    fn skip_extended_header<'a>(&self, body: &'a [u8]) -> Option<&'a [u8]> {
        let size = match self.format.major {
            3 => 4 + usize::try_from(u32::from_be_bytes(body.get(..4)?.try_into().ok()?)).ok()?,
            4 => usize::try_from(syncsafe(body.get(..4)?)?).ok()?,
            _ => return None,
        };
        body.get(size..)
    }

    /// Walk frames and return the first picture.
    fn scan_frames<'a>(&self, mut body: &'a [u8]) -> Option<DynamicImage> {
        for _ in 0..MAX_FRAMES {
            let frame = self.next_frame(body)?;
            if let Some(img) = frame.picture(self) {
                return Some(img);
            }
            body = frame.rest;
        }
        None
    }

    /// Split the next frame off `body`.
    fn next_frame<'a>(&self, body: &'a [u8]) -> Option<Frame<'a>> {
        let id = body.get(..self.format.id_len)?;
        if id.iter().all(|byte| *byte == 0) {
            return None;
        }

        let end = self.format.header_len.checked_add(self.frame_size(body)?)?;
        Some(Frame {
            id,
            payload: body.get(self.format.header_len..end)?,
            plain: self.is_plain(body),
            rest: body.get(end..)?,
        })
    }

    /// Declared payload size of the frame at the start of `body`.
    fn frame_size(&self, body: &[u8]) -> Option<usize> {
        let header = body.get(..self.format.header_len)?;

        let size = match self.format.major {
            2 => u32::from_be_bytes([0, header[3], header[4], header[5]]),
            3 => u32::from_be_bytes(header.get(4..8)?.try_into().ok()?),
            _ => syncsafe(header.get(4..8)?)?,
        };
        usize::try_from(size).ok()
    }

    /// Check if frame is plain (not compressed/encrypted).
    fn is_plain(&self, frame: &[u8]) -> bool {
        self.format
            .flags_at
            .and_then(|offset| frame.get(offset))
            .is_none_or(|flags| flags & 0xC0 == 0)
    }

    /// Decode a picture frame payload.
    fn decode_picture(&self, frame: &[u8]) -> Option<DynamicImage> {
        let encoding = TextEncoding::of(frame)?;
        let rest = frame.get(1..)?;
        image::load_from_memory(self.skip_picture_header(rest, encoding)?).ok()
    }

    /// Skip everything in front of the image bytes.
    fn skip_picture_header<'a>(&self, rest: &'a [u8], encoding: TextEncoding) -> Option<&'a [u8]> {
        let after_format = if self.format.major == 2 {
            // Three-byte image format ("PNG"), no MIME string.
            rest.get(3..)?
        } else {
            let end = rest.iter().position(|byte| *byte == 0)?;
            rest.get(end + 1..)?
        };

        // One picture-type byte, then the description.
        Self::skip_description(after_format.get(1..)?, encoding)
    }

    /// Descriptions are single-byte terminated, except UTF-16, which uses a doubled
    /// null byte. UTF-16 descriptions are scanned in aligned pairs so a high byte
    /// next to the terminator cannot be mistaken for it.
    fn skip_description<'a>(bytes: &'a [u8], encoding: TextEncoding) -> Option<&'a [u8]> {
        let width = encoding.terminator_width();
        let end = bytes
            .chunks_exact(width)
            .position(|chunk| chunk.iter().all(|byte| *byte == 0))?;
        bytes.get((end + 1) * width..)
    }
}

/// One frame split out of its tag.
struct Frame<'a> {
    id: &'a [u8],
    payload: &'a [u8],
    plain: bool,
    rest: &'a [u8],
}

impl Frame<'_> {
    /// The decoded picture when this frame is a plain `APIC`/`PIC`.
    fn picture(&self, tag: &Id3Tag) -> Option<DynamicImage> {
        if !self.plain || !is_picture_frame(self.id) {
            return None;
        }
        tag.decode_picture(self.payload)
    }
}

/// `APIC` is the v2.3/v2.4 id; `PIC` is its v2.2 predecessor.
fn is_picture_frame(id: &[u8]) -> bool {
    id == b"APIC" || id == b"PIC"
}

/// ID3 text encoding byte; it decides the description's terminator width.
#[derive(Clone, Copy)]
enum TextEncoding {
    SingleByte,
    DoubleByte,
}

impl TextEncoding {
    /// The encoding named by a picture frame's first byte. Only UTF-16 uses the
    /// doubled terminator, so any other value is single-byte.
    fn of(frame: &[u8]) -> Option<Self> {
        match frame.first()? {
            1 | 2 => Some(Self::DoubleByte),
            _ => Some(Self::SingleByte),
        }
    }

    fn terminator_width(self) -> usize {
        match self {
            Self::SingleByte => 1,
            Self::DoubleByte => 2,
        }
    }
}

/// FLAC metadata parser.
struct FlacParser {
    blocks: Vec<u8>,
}

impl FlacParser {
    /// Read and parse FLAC metadata blocks from the given file.
    fn read(source: &Path) -> Option<Self> {
        let head = read_prefix(source, MAX_ARTWORK_BYTES).ok()?;
        if head.get(..4)? != b"fLaC" {
            return None;
        }
        Some(Self {
            blocks: head[4..].to_vec(),
        })
    }

    /// Extract the first picture block.
    fn artwork(&self) -> Option<DynamicImage> {
        let mut blocks = &self.blocks[..];
        for _ in 0..MAX_BLOCKS {
            let flags = *blocks.first()?;
            let length = u32::from_be_bytes([0, *blocks.get(1)?, *blocks.get(2)?, *blocks.get(3)?]);
            let end = FLAC_BLOCK_HEADER.checked_add(usize::try_from(length).ok()?)?;
            let block = blocks.get(FLAC_BLOCK_HEADER..end)?;

            if flags & 0x7F == FLAC_PICTURE_TYPE {
                if let Some(img) = Self::picture_block(block) {
                    return Some(img);
                }
            }
            if flags & 0x80 != 0 {
                return None;
            }
            blocks = blocks.get(end..)?;
        }
        None
    }

    /// Decode a `METADATA_BLOCK_PICTURE` block.
    fn picture_block(block: &[u8]) -> Option<DynamicImage> {
        let (_, after_mime) = Self::split_prefixed(block.get(PICTURE_TYPE_BYTES..)?)?;
        let (_, dimensions) = Self::split_prefixed(after_mime)?;
        let (image, _) = Self::split_prefixed(dimensions.get(DIMENSION_BYTES..)?)?;

        image::load_from_memory(image).ok()
    }

    /// Split a `u32` length-prefixed field off the front of `bytes`.
    fn split_prefixed(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
        const LENGTH_BYTES: usize = 4;

        let length = usize::try_from(u32::from_be_bytes(
            bytes.get(..LENGTH_BYTES)?.try_into().ok()?,
        ))
        .ok()?;
        let end = LENGTH_BYTES.checked_add(length)?;

        Some((bytes.get(LENGTH_BYTES..end)?, bytes.get(end..)?))
    }
}

/// Read the first `METADATA_BLOCK_PICTURE` block and decode its picture.
fn flac_artwork(source: &Path) -> Option<DynamicImage> {
    FlacParser::read(source)?.artwork()
}

/// Decode an M4A's `covr` atom, skipping past `mdat` so a large file is never
/// fully buffered.
fn mp4_artwork(source: &Path) -> Option<DynamicImage> {
    let moov = Mp4File::open(source)?.read_box(b"moov")?;
    covr_picture(&moov)
}

/// An ISO-BMFF file, walked box by box without buffering media payloads.
struct Mp4File {
    file: File,
    length: u64,
    /// Start of the box the walk is currently looking at.
    offset: u64,
}

impl Mp4File {
    fn open(source: &Path) -> Option<Self> {
        let file = File::open(source).ok()?;
        let length = file.metadata().ok()?.len();
        Some(Self {
            file,
            length,
            offset: 0,
        })
    }

    /// Payload of the first top-level box named `kind`.
    fn read_box(mut self, kind: &[u8; 4]) -> Option<Vec<u8>> {
        while let Some(header) = self.header() {
            if header.kind == *kind {
                return self.payload(&header);
            }
            self.offset = self.offset.checked_add(header.size)?;
        }

        None
    }

    /// Header of the box at the cursor, or `None` at the end of the file.
    fn header(&mut self) -> Option<BoxHeader> {
        if self.offset.checked_add(8)? > self.length {
            return None;
        }

        let mut header = [0_u8; 16];
        self.file.seek(SeekFrom::Start(self.offset)).ok()?;
        self.file.read_exact(&mut header[..8]).ok()?;
        let kind: [u8; 4] = header[4..8].try_into().ok()?;

        let (size, header_len) = match u32::from_be_bytes(header[0..4].try_into().ok()?) {
            // A zero size means "to the end of the file"; one means 64-bit size.
            0 => (self.length - self.offset, 8),
            1 => {
                self.file.read_exact(&mut header[8..16]).ok()?;
                (u64::from_be_bytes(header[8..16].try_into().ok()?), 16)
            }
            size => (u64::from(size), 8),
        };

        (size >= header_len).then_some(BoxHeader {
            kind,
            size,
            header_len,
        })
    }

    /// Payload of the box at the cursor.
    fn payload(&mut self, header: &BoxHeader) -> Option<Vec<u8>> {
        let body = header.size.checked_sub(header.header_len)?;
        if body > MAX_ARTWORK_BYTES {
            return None;
        }

        let mut bytes = vec![0_u8; usize::try_from(body).ok()?];
        let start = self.offset.checked_add(header.header_len)?;
        self.file.seek(SeekFrom::Start(start)).ok()?;
        self.file.read_exact(&mut bytes).ok()?;
        Some(bytes)
    }
}

/// Header of one ISO-BMFF box.
struct BoxHeader {
    kind: [u8; 4],
    size: u64,
    header_len: u64,
}

/// `meta` is a full box, so its children start after version/flags.
const META_PREFIX: usize = 4;

/// Each `data` atom is a `u32` type and a `u32` locale before the image bytes.
const DATA_PREFIX: usize = 8;

/// Walk the metadata path down to the `covr` atom's image payload.
fn covr_picture(moov: &[u8]) -> Option<DynamicImage> {
    let meta = child_box(moov, b"udta")
        .and_then(|udta| child_box(udta, b"meta"))
        .or_else(|| child_box(moov, b"meta"))?;
    let ilst = child_box(meta.get(META_PREFIX..)?, b"ilst")?;
    let covr = child_box(ilst, b"covr")?;
    let data = child_box(covr, b"data")?;

    image::load_from_memory(data.get(DATA_PREFIX..)?).ok()
}

/// First child box named `kind`.
fn child_box<'a>(container: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    Boxes::of(container)
        .find(|(child, _)| child == kind)
        .map(|(_, payload)| payload)
}

/// Iterator over the boxes in one container.
struct Boxes<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Boxes<'a> {
    fn of(container: &'a [u8]) -> Self {
        Self {
            bytes: container,
            offset: 0,
        }
    }
}

impl<'a> Iterator for Boxes<'a> {
    type Item = ([u8; 4], &'a [u8]);

    /// Parse the box at the cursor: size, type, then the payload.
    fn next(&mut self) -> Option<Self::Item> {
        let start = self.offset.checked_add(8)?;
        let header = self.bytes.get(self.offset..start)?;
        let kind: [u8; 4] = self.bytes.get(self.offset + 4..start)?.try_into().ok()?;

        let (size, header_len) = match u32::from_be_bytes(header[0..4].try_into().ok()?) {
            0 => (self.bytes.len() - self.offset, 8),
            1 => {
                let large = self.bytes.get(start..start.checked_add(8)?)?;
                (
                    usize::try_from(u64::from_be_bytes(large.try_into().ok()?)).ok()?,
                    16,
                )
            }
            size => (usize::try_from(size).ok()?, 8),
        };

        let end = self.offset.checked_add(size)?;
        let payload = self.bytes.get(self.offset.checked_add(header_len)?..end)?;
        self.offset = end;
        Some((kind, payload))
    }
}

#[cfg(test)]
mod tests {
    use super::{embedded_art, thumbnail};
    use image::DynamicImage;
    use std::io::{Cursor, Write};
    use std::path::PathBuf;

    /// A fresh, empty temp directory for one test.
    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("polystash_audio_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A solid-colour PNG, so the decoded artwork's colour identifies it.
    fn png(color: [u8; 3]) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(2, 2, image::Rgb(color));
        let mut bytes = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(img)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    /// True when the decoded image is predominantly blue.
    fn is_blue(img: &DynamicImage) -> bool {
        let rgba = img.to_rgba8();
        let pixel = rgba.get_pixel(rgba.width() / 2, rgba.height() / 2);
        pixel[2] > pixel[0]
    }

    /// Write `bytes` to `name` inside a fresh temp directory.
    fn write_source(name: &str, bytes: &[u8]) -> (PathBuf, PathBuf) {
        let dir = temp_dir(name);
        let source = dir.join(name);
        std::fs::write(&source, bytes).unwrap();
        (dir, source)
    }

    /// Four syncsafe bytes for `value`.
    fn syncsafe_bytes(value: u32) -> [u8; 4] {
        [
            ((value >> 21) & 0x7F) as u8,
            ((value >> 14) & 0x7F) as u8,
            ((value >> 7) & 0x7F) as u8,
            (value & 0x7F) as u8,
        ]
    }

    /// An ID3v2 tag holding one `APIC` frame.
    fn id3_tag(major: u8, encoding: u8, description: &[u8], image: &[u8]) -> Vec<u8> {
        let mut body = vec![encoding];
        body.extend_from_slice(b"image/png");
        body.push(0);
        body.push(3); // front cover
        body.extend_from_slice(description);
        if matches!(encoding, 1 | 2) {
            body.extend_from_slice(&[0, 0]);
        } else {
            body.push(0);
        }
        body.extend_from_slice(image);

        let mut frame = b"APIC".to_vec();
        frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
        frame.extend_from_slice(&[0, 0]);
        frame.extend_from_slice(&body);
        if major == 4 {
            let size = syncsafe_bytes(body.len() as u32);
            frame[4..8].copy_from_slice(&size);
        }

        let mut tag = b"ID3".to_vec();
        tag.extend_from_slice(&[major, 0, 0]);
        tag.extend_from_slice(&syncsafe_bytes(frame.len() as u32));
        tag.extend_from_slice(&frame);
        tag
    }

    /// A FLAC stream whose last metadata block is `METADATA_BLOCK_PICTURE`.
    fn flac_file(image: &[u8]) -> Vec<u8> {
        let mut bytes = b"fLaC".to_vec();
        bytes.push(0); // STREAMINFO
        bytes.extend_from_slice(&34_u32.to_be_bytes()[1..]);
        bytes.extend_from_slice(&[0; 34]);

        let mut block = 3_u32.to_be_bytes().to_vec(); // front cover
        block.extend_from_slice(&(b"image/png".len() as u32).to_be_bytes());
        block.extend_from_slice(b"image/png");
        block.extend_from_slice(&0_u32.to_be_bytes()); // empty description
        block.extend_from_slice(&2_u32.to_be_bytes()); // width
        block.extend_from_slice(&2_u32.to_be_bytes()); // height
        block.extend_from_slice(&24_u32.to_be_bytes()); // colour depth
        block.extend_from_slice(&0_u32.to_be_bytes()); // palette size
        block.extend_from_slice(&(image.len() as u32).to_be_bytes());
        block.extend_from_slice(image);

        bytes.push(0x80 | 6); // last block, picture
        bytes.extend_from_slice(&(block.len() as u32).to_be_bytes()[1..]);
        bytes.extend_from_slice(&block);
        bytes
    }

    /// An ISO-BMFF box: 32-bit size, four-character type, payload.
    fn mp4_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let size = u32::try_from(payload.len() + 8).unwrap();
        let mut bytes = size.to_be_bytes().to_vec();
        bytes.extend_from_slice(kind);
        bytes.extend_from_slice(payload);
        bytes
    }

    /// An M4A with the cover in `moov/udta/meta/ilst/covr`, placed after a
    /// large `mdat` so the reader has to seek past it.
    fn m4a_file(image: &[u8]) -> Vec<u8> {
        let mut data = 14_u32.to_be_bytes().to_vec(); // PNG data type
        data.extend_from_slice(&0_u32.to_be_bytes()); // locale
        data.extend_from_slice(image);

        let covr = mp4_box(b"covr", &mp4_box(b"data", &data));
        let ilst = mp4_box(b"ilst", &covr);

        let mut meta = vec![0, 0, 0, 1]; // version/flags
        meta.extend_from_slice(&mp4_box(b"hdlr", &[0; 24]));
        meta.extend_from_slice(&ilst);

        let udta = mp4_box(b"udta", &mp4_box(b"meta", &meta));
        let moov = mp4_box(b"moov", &udta);

        let mut file = mp4_box(b"ftyp", b"M4A \0\0\0\0M4A mp42");
        file.extend_from_slice(&mp4_box(b"mdat", &[0xAA; 64]));
        file.extend_from_slice(&moov);
        file
    }

    /// An ID3v2.3 `APIC` frame decodes as the cover image.
    #[test]
    fn id3_apic_frame_decodes() {
        let (dir, source) = write_source("song.mp3", &id3_tag(3, 0, b"cover", &png([0, 0, 255])));
        assert!(is_blue(&embedded_art(&source).unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A v2.4 tag with a UTF-16 description still finds the image bytes.
    #[test]
    fn id3_v24_utf16_description_decodes() {
        let mut description = vec![0xFF, 0xFE];
        description.extend_from_slice(&[b'c', 0, b'o', 0]);
        let tag = id3_tag(4, 1, &description, &png([0, 0, 255]));
        let (dir, source) = write_source("song.mp3", &tag);
        assert!(is_blue(&embedded_art(&source).unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A tag without an `APIC` frame yields no artwork.
    #[test]
    fn id3_without_apic_has_no_artwork() {
        let mut tag = b"ID3\x03\x00\x00".to_vec();
        tag.extend_from_slice(&[0, 0, 0, 0]);
        let (dir, source) = write_source("plain.mp3", &tag);
        assert!(embedded_art(&source).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A FLAC `METADATA_BLOCK_PICTURE` decodes as the cover image.
    #[test]
    fn flac_picture_block_decodes() {
        let (dir, source) = write_source("track.flac", &flac_file(&png([0, 0, 255])));
        assert!(is_blue(&embedded_art(&source).unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An M4A `covr` atom decodes as the cover image.
    #[test]
    fn mp4_covr_atom_decodes() {
        let (dir, source) = write_source("track.m4a", &m4a_file(&png([0, 0, 255])));
        assert!(is_blue(&embedded_art(&source).unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A format that never carries artwork is not opened.
    #[test]
    fn other_containers_have_no_artwork() {
        let (dir, source) = write_source("track.wav", b"RIFF\0\0\0\0WAVEfmt ");
        assert!(embedded_art(&source).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The audio thumbnail prefers embedded art and returns the library-relative
    /// path the job records.
    #[tokio::test]
    async fn thumbnail_uses_embedded_art() {
        let dir = temp_dir("thumb");
        let source = dir.join("track.mp3");
        std::fs::write(&source, id3_tag(3, 0, b"cover", &png([0, 0, 255]))).unwrap();

        let rel = thumbnail(&source, "mp3", "track_1234", &dir).await.unwrap();
        assert_eq!(rel, ".polystash/thumbs/track_1234_thumb.png");

        let written = image::open(dir.join("track_1234_thumb.png")).unwrap();
        assert!(is_blue(&written));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file that is not audio and not an image returns an error instead of
    /// leaving a stale thumbnail behind.
    #[tokio::test]
    async fn unreadable_source_is_an_error() {
        let dir = temp_dir("broken");
        let source = dir.join("broken.mp3");
        let mut file = std::fs::File::create(&source).unwrap();
        file.write_all(b"not audio").unwrap();

        // ffmpeg may be absent on the test machine; either way the call fails
        // rather than returning a path to a file that was never written.
        assert!(thumbnail(&source, "mp3", "broken_1234", &dir)
            .await
            .is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
