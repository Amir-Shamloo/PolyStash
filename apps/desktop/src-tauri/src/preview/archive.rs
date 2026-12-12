use anyhow::{anyhow, Result};
use image::DynamicImage;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use super::ole::{dib_offsets, dib_to_bmp};
use super::{find_png, save_thumb};

/// Upper bound on embedded-DIB candidates decoded before giving up.
const MAX_DIB_CANDIDATES: usize = 8;

/// Read at most `limit` bytes from the start of a file.
pub(crate) fn read_prefix(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let file = File::open(path)?;
    let mut buffer = Vec::new();
    file.take(limit).read_to_end(&mut buffer)?;
    Ok(buffer)
}

fn read_le_u32(bytes: &[u8], start: usize) -> u32 {
    u32::from_le_bytes([
        bytes[start],
        bytes[start + 1],
        bytes[start + 2],
        bytes[start + 3],
    ])
}

fn is_plausible_bmp_size(size: u32) -> bool {
    size == 0 || size >= 54
}

fn is_plausible_bmp_header(bytes: &[u8], index: usize) -> bool {
    let offset = read_le_u32(bytes, index + 10);
    let available = (bytes.len() - index) as u32;
    is_plausible_bmp_size(read_le_u32(bytes, index + 2)) && offset >= 54 && offset <= available
}

/// Locate a plausible `BM` bitmap file header inside a byte buffer.
pub(crate) fn find_bmp(bytes: &[u8]) -> Option<usize> {
    let mut index = 0;
    while index + 14 <= bytes.len() {
        if &bytes[index..index + 2] == b"BM" && is_plausible_bmp_header(bytes, index) {
            return Some(index);
        }
        index += 1;
    }
    None
}

fn decode_at(bytes: &[u8], finder: fn(&[u8]) -> Option<usize>) -> Option<DynamicImage> {
    let index = finder(bytes)?;
    image::load_from_memory(&bytes[index..]).ok()
}

fn decode_dib_at(bytes: &[u8]) -> Option<DynamicImage> {
    dib_offsets(bytes)
        .take(MAX_DIB_CANDIDATES)
        .find_map(|index| decode_dib(&bytes[index..]))
}

fn decode_dib(dib: &[u8]) -> Option<DynamicImage> {
    let bmp = dib_to_bmp(dib).ok()?;
    image::load_from_memory(&bmp).ok()
}

/// Decode the first embedded PNG, BMP, or bare DIB found in an image block.
pub(crate) fn decode_embedded_image(bytes: &[u8]) -> Option<DynamicImage> {
    decode_at(bytes, find_png)
        .or_else(|| decode_at(bytes, find_bmp))
        .or_else(|| decode_dib_at(bytes))
}

/// Entry-name keywords that mark a preview, best first (case-insensitive
/// substring of the file name).
const PREVIEW_ENTRY_KEYWORDS: [&str; 6] = [
    "preview",
    "thumbnail",
    "thumb",
    "cover",
    "render",
    "icon",
];

/// OPC packages (`.3mf`) reserve this part for the package thumbnail.
const OPC_THUMBNAIL_ENTRY: &str = "metadata/thumbnail.png";

/// Entry extensions the `image` crate decodes as a whole file.
const IMAGE_ENTRY_EXTENSIONS: [&str; 9] = [
    "png", "jpg", "jpeg", "bmp", "gif", "tga", "webp", "tif", "tiff",
];

/// Upper bound on one entry's uncompressed size; larger entries are never a
/// preview and would only cost memory.
const MAX_ARCHIVE_ENTRY_BYTES: u64 = 32 * 1024 * 1024;

/// Upper bound on entries decoded before giving up, so an archive full of
/// image names cannot turn into a long decode chain.
const MAX_ARCHIVE_CANDIDATES: usize = 8;

/// Prefix scanned for an embedded preview inside a `.unitypackage` tarball.
const UNITY_PACKAGE_SCAN_BYTES: u64 = 16 * 1024 * 1024;

/// One archive entry that could hold the preview.
struct ArchiveEntry {
    index: usize,
    name: String,
    size: u64,
}

/// Extract the best embedded preview from a zip container.
pub(crate) fn extract_zip_preview(source: &Path, output: &Path) -> Result<()> {
    extract_archive_thumb(source, output, false)
}

/// `.3mf` is an OPC package whose `/Metadata/thumbnail.png` part is the
/// package preview, so it is tried before the generic name heuristic.
pub(crate) fn extract_3mf_thumb(source: &Path, output: &Path) -> Result<()> {
    extract_archive_thumb(source, output, true)
}

/// `.unitypackage` is a gzipped tarball, not a zip. Repackaged files are zips,
/// so the zip reader runs first; otherwise the embedded preview is scanned out
/// of the first 16 MB.
pub(crate) fn extract_unitypackage_thumb(source: &Path, output: &Path) -> Result<()> {
    if extract_zip_preview(source, output).is_ok() {
        return Ok(());
    }

    let head = read_prefix(source, UNITY_PACKAGE_SCAN_BYTES)?;
    let img = decode_embedded_image(&head)
        .ok_or_else(|| anyhow!("No embedded preview image found in Unity package"))?;
    save_thumb(&img, output)
}

