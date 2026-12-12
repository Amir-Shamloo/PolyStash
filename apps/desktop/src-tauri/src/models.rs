use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Library {
    pub id: String,
    pub name: String,
    #[serde(rename = "rootPaths")]
    pub root_paths: Vec<String>,
    #[serde(rename = "createdAt")]
    pub created_at: i64,
    #[serde(rename = "assetCount")]
    pub asset_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    Model3d,
    Material,
    Texture,
    Hdri,
    Ies,
    Video,
    Audio,
    Image,
    Document,
    Other,
}

impl AssetKind {
    pub fn from_extension(ext: &str) -> Self {
        match ext.to_lowercase().as_str() {
            "fbx" | "obj" | "3ds" | "dae" | "gltf" | "glb" | "skp" | "blend"
            | "c4d" | "3dm" | "rfa" | "rvt" | "dwg" | "dxf" | "stl" | "usd" | "usda" | "usdc" | "usdz" | "max"
            | "ply" | "x3d" | "wrl" | "zbr" => AssetKind::Model3d,

            // formats-v018.md §1 — 3D & CAD
            "mb" | "ma" | "uasset" | "lxo" | "pln" | "pla" | "gsm" | "rte" | "rft"
            | "sldprt" | "sldasm" | "ipt" | "iam" | "bip" | "ksp" | "d5a" | "zprj"
            | "unitypackage" | "cuap" | "atl" | "aof" | "atlo" | "3mf" | "lwo"
            | "ifc" | "step" | "stp" | "iges" | "igs" | "bvh" | "pcd" | "las" | "laz" => AssetKind::Model3d,

            "mat" | "vrmat" | "sbsar" | "sbs" | "mdl" => AssetKind::Material,
            "skm" => AssetKind::Material,

            "jpg" | "jpeg" | "png" | "tga" | "tif" | "tiff" | "bmp" | "dds"
            | "ktx" | "ktx2" | "webp" | "avif" => AssetKind::Texture,
            "arw" | "tx" => AssetKind::Texture,

            "hdr" | "exr" | "hdri" => AssetKind::Hdri,

            "ies" | "ldt" => AssetKind::Ies,

            "mp4" | "mov" | "avi" | "mkv" | "webm" | "m4v" => AssetKind::Video,
            "wmv" | "flv" | "f4v" | "mpeg" | "mpg" | "mp2" | "mpe" | "mpv" | "m2v"
            | "3gp" | "vob" | "ogv" | "rm" | "amv" => AssetKind::Video,

            "mp3" | "m4a" | "flac" | "wav" | "aiff" | "alac" | "aac" | "wma" | "ogg" => AssetKind::Audio,

            "psd" | "psb" | "ai" | "svg" | "gif" => AssetKind::Image,
            "eps" => AssetKind::Image,

            "pdf" | "txt" | "md" | "rtf" | "docx" => AssetKind::Document,

            // Category 4 (icon-only) formats — ztl, zpr, zip, ls*, hip, py, … — land here.
            _ => AssetKind::Other,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            AssetKind::Model3d   => "3d_model",
            AssetKind::Material  => "material",
            AssetKind::Texture   => "texture",
            AssetKind::Hdri      => "hdri",
            AssetKind::Ies       => "ies",
            AssetKind::Video     => "video",
            AssetKind::Audio     => "audio",
            AssetKind::Image     => "image",
            AssetKind::Document  => "document",
            AssetKind::Other     => "other",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        match s {
            "3d_model"  => AssetKind::Model3d,
            "material"  => AssetKind::Material,
            "texture"   => AssetKind::Texture,
            "hdri"      => AssetKind::Hdri,
            "ies"       => AssetKind::Ies,
            "video"     => AssetKind::Video,
            "audio"     => AssetKind::Audio,
            "image"     => AssetKind::Image,
            "document"  => AssetKind::Document,
            _           => AssetKind::Other,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Asset {
    pub id: String,
    #[serde(rename = "filePath")]
    pub file_path: String,
    #[serde(rename = "fileName")]
    pub file_name: String,
    pub extension: String,
    pub kind: String,
    #[serde(rename = "sizeBytes")]
    pub size_bytes: i64,
    #[serde(rename = "modifiedAt")]
    pub modified_at: i64,
    #[serde(rename = "indexedAt")]
    pub indexed_at: i64,
    pub rating: i64,
    #[serde(rename = "colorLabel")]
    pub color_label: String,
    #[serde(rename = "isFavorite", default)]
    pub is_favorite: bool,
    pub description: String,
    pub tags: Vec<String>,
    pub collections: Vec<String>,
    #[serde(rename = "thumbnailPath")]
    pub thumbnail_path: Option<String>,
    #[serde(rename = "previewStatus")]
    pub preview_status: String,
    pub metadata: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tag {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
    #[serde(rename = "parentId")]
    pub parent_id: Option<String>,
    #[serde(rename = "iconId")]
    pub icon_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TagDraft {
    pub id: String,
    pub name: String,
    #[serde(rename = "parentId")]
    pub parent_id: Option<String>,
    pub color: Option<String>,
    #[serde(rename = "iconId")]
    pub icon_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TagPatch {
    #[serde(rename = "parentId", default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(rename = "iconId", default)]
    pub icon_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Collection {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(rename = "parentId")]
    pub parent_id: Option<String>,
    #[serde(rename = "assetIds")]
    pub asset_ids: Vec<String>,
    #[serde(rename = "createdAt")]
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewJob {
    pub id: String,
    #[serde(rename = "assetId")]
    pub asset_id: String,
    pub status: String,
    pub progress: Option<i64>,
    #[serde(rename = "errorMessage")]
    pub error_message: Option<String>,
    #[serde(rename = "createdAt")]
    pub created_at: i64,
}

// ── Command payload types ──────────────────────────────────────────────────
#[derive(Debug, Deserialize)]
pub struct AddLibraryPayload {
    pub name: String,
    #[serde(rename = "rootPaths")]
    pub root_paths: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct SearchPayload {
    pub query: SearchQuery,
    pub page: i64,
    #[serde(rename = "pageSize")]
    pub page_size: i64,
}

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    pub text: String,
    pub filter: FilterSpec,
    pub sort: SortSpec,
    #[serde(rename = "libraryId")]
    pub library_id: Option<String>,
    #[serde(rename = "libraryIds")]
    pub library_ids: Option<Vec<String>>,
    #[serde(rename = "collectionId")]
    pub collection_id: Option<String>,
    #[serde(rename = "includeSubcollections")]
    pub include_subcollections: Option<bool>,
}

#[derive(Debug, Deserialize, Default, Clone)]
pub struct FilterSpec {
    pub kinds: Option<Vec<String>>,
    pub tags: Option<Vec<String>>,
    pub rating: Option<RatingRange>,
    #[serde(rename = "colorLabels")]
    pub color_labels: Option<Vec<String>>,
    pub extensions: Option<Vec<String>>,
    pub unorganized: Option<bool>,
    #[serde(rename = "isFavorite")]
    pub is_favorite: Option<bool>,
    #[serde(rename = "dateRange")]
    pub date_range: Option<DateRange>,
    #[serde(rename = "sizeRange")]
    pub size_range: Option<SizeRange>,
    #[serde(rename = "previewStatus")]
    pub preview_status: Option<String>,
    pub directory: Option<String>,
    #[serde(rename = "directoryPrefix")]
    pub directory_prefix: Option<String>,
    #[serde(rename = "namePrefix")]
    pub name_prefix: Option<String>,
    #[serde(rename = "nameSuffix")]
    pub name_suffix: Option<String>,
    #[serde(rename = "tagLogic")]
    pub tag_logic: Option<String>,
    #[serde(rename = "collectionId")]
    pub collection_id: Option<String>,
    #[serde(rename = "collectionIds")]
    pub collection_ids: Option<Vec<String>>,
    #[serde(rename = "collectionLogic")]
    pub collection_logic: Option<String>,
    #[serde(rename = "includeSubcollections")]
    pub include_subcollections: Option<bool>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct DateRange {
    pub from: Option<i64>,
    pub to: Option<i64>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct SizeRange {
    pub min: Option<i64>,
    pub max: Option<i64>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct RatingRange {
    pub min: i64,
    pub max: i64,
}

#[derive(Debug, Deserialize)]
pub struct SortSpec {
    pub field: String,
    pub order: String,
}

#[derive(Debug, Serialize)]
pub struct SearchResult {
    pub assets: Vec<Asset>,
    pub total: i64,
    pub page: i64,
    #[serde(rename = "pageSize")]
    pub page_size: i64,
}

#[derive(Debug, Deserialize)]
pub struct AssetPatch {
    pub rating: Option<i64>,
    #[serde(rename = "colorLabel")]
    pub color_label: Option<String>,
    #[serde(rename = "isFavorite")]
    pub is_favorite: Option<bool>,
    pub description: Option<String>,
    pub tags: Option<Vec<String>>,
    #[serde(rename = "thumbnailPath")]
    pub thumbnail_path: Option<String>,
    #[serde(rename = "previewStatus")]
    pub preview_status: Option<String>,
    /// Merged into the asset's existing metadata (not replaced).
    #[serde(default)]
    pub metadata: Option<HashMap<String, serde_json::Value>>,
}

#[cfg(test)]
mod tests {
    use super::AssetKind;

    fn assert_all_classify(extensions: &[&str], expected: &AssetKind) {
        for ext in extensions.iter().copied() {
            assert_eq!(
                &AssetKind::from_extension(ext),
                expected,
                "{} must classify as {}",
                ext,
                expected.as_str()
            );
        }
    }

    // formats-v018.md §1 is binding: both sides must agree on every row.
    #[test]
    fn v018_contract_rows_classify_as_declared() {
        assert_all_classify(
            &[
                "mb", "ma", "uasset", "lxo", "pln", "pla", "gsm", "rte", "rft", "sldprt",
                "sldasm", "ipt", "iam", "bip", "ksp", "d5a", "zprj", "unitypackage", "cuap",
                "atl", "aof", "atlo", "3mf", "lwo", "ifc", "step", "stp", "iges", "igs",
                "bvh", "pcd", "las", "laz",
            ],
            &AssetKind::Model3d,
        );
        assert_all_classify(&["skm"], &AssetKind::Material);
        assert_all_classify(&["arw", "tx"], &AssetKind::Texture);
        assert_all_classify(
            &[
                "wmv", "flv", "f4v", "mpeg", "mpg", "mp2", "mpe", "mpv", "m2v", "3gp", "vob",
                "ogv", "rm", "amv",
            ],
            &AssetKind::Video,
        );
        assert_all_classify(
            &["mp3", "m4a", "flac", "wav", "aiff", "alac", "aac", "wma", "ogg"],
            &AssetKind::Audio,
        );
        assert_all_classify(&["eps"], &AssetKind::Image);
        assert_all_classify(
            &[
                "zip", "tm", "udatasmith", "ls", "lsf", "ls8", "ls9", "ls10", "ls11", "ls12",
                "d5scene", "d5p", "vantage", "ztl", "zpr", "spp", "tbscene", "tbmat", "unity",
                "prefab", "hip", "hipnc", "hiplc", "hda", "otl", "bgeo", "sc", "vwx", "val",
                "vrmesh", "cgeo", "vrscene", "ass", "orbx", "octprx", "rs", "mtl", "mtlx",
                "rmtl", "sbsprs", "xsh", "renv", "uproject", "dyf", "dyn", "ini", "sat", "lw",
                "mib", "f4p", "py", "ms", "mse", "mcr", "mzp", "mel", "gh", "ghuser", "rb",
                "rbs", "csc", "csr",
            ],
            &AssetKind::Other,
        );
    }

    #[test]
    fn v018_acceptance_samples() {
        assert_eq!(AssetKind::from_extension("wav"), AssetKind::Audio);
        assert_eq!(AssetKind::from_extension("mp3"), AssetKind::Audio);
        assert_eq!(AssetKind::from_extension("step"), AssetKind::Model3d);
        assert_eq!(AssetKind::from_extension("mb"), AssetKind::Model3d);
        assert_eq!(AssetKind::from_extension("ls12"), AssetKind::Other);
    }

    #[test]
    fn audio_round_trips_through_strings() {
        assert_eq!(AssetKind::Audio.as_str(), "audio");
        assert_eq!(AssetKind::from_str("audio"), AssetKind::Audio);
    }

    /// The frontend has no `3d_model` entry for `abc` and falls back to
    /// `other`, so the stored kind must match the filter.
    #[test]
    fn abc_classifies_as_other() {
        assert_eq!(AssetKind::from_extension("abc"), AssetKind::Other);
    }

    #[test]
    fn extension_matching_is_case_insensitive() {
        assert_eq!(AssetKind::from_extension("WAV"), AssetKind::Audio);
        assert_eq!(AssetKind::from_extension("Step"), AssetKind::Model3d);
    }
}