/// Decode the highest-ranked image entry in the archive.
fn extract_archive_thumb(source: &Path, output: &Path, prefer_opc: bool) -> Result<()> {
    let file = File::open(source)?;
    let mut archive = zip::ZipArchive::new(file)?;

    let candidates = ranked_image_entries(&mut archive);
    let ordered = opc_first(candidates, prefer_opc);
    let img = ordered
        .iter()
        .take(MAX_ARCHIVE_CANDIDATES)
        .find_map(|entry| decode_archive_entry(&mut archive, entry))
        .ok_or_else(|| anyhow!("No embedded preview image found in archive"))?;

    save_thumb(&img, output)
}

/// True when an archive entry can hold the preview: a file, an image
/// extension, and small enough to decode.
fn is_preview_candidate(entry: &zip::read::ZipFile<'_, File>, name: &str) -> bool {
    if entry.is_dir() {
        return false;
    }
    is_image_entry(name) && entry.size() <= MAX_ARCHIVE_ENTRY_BYTES
}

/// Image entries ordered by name keyword, then by descending size.
fn ranked_image_entries(archive: &mut zip::ZipArchive<File>) -> Vec<ArchiveEntry> {
    let mut entries = Vec::new();
    for index in 0..archive.len() {
        let Ok(entry) = archive.by_index_raw(index) else {
            continue;
        };
        let Ok(name) = entry.name() else {
            continue;
        };
        let name = name.into_owned();
        if !is_preview_candidate(&entry, &name) {
            continue;
        }
        entries.push(ArchiveEntry {
            index,
            name,
            size: entry.size(),
        });
    }

    entries.sort_by(|a, b| {
        preview_name_rank(&a.name)
            .cmp(&preview_name_rank(&b.name))
            .then_with(|| b.size.cmp(&a.size))
    });
    entries
}

/// True when the entry name ends in an extension the `image` crate decodes.
fn is_image_entry(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some((_, extension)) = lower.rsplit_once('.') else {
        return false;
    };
    IMAGE_ENTRY_EXTENSIONS.contains(&extension)
}

/// Lower rank wins: the position of the first preview keyword in the entry's
/// file name, or one past the list when no keyword matches.
fn preview_name_rank(name: &str) -> usize {
    let lower = name.to_ascii_lowercase();
    let file_name = lower.rsplit('/').next().unwrap_or(&lower);
    PREVIEW_ENTRY_KEYWORDS
        .iter()
        .position(|keyword| file_name.contains(keyword))
        .unwrap_or(PREVIEW_ENTRY_KEYWORDS.len())
}

/// Move the OPC thumbnail part to the front when the archive declares one.
fn opc_first(mut entries: Vec<ArchiveEntry>, prefer_opc: bool) -> Vec<ArchiveEntry> {
    if !prefer_opc {
        return entries;
    }
    if let Some(position) = entries
        .iter()
        .position(|entry| entry.name.trim_start_matches('/').eq_ignore_ascii_case(OPC_THUMBNAIL_ENTRY))
    {
        let entry = entries.remove(position);
        entries.insert(0, entry);
    }
    entries
}

/// Read one entry and decode it as an image file, then as an image payload.
fn decode_archive_entry(
    archive: &mut zip::ZipArchive<File>,
    entry: &ArchiveEntry,
) -> Option<DynamicImage> {
    let mut file = archive.by_index(entry.index).ok()?;
    let mut bytes = Vec::with_capacity(usize::try_from(entry.size).ok()?);
    file.read_to_end(&mut bytes).ok()?;
    image::load_from_memory(&bytes)
        .ok()
        .or_else(|| decode_embedded_image(&bytes))
}

/// SketchUp stores newer models as ZIP containers with a thumbnail entry and
/// older ones as plain binaries with an embedded PNG.
pub(crate) fn extract_skp_thumb(source: &Path, output: &Path) -> Result<()> {
    let thumbs = extract_skp_thumbs(source)?;
    save_thumb(thumbs.first().ok_or_else(|| anyhow!("No SketchUp preview"))?, output)
}

/// Every embedded SketchUp preview, ordered as found in the archive.
pub(crate) fn extract_skp_thumbs(source: &Path) -> Result<Vec<DynamicImage>> {
    let images = skp_zip_thumbs(source).unwrap_or_default();
    if !images.is_empty() {
        return Ok(images);
    }

    let head = read_prefix(source, 1024 * 1024)?;
    let index = find_png(&head)
        .ok_or_else(|| anyhow!("No embedded thumbnail found in SketchUp file"))?;
    Ok(vec![image::load_from_memory(&head[index..])?])
}

fn skp_zip_thumbs(source: &Path) -> Result<Vec<DynamicImage>> {
    let file = File::open(source)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let names: Vec<String> = archive
        .file_names()
        .filter_map(|n| n.ok().map(|s| s.into_owned()))
        .collect();

    let ordered = skp_thumbnail_entries(&names);
    let mut images = Vec::new();
    for name in ordered {
        let Ok(mut entry) = archive.by_name(&name) else {
            continue;
        };
        let mut bytes = Vec::new();
        if entry.read_to_end(&mut bytes).is_err() {
            continue;
        }
        if let Ok(img) = image::load_from_memory(&bytes) {
            images.push(img);
        }
    }
    Ok(images)
}

/// Preferred thumbnail entries first, then any remaining `thumb*` image, so a
/// container with several previews yields an ordered gallery.
fn skp_thumbnail_entries(names: &[String]) -> Vec<String> {
    const PREFERRED: [&str; 3] = [
        "meta/model_thumbnail.png",
        "meta/preview_thumbnail.png",
        "thumbnails/thumbnail.png",
    ];

    let mut ordered: Vec<String> = PREFERRED
        .iter()
        .filter_map(|preferred| names.iter().find(|name| name.eq_ignore_ascii_case(preferred)))
        .cloned()
        .collect();
    let extras: Vec<String> = names
        .iter()
        .filter(|name| is_thumbnail_name(name) && !ordered.iter().any(|kept| kept == *name))
        .cloned()
        .collect();
    ordered.extend(extras);
    ordered
}

fn is_thumbnail_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("thumb") && (lower.ends_with(".png") || lower.ends_with(".jpg") || lower.ends_with(".jpeg"))
}

/// Helper generated by `build.rs`: the native Substance SDK renderer and its
/// runtime DLLs embedded in the application binary (empty stub on non-Windows
/// builds or when the SDK libraries are missing).
mod embedded_helper {
    include!(concat!(env!("OUT_DIR"), "/sbsar_render_exe.rs"));
}

const SBSAR_RENDERER_EXE: &str = "sbsar_render.exe";
const SBSAR_LINKER_DLL: &str = "substance_linker.dll";
const SBSAR_SSE2_DLL: &str = "substance_sse2_blend.dll";
const SBSAR_D3D11_BLEND_DLL: &str = "substance_d3d11_blend.dll";
const SBSAR_D3D11_NATIVE_DLL: &str = "substance_d3d11_native.dll";
const SBSAR_HELPER_DIR: &str = "polystash_sbsar";

/// 2048x2048 renders are much slower than the old graph-default renders.
const SBSAR_RENDER_TIMEOUT: Duration = Duration::from_secs(420);

/// Native renders saturate the CPU for minutes, so only two helpers run at once.
const SBSAR_RENDER_CONCURRENCY: usize = 2;

static SBSAR_RENDERER: OnceLock<Option<PathBuf>> = OnceLock::new();
static SBSAR_RENDER_SLOTS: OnceLock<tokio::sync::Semaphore> = OnceLock::new();

/// Serializes the check-and-extract of the shared helper directory. Two
/// concurrent jobs can both find the directory stale and write the same files;
/// one would then run a half-written executable.
static SBSAR_HELPER_LOCK: OnceLock<std::sync::Mutex<()>> = OnceLock::new();

fn sbsar_render_slots() -> &'static tokio::sync::Semaphore {
    SBSAR_RENDER_SLOTS.get_or_init(|| tokio::sync::Semaphore::new(SBSAR_RENDER_CONCURRENCY))
}

/// True when `path` already holds exactly `bytes` (length check only).
pub(crate) fn file_matches(path: &Path, bytes: &[u8]) -> bool {
    std::fs::metadata(path).is_ok_and(|metadata| metadata.len() == bytes.len() as u64)
}

fn extract_sbsar_helper() -> Option<PathBuf> {
    let _guard = SBSAR_HELPER_LOCK
        .get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    let exe_bytes = embedded_helper::SBSAR_RENDER_EXE?;
    let dlls = [
        (SBSAR_LINKER_DLL, embedded_helper::SBSAR_LINKER_DLL?),
        (SBSAR_SSE2_DLL, embedded_helper::SBSAR_SSE2_DLL?),
        (SBSAR_D3D11_BLEND_DLL, embedded_helper::SBSAR_D3D11_BLEND_DLL?),
        (SBSAR_D3D11_NATIVE_DLL, embedded_helper::SBSAR_D3D11_NATIVE_DLL?),
    ];

    let dir = std::env::temp_dir().join(SBSAR_HELPER_DIR);
    let exe = dir.join(SBSAR_RENDERER_EXE);
    let ready = file_matches(&exe, exe_bytes)
        && dlls
            .iter()
            .all(|(name, bytes)| file_matches(&dir.join(name), bytes));
    if ready {
        return Some(exe);
    }

    std::fs::create_dir_all(&dir).ok()?;
    std::fs::write(&exe, exe_bytes).ok()?;
    for (name, bytes) in dlls {
        std::fs::write(dir.join(name), bytes).ok()?;
    }
    Some(exe)
}

/// Extract the embedded renderer once and return the executable path.
fn sbsar_renderer_exe() -> Option<PathBuf> {
    SBSAR_RENDERER.get_or_init(extract_sbsar_helper).clone()
}

/// Map a Substance output identifier onto the frontend's PBR slot names.
fn sbsar_map_key(identifier: &str) -> Option<&'static str> {
    const KEYS: [(&str, &str); 25] = [
        ("basecolor", "baseColor"),
        ("albedo", "baseColor"),
        ("diffuse", "baseColor"),
        ("color", "baseColor"),
        ("normaldirectx", "normal"),
        ("normalopengl", "normal"),
        ("normal", "normal"),
        ("bump", "normal"),
        ("roughness", "roughness"),
        ("rough", "roughness"),
        ("metallic", "metallic"),
        ("metalness", "metallic"),
        ("metal", "metallic"),
        ("height", "height"),
        ("displacement", "height"),
        ("displace", "height"),
        ("disp", "height"),
        ("ambientocclusion", "ambientOcclusion"),
        ("occlusion", "ambientOcclusion"),
        ("ao", "ambientOcclusion"),
        ("opacitymask", "opacity"),
        ("alphamask", "opacity"),
        ("opacity", "opacity"),
        ("alpha", "opacity"),
        ("transparency", "opacity"),
    ];
    // Graphs name outputs `base_color`, `Base Color`, `baseColor`, ...
    let normalized: String = identifier
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();

    // Utility masks (e.g. vein mask, grunge mask, pattern mask, dirt mask)
    // are procedural blending aids, never PBR textures or opacity cutouts.
    if normalized == "mask"
        || (normalized.ends_with("mask")
            && !normalized.ends_with("opacitymask")
            && !normalized.ends_with("alphamask"))
    {
        return None;
    }

    KEYS.iter()
        .find(|(needle, _)| normalized.ends_with(needle))
        .map(|(_, key)| *key)
        .or_else(|| {
            let bare = strip_map_suffix(&normalized)?;
            KEYS.iter()
                .find(|(needle, _)| bare.ends_with(needle))
                .map(|(_, key)| *key)
        })
        .or_else(|| {
            KEYS.iter()
                .find(|(needle, _)| normalized.contains(needle))
                .map(|(_, key)| *key)
        })
}

/// Drop one trailing `texture`/`texturemap`/`map` token some renderers append.
/// Longest suffix first so `...texturemap` loses the whole token, not just `map`.
fn strip_map_suffix(normalized: &str) -> Option<&str> {
    ["texturemap", "texture", "map"]
        .into_iter()
        .find_map(|suffix| normalized.strip_suffix(suffix))
}

/// Identifiers preferred inside specific PBR slots, best first.
const BASECOLOR_PREFERRED: [&str; 3] = ["basecolor", "albedo", "color"];
const ROUGHNESS_PREFERRED: [&str; 2] = ["roughness", "rough"];
const NORMAL_PREFERRED: [&str; 3] = ["normal", "normaldirectx", "normalopengl"];
const METALLIC_PREFERRED: [&str; 3] = ["metallic", "metalness", "metal"];
const HEIGHT_PREFERRED: [&str; 4] = ["height", "displacement", "displace", "disp"];
const AO_PREFERRED: [&str; 3] = ["ambientocclusion", "ao", "occlusion"];
const OPACITY_PREFERRED: [&str; 5] = ["opacity", "alpha", "transparency", "opacitymask", "alphamask"];

/// Rank an identifier inside its slot, lower wins. Canonical PBR slot names
/// outrank secondary or fallback variants (e.g. bump maps or diffuse).
fn sbsar_map_rank(key: &str, identifier: &str) -> usize {
    let normalized: String = identifier
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let bare = strip_map_suffix(&normalized).unwrap_or(&normalized);
    let ends_with = |suffix: &str| normalized.ends_with(suffix) || bare.ends_with(suffix);

    match key {
        "baseColor" => {
            if ends_with("diffuse") {
                return BASECOLOR_PREFERRED.len() + 1;
            }
            BASECOLOR_PREFERRED
                .iter()
                .position(|needle| ends_with(needle))
                .unwrap_or(BASECOLOR_PREFERRED.len())
        }
        "roughness" => ROUGHNESS_PREFERRED
            .iter()
            .position(|needle| ends_with(needle))
            .unwrap_or(ROUGHNESS_PREFERRED.len()),
        "normal" => {
            if ends_with("bump") {
                return NORMAL_PREFERRED.len() + 1;
            }
            NORMAL_PREFERRED
                .iter()
                .position(|needle| ends_with(needle))
                .unwrap_or(NORMAL_PREFERRED.len())
        }
        "metallic" => METALLIC_PREFERRED
            .iter()
            .position(|needle| ends_with(needle))
            .unwrap_or(METALLIC_PREFERRED.len()),
        "height" => HEIGHT_PREFERRED
            .iter()
            .position(|needle| ends_with(needle))
            .unwrap_or(HEIGHT_PREFERRED.len()),
        "ambientOcclusion" => AO_PREFERRED
            .iter()
            .position(|needle| ends_with(needle))
            .unwrap_or(AO_PREFERRED.len()),
        "opacity" => OPACITY_PREFERRED
            .iter()
            .position(|needle| ends_with(needle))
            .unwrap_or(OPACITY_PREFERRED.len()),
        _ => 0,
    }
}

/// Maps already rendered for `file_stem`, read back from the output folder.
pub(crate) fn existing_sbsar_maps(thumb_dir: &Path, file_stem: &str) -> Vec<(String, String)> {
    collect_sbsar_maps(&thumb_dir.join(format!("{file_stem}_sbsar")), file_stem)
}

/// Sidecar recording which source file the rendered maps came from.
fn sbsar_stamp_path(thumb_dir: &Path, file_stem: &str) -> PathBuf {
    thumb_dir.join(format!("{file_stem}_sbsar.stamp"))
}

/// Fingerprint of the source archive: modification time plus size, both read
/// from a single `metadata` call so the freshness check stays cheap.
fn source_fingerprint(meta: &std::fs::Metadata) -> Option<String> {
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some(format!("{}:{}", modified.as_nanos(), meta.len()))
}

/// True when the maps on disk were rendered from the current source file.
fn maps_are_current(thumb_dir: &Path, file_stem: &str, fingerprint: &str) -> bool {
    std::fs::read_to_string(sbsar_stamp_path(thumb_dir, file_stem))
        .is_ok_and(|stored| stored.trim() == fingerprint)
}

/// Delete the flat `<stem>_sbsar_*.png` copies written by the old layout.
fn clear_legacy_sbsar_maps(thumb_dir: &Path, file_stem: &str) {
    let prefix = format!("{file_stem}_sbsar_");
    let Ok(entries) = std::fs::read_dir(thumb_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with(&prefix) && name.ends_with(".png") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Maps already on disk when the sidecar says they match the current source.
fn cached_sbsar_maps(
    thumb_dir: &Path,
    file_stem: &str,
    fingerprint: Option<&str>,
) -> Option<Vec<(String, String)>> {
    let fingerprint = fingerprint?;
    if !maps_are_current(thumb_dir, file_stem, fingerprint) {
        return None;
    }
    let existing = existing_sbsar_maps(thumb_dir, file_stem);
    (!existing.is_empty()).then_some(existing)
}

/// Start each render from an empty output directory so a previous partial
/// render cannot contribute stale surfaces.
async fn prepare_sbsar_output(out_dir: &Path) -> Option<()> {
    let _ = tokio::fs::remove_dir_all(out_dir).await;
    tokio::fs::create_dir_all(out_dir).await.ok()?;
    Some(())
}

/// Run the native renderer. The helper writes PNGs incrementally into
/// `out_dir`, so a timeout still leaves whatever finished.
async fn run_sbsar_renderer(renderer: &Path, source: &Path, out_dir: &Path) -> bool {
    let Some(renderer) = renderer.to_str() else {
        return false;
    };
    let Ok(mut child) = super::spawn_command(renderer)
        .arg(source)
        .arg(out_dir)
        .kill_on_drop(true)
        .spawn()
    else {
        return false;
    };

    matches!(
        tokio::time::timeout(SBSAR_RENDER_TIMEOUT, child.wait()).await,
        Ok(Ok(status)) if status.success()
    )
}

/// Every rendered PNG in the SBSAR output folder that maps to a PBR slot,
/// published as `(slot, library-relative path)`. The folder itself is the
/// library copy, so no second file is written.
fn collect_sbsar_maps(out_dir: &Path, file_stem: &str) -> Vec<(String, String)> {
    let folder = format!("{file_stem}_sbsar");
    let Ok(entries) = std::fs::read_dir(out_dir) else {
        return Vec::new();
    };

    let mut maps: Vec<(String, usize, String)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let is_png = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("png"));
            if !is_png {
                return None;
            }

            // The helper names every PNG after the output's real identifier.
            let name = path.file_name()?.to_str()?;
            let identifier = path.file_stem()?.to_str()?.to_ascii_lowercase();
            let key = sbsar_map_key(&identifier)?;
            let rank = sbsar_map_rank(key, &identifier);
            Some((key.to_string(), rank, format!(".polystash/thumbs/{folder}/{name}")))
        })
        .collect();

    // Best-ranked identifier per slot, then path so the result stays stable.
    maps.sort_by(|a, b| (&a.0, a.1, &a.2).cmp(&(&b.0, b.1, &b.2)));
    maps.dedup_by(|a, b| a.0 == b.0);
    maps.into_iter()
        .map(|(key, _, path)| (key, path))
        .collect()
}

/// Render the PBR maps for an SBSAR, or return the ones already on disk when
/// they were rendered from the current source file.
pub(crate) async fn render_sbsar_maps(
    source: &Path,
    file_stem: &str,
    thumb_dir: &Path,
) -> Option<Vec<(String, String)>> {
    // Migrate libraries written by the old flat-copy layout even when the
    // cached maps are already current.
    clear_legacy_sbsar_maps(thumb_dir, file_stem);

    // Cheap freshness check: one `metadata` call plus a small sidecar read.
    let fingerprint = std::fs::metadata(source)
        .ok()
        .and_then(|meta| source_fingerprint(&meta));

    if let Some(maps) = cached_sbsar_maps(thumb_dir, file_stem, fingerprint.as_deref()) {
        return Some(maps);
    }

    let renderer = sbsar_renderer_exe()?;
    let out_dir = thumb_dir.join(format!("{file_stem}_sbsar"));

    let Ok(_render_slot) = sbsar_render_slots().acquire().await else {
        return None;
    };
    prepare_sbsar_output(&out_dir).await?;

    let success = run_sbsar_renderer(&renderer, source, &out_dir).await;
    let maps = collect_sbsar_maps(&out_dir, file_stem);
    if maps.is_empty() {
        return None;
    }

    // Written last: a crash mid-render leaves no valid stamp and re-renders.
    if success {
        if let Some(fingerprint) = fingerprint {
            let _ = tokio::fs::write(sbsar_stamp_path(thumb_dir, file_stem), fingerprint).await;
        }
    }
    Some(maps)
}

#[cfg(test)]
mod tests {
    use super::{
        extract_3mf_thumb, extract_unitypackage_thumb, extract_zip_preview, sbsar_map_key,
        sbsar_map_rank,
    };
    use std::io::{Cursor, Write};
    use std::path::{Path, PathBuf};

    /// A fresh, empty temp directory for one test.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("polystash_archive_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A solid-colour PNG, so the decoded thumbnail's colour identifies it.
    fn png(size: u32, color: [u8; 3]) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(size, size, image::Rgb(color));
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    /// Write a stored (uncompressed) zip with one entry per `(name, payload)`.
    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let mut writer = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, payload) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(payload).unwrap();
        }
        writer.finish().unwrap();
    }

    /// Centre pixel of the written thumbnail, clear of any resampling edge.
    fn pixel(path: &Path) -> image::Rgba<u8> {
        let img = image::open(path).unwrap().to_rgba8();
        img.get_pixel(img.width() / 2, img.height() / 2).to_owned()
    }

    /// True when the thumbnail is predominantly blue rather than red.
    fn is_blue(path: &Path) -> bool {
        let rgba = pixel(path);
        rgba[2] > rgba[0]
    }

    /// Extract the thumbnail of a zip built from `entries`, reporting whether it
    /// is predominantly blue.
    fn thumb_is_blue(
        name: &str,
        extract: fn(&Path, &Path) -> anyhow::Result<()>,
        entries: &[(&str, &[u8])],
    ) -> bool {
        let dir = temp_dir(name);
        let source = dir.join("input.zip");
        let output = dir.join("thumb.png");
        write_zip(&source, entries);
        extract(&source, &output).unwrap();

        let blue = is_blue(&output);
        let _ = std::fs::remove_dir_all(&dir);
        blue
    }

    /// A preview-named entry wins over a much larger generic image.
    #[test]
    fn zip_preview_prefers_a_preview_name_over_size() {
        let big = png(64, [255, 0, 0]);
        let small = png(2, [0, 0, 255]);
        let entries: [(&str, &[u8]); 2] = [("model.png", &big), ("preview.png", &small)];
        assert!(thumb_is_blue("keyword", extract_zip_preview, &entries));
    }

    /// Without a preview keyword the largest image wins.
    #[test]
    fn zip_preview_falls_back_to_the_largest_image() {
        let small = png(2, [0, 0, 255]);
        let big = png(64, [255, 0, 0]);
        let entries: [(&str, &[u8]); 2] = [("a.png", &small), ("b.png", &big)];
        assert!(!thumb_is_blue("size", extract_zip_preview, &entries));
    }

    /// `.3mf` prefers the OPC thumbnail part over a nicer-named entry.
    #[test]
    fn three_mf_prefers_the_opc_thumbnail_part() {
        let model: &[u8] = b"<model/>";
        let big = png(64, [255, 0, 0]);
        let small = png(2, [0, 0, 255]);
        let entries: [(&str, &[u8]); 3] = [
            ("3D/3dmodel.model", model),
            ("preview.png", &big),
            ("Metadata/thumbnail.png", &small),
        ];
        assert!(thumb_is_blue("3mf", extract_3mf_thumb, &entries));
    }

    /// A tarball `.unitypackage` still yields the preview embedded in its prefix.
    #[test]
    fn unitypackage_falls_back_to_the_embedded_prefix() {
        let dir = temp_dir("unity");
        let source = dir.join("package.unitypackage");
        let output = dir.join("thumb.png");
        std::fs::write(&source, png(4, [0, 0, 255])).unwrap();

        extract_unitypackage_thumb(&source, &output).unwrap();
        assert!(is_blue(&output));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An archive holding no image returns an error instead of a blank thumb.
    #[test]
    fn archive_without_images_is_an_error() {
        let dir = temp_dir("empty");
        let source = dir.join("scene.cuap");
        let output = dir.join("thumb.png");
        let payload: &[u8] = b"no image here";
        write_zip(&source, &[("scene.bin", payload)]);

        assert!(extract_zip_preview(&source, &output).is_err());
        assert!(!output.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Preview keywords rank ahead of generic names, best keyword first.
    #[test]
    fn preview_name_rank_orders_keywords() {
        let ranked = ["preview.png", "thumbnail.png", "thumb.png", "icon.png"];
        let ranks: Vec<usize> = ranked
            .iter()
            .map(|name| super::preview_name_rank(name))
            .collect();
        assert!(ranks.windows(2).all(|pair| pair[0] < pair[1]), "{ranks:?}");
        assert!(ranks[3] < super::preview_name_rank("model.png"));
    }

    /// `basecolor` is the canonical name, so it must win the slot.
    #[test]
    fn basecolor_outranks_diffuse() {
        let basecolor = sbsar_map_rank("baseColor", "basecolor");
        let diffuse = sbsar_map_rank("baseColor", "diffuse");
        assert!(basecolor < diffuse);
    }

    /// `albedo` and unknown variants both lose to `basecolor` but beat `diffuse`.
    #[test]
    fn albedo_and_unknown_names_beat_diffuse() {
        let diffuse = sbsar_map_rank("baseColor", "diffuse");
        assert!(sbsar_map_rank("baseColor", "albedo") < diffuse);
        assert!(sbsar_map_rank("baseColor", "base_color_v2") < diffuse);
    }

    /// Metallic canonical name outranks variants.
    #[test]
    fn metallic_outranks_variants() {
        assert!(sbsar_map_rank("metallic", "metallic") < sbsar_map_rank("metallic", "metalness"));
        assert!(sbsar_map_rank("metallic", "metalness") < sbsar_map_rank("metallic", "metal"));
    }

    /// Height canonical name outranks displacement and abbreviation variants.
    #[test]
    fn height_outranks_variants() {
        assert!(sbsar_map_rank("height", "height") < sbsar_map_rank("height", "displacement"));
        assert!(sbsar_map_rank("height", "displacement") < sbsar_map_rank("height", "displace"));
        assert!(sbsar_map_rank("height", "displace") < sbsar_map_rank("height", "disp"));
    }

    /// Ambient occlusion canonical name outranks abbreviation and generic occlusion.
    #[test]
    fn ambient_occlusion_outranks_variants() {
        assert!(sbsar_map_rank("ambientOcclusion", "ambientocclusion") < sbsar_map_rank("ambientOcclusion", "ao"));
        assert!(sbsar_map_rank("ambientOcclusion", "ao") < sbsar_map_rank("ambientOcclusion", "occlusion"));
    }

    /// Opacity canonical name outranks alpha and transparency variants.
    #[test]
    fn opacity_outranks_variants() {
        assert!(sbsar_map_rank("opacity", "opacity") < sbsar_map_rank("opacity", "alpha"));
        assert!(sbsar_map_rank("opacity", "alpha") < sbsar_map_rank("opacity", "transparency"));
        assert!(sbsar_map_rank("opacity", "transparency") < sbsar_map_rank("opacity", "opacitymask"));
    }

    /// Roughness canonical name outranks abbreviated `rough`.
    #[test]
    fn roughness_outranks_rough() {
        assert!(sbsar_map_rank("roughness", "roughness") < sbsar_map_rank("roughness", "rough"));
    }

    /// Normal maps outrank greyscale bump fallbacks.
    #[test]
    fn normal_outranks_bump() {
        assert!(sbsar_map_rank("normal", "normal") < sbsar_map_rank("normal", "bump"));
    }

    /// Glossiness is the inverse of roughness and must never map to the roughness slot.
    #[test]
    fn glossiness_does_not_map_to_roughness() {
        assert_eq!(None, sbsar_map_key("glossiness"));
        assert_eq!(None, sbsar_map_key("gloss"));
    }

    /// Procedural utility masks (e.g. vein masks, dirt masks, pattern masks)
    /// must never map to opacity or any other PBR channel.
    #[test]
    fn utility_masks_do_not_map_to_opacity_or_other_slots() {
        assert_eq!(None, sbsar_map_key("mask"));
        assert_eq!(None, sbsar_map_key("marble_mask"));
        assert_eq!(None, sbsar_map_key("vein_mask"));
        assert_eq!(None, sbsar_map_key("veins_mask"));
        assert_eq!(None, sbsar_map_key("dirt_mask"));
        assert_eq!(None, sbsar_map_key("pattern_mask"));
        assert_eq!(None, sbsar_map_key("color_mask"));
        assert_eq!(None, sbsar_map_key("roughness_mask"));
        assert_eq!(None, sbsar_map_key("ao_mask"));
    }

    /// The slot mapping itself: `diffuse` is still published as `baseColor`.
    #[test]
    fn diffuse_maps_to_basecolor() {
        assert_eq!(Some("baseColor"), sbsar_map_key("diffuse"));
    }

    /// Every identifier the guide lists lands in its canonical PBR slot.
    #[test]
    fn maps_every_pbr_slot_variant() {
        let cases = [
            ("Base Color", "baseColor"),
            ("base_color", "baseColor"),
            ("albedo", "baseColor"),
            ("color", "baseColor"),
            ("normal_directx", "normal"),
            ("normal_opengl", "normal"),
            ("bump", "normal"),
            ("roughness", "roughness"),
            ("rough", "roughness"),
            ("metallic", "metallic"),
            ("metalness", "metallic"),
            ("metal", "metallic"),
            ("height", "height"),
            ("displacement", "height"),
            ("displace", "height"),
            ("disp", "height"),
            ("ambient_occlusion", "ambientOcclusion"),
            ("ao", "ambientOcclusion"),
            ("occlusion", "ambientOcclusion"),
            ("opacity", "opacity"),
            ("alpha", "opacity"),
            ("transparency", "opacity"),
            ("opacity_mask", "opacity"),
            ("alpha_mask", "opacity"),
        ];
        for (identifier, slot) in cases {
            assert_eq!(Some(slot), sbsar_map_key(identifier), "{identifier}");
        }
    }

    /// When both roughness and glossiness outputs are present on disk, roughness
    /// must be selected and glossiness must be completely ignored.
    #[test]
    fn collect_sbsar_maps_picks_roughness_over_glossiness() {
        let temp_dir = std::env::temp_dir().join(format!("sbsar_test_{}", std::time::SystemTime::now().elapsed().unwrap().as_nanos()));
        std::fs::create_dir_all(&temp_dir).unwrap();

        std::fs::write(temp_dir.join("wood_basecolor.png"), b"").unwrap();
        std::fs::write(temp_dir.join("wood_diffuse.png"), b"").unwrap();
        std::fs::write(temp_dir.join("wood_roughness.png"), b"").unwrap();
        std::fs::write(temp_dir.join("wood_glossiness.png"), b"").unwrap();
        std::fs::write(temp_dir.join("wood_normal.png"), b"").unwrap();
        std::fs::write(temp_dir.join("wood_bump.png"), b"").unwrap();

        let maps = super::collect_sbsar_maps(&temp_dir, "wood");
        let map_dict: std::collections::HashMap<String, String> = maps.into_iter().collect();

        assert_eq!(map_dict.get("baseColor").unwrap(), ".polystash/thumbs/wood_sbsar/wood_basecolor.png");
        assert_eq!(map_dict.get("roughness").unwrap(), ".polystash/thumbs/wood_sbsar/wood_roughness.png");
        assert_eq!(map_dict.get("normal").unwrap(), ".polystash/thumbs/wood_sbsar/wood_normal.png");
        assert!(!map_dict.values().any(|path| path.contains("glossiness")));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    /// Solid materials with utility masks (like marble vein masks) must not map
    /// the mask to opacity or any other slot.
    #[test]
    fn collect_sbsar_maps_ignores_utility_masks() {
        let temp_dir = std::env::temp_dir().join(format!("sbsar_mask_test_{}", std::time::SystemTime::now().elapsed().unwrap().as_nanos()));
        std::fs::create_dir_all(&temp_dir).unwrap();

        std::fs::write(temp_dir.join("marble_basecolor.png"), b"").unwrap();
        std::fs::write(temp_dir.join("marble_roughness.png"), b"").unwrap();
        std::fs::write(temp_dir.join("marble_normal.png"), b"").unwrap();
        std::fs::write(temp_dir.join("marble_height.png"), b"").unwrap();
        std::fs::write(temp_dir.join("marble_mask.png"), b"").unwrap();

        let maps = super::collect_sbsar_maps(&temp_dir, "marble");
        let map_dict: std::collections::HashMap<String, String> = maps.into_iter().collect();

        assert_eq!(map_dict.get("baseColor").unwrap(), ".polystash/thumbs/marble_sbsar/marble_basecolor.png");
        assert_eq!(map_dict.get("roughness").unwrap(), ".polystash/thumbs/marble_sbsar/marble_roughness.png");
        assert_eq!(map_dict.get("normal").unwrap(), ".polystash/thumbs/marble_sbsar/marble_normal.png");
        assert_eq!(map_dict.get("height").unwrap(), ".polystash/thumbs/marble_sbsar/marble_height.png");
        assert_eq!(None, map_dict.get("opacity"));
        assert!(!map_dict.values().any(|path| path.contains("mask")));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
