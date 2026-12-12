# Format support v0.1.8 — feature contract

Source of truth: `/workspaces/Tools for AI/FORMATS_THUMBNAIL_CATEGORIZATION.md`
(4 categories). This contract turns that document into code. Where the document
and this contract disagree, this contract wins.

## Goals (the user's three asks)

1. **Filters** — every extension in the document has a correct `AssetKind`, so the
   existing Kind filter and the card icons cover it.
2. **Player** — audio and video formats play in the details panel / QuickLook.
3. **3js viewer** — mesh formats load live in `ThreeViewer`.

Category 4 stays **icon-only** (no thumbnail, no live preview), exactly as the
document says.

## 1. Extension → kind map (binding; both sides must match)

New `AssetKind::Audio` / `'audio'` is added.

| Kind | Extensions |
|---|---|
| `3d_model` | `mb` `ma` `uasset` `lxo` `pln` `pla` `gsm` `rte` `rft` `sldprt` `sldasm` `ipt` `iam` `bip` `ksp` `d5a` `zprj` `unitypackage` `cuap` `atl` `aof` `atlo` `3mf` `lwo` `ifc` `step` `stp` `iges` `igs` `bvh` `pcd` `las` `laz` |
| `material` | `skm` |
| `texture` | `arw` `tx` |
| `video` | `wmv` `flv` `f4v` `mpeg` `mpg` `mp2` `mpe` `mpv` `m2v` `3gp` `vob` `ogv` `rm` `amv` |
| `audio` | `mp3` `m4a` `flac` `wav` `aiff` `alac` `aac` `wma` `ogg` |
| `image` | `eps` |
| `other` | `zip` `tm` `udatasmith` `ls` `lsf` `ls8` `ls9` `ls10` `ls11` `ls12` `d5scene` `d5p` `vantage` `ztl` `zpr` `spp` `tbscene` `tbmat` `unity` `prefab` `hip` `hipnc` `hiplc` `hda` `otl` `bgeo` `sc` `vwx` `val` `vrmesh` `cgeo` `vrscene` `ass` `orbx` `octprx` `rs` `mtl` `mtlx` `rmtl` `sbsprs` `xsh` `renv` `uproject` `dyf` `dyn` `ini` `sat` `lw` `mib` `f4p` `py` `ms` `mse` `mcr` `mzp` `mel` `gh` `ghuser` `rb` `rbs` `csc` `csr` |

Existing mappings stay as they are (`zbr` remains `3d_model` + no-preview; `abc`,
`x3d`, `sbs`, `mdl`, `mat`, `usd` unchanged).

`sc` stands for `.bgeo.sc`. It is an `other` icon-only format.

## 2. Preview routing (binding)

`apps/desktop/src/lib/previewRouting.ts` gains:

```ts
export const AUDIO_EXTENSIONS = new Set([...]);   // the audio row above
export const VIEWER_EXTENSIONS = new Set([...]);  // 3mf lwo bvh pcd ifc step stp iges igs las laz
```

`resolvePreview` order (first match wins):

1. `resolveAudio` — `AUDIO_EXTENSIONS` → `{ type: 'audio', path, extension }`
2. `resolveVideo` — unchanged, plus the new video extensions
3. `resolveNoPreview` — Category 4 + the existing no-preview set → placeholder
4. `resolveUsd` — unchanged
5. `resolveViewer` — `VIEWER_EXTENSIONS` → `{ type: 'model', path, extension }`
6. `resolveEnvironment` / `resolveGpuTexture` — unchanged
7. `resolveThumbnail` → thumbnail gallery
8. `resolveFallback` → placeholder

`PreviewView` gains `{ type: 'audio'; path: string; extension: string }`.

## 3. Backend — OpenCode owns these files

### 3.1 Classification
- `src/models.rs`: add `AssetKind::Audio` with `as_str() == "audio"`, and extend
  `from_extension` with the table in §1.
- `src/watcher.rs`: the indexed-extension allow-list must accept every extension in
  §1 (it currently hardcodes a list).

### 3.2 Thumbnail extraction (`src/preview/`)
New module `src/preview/embedded2.rs` is NOT wanted — extend the existing modules:

- `src/preview/ole.rs` — generalise `extract_ole_thumb` into a stream-candidate
  scanner and use it for `max rvt rfa rte rft sldprt sldasm ipt iam pln pla gsm`.
  OLE thumbnail streams are tried in this order: `PreviewImage`, `Preview`,
  `Thumbnail`, `Thumbnails`, then any stream whose decoded payload is a plausible
  image (reuse `decode_embedded_image`).
- `src/preview/archive.rs` — add `extract_zip_preview(source, output)`: open with the
  `zip` crate, pick the best image entry by name (`preview`, `thumbnail`, `thumb`,
  `cover`, `render`, `icon`) then by size, decode, `save_thumb`. Use for
  `ksp d5a zprj unitypackage cuap zip 3mf`. `.3mf` prefers `/Metadata/thumbnail.png`
  per the OPC spec, falling back to the same name heuristic.
- `src/preview/iff.rs` (NEW) — IFF chunk scanner: walk `FORM`/`LIST` chunks, find
  `THMB` (RGBA or uint8 triplet) and `ICON`, decode to an image. Use for
  `mb ma lxo lwo`.
- `src/preview/audio.rs` (NEW) — embedded artwork: ID3v2 `APIC` (`mp3`), MP4 `covr`
  atom (`m4a`), FLAC `METADATA_BLOCK_PICTURE`. Plus `waveform_thumb(source, output)`
  using `ffmpeg -filter_complex showwavespic` for `wav aiff alac aac wma ogg mp2`
  and for audio formats whose embedded art is absent.
- `src/preview/raster.rs` — route `arw` and `tx` through ffmpeg (`ffmpeg -i src -vf
  scale=512:512 <out>`), because the `image` crate cannot decode camera RAW or
  Arnold's tiled TIFF.
- `src/preview/psd.rs`-style EPS: add `extract_eps_thumb` in a new `src/preview/eps.rs`
  reading the TIFF preview at the EPS header offset (little-endian `II*\0` /
  big-endian `MM\0*` after the `%!PS-Adobe` banner), else the WMF/PICT fallback →
  otherwise no thumbnail.

`generate_embedded_thumbnail` dispatches the new formats; `generate_thumbnail`
routes audio to `audio::thumbnail` (embedded art, else waveform).

Hard rule: **every extractor fails soft** — `Err` is caught by
`complete_with_extraction`, which completes the job with no thumbnail. Never let a
new format stall the queue.

### 3.3 No new Rust dependency.

## 4. Frontend — Antigravity owns these files

### 4.1 Kinds & filters
- `src/types/index.ts`: add `'audio'` to `AssetKind`, add every §1 extension to
  `EXTENSION_KIND_MAP`.
- Icon coverage: `AssetCard`, `PlaceholderView`, `FilterBar` and the kind-icon
  helper must resolve an icon for `audio` (reuse the existing video/asset glyph if
  no dedicated one exists — do not add an icon font).

### 4.2 Viewer loaders — `src/components/DetailPanel/ThreeModelLoaders.tsx`
Add model components using the installed `three@0.167` examples (verify each path
in `node_modules/three/examples/jsm/loaders/` before use):
`ThreeMfModel` (`3MFLoader`), `LwoModel` (`LWOLoader`), `BvhModel` (`BVHLoader`),
`PcdModel` (`PCDLoader`).
- `MESH_EXTENSIONS` in `ThreeViewer.tsx` gains `3mf lwo bvh pcd`.
- Backend `MESH_EXTENSIONS` in `src/preview/mod.rs` gains the same four so the
  backend emits no thumbnail for them.
- Loaders are lazy: wrap each in `React.lazy` + `Suspense` so the initial bundle
  does not grow by the full loader code.

### 4.3 Audio player
- New `src/components/DetailPanel/AudioPreviewPlayer.tsx`: `<audio>` element with
  play/pause, seek bar, time readout, and the waveform/art image as the background.
  Reuse `convertFileSrc`. Match `VideoPreviewPlayer`'s props/style shape.
- `DetailPreviewArea` renders it for `{ type: 'audio' }`.

### 4.4 Video player
- Extend `VIDEO_EXTENSIONS` with the §1 video row.
- Chromium cannot play `wmv flv f4v rm vob m2v mpv mpe amv`; for those the player
  shows the extracted poster frame plus a "format not playable in-app" note instead
  of a dead `<video>`. Keep the playable set as-is otherwise.

### 4.5 Heavy 3D formats — do these LAST
`ifc step stp iges igs las laz` need libraries that are not installed. The source
document names the approach, so follow it:
- `web-ifc` for `.ifc`
- `occt-import-js` for `.step/.stp/.iges/.igs`
- `.las` is a plain binary point-cloud format: parse it directly (no dependency).
  `.laz` is LZ-compressed; use `laz-perf` if it installs cleanly, otherwise ship
  `.las` support and leave `.laz` icon-only — say so in the report.

These add WASM to the bundle and change `package.json` + `pnpm-lock.yaml`. Install
with `pnpm --filter @polystash/desktop add <pkg>` and keep the lockfile in the same
commit as the loader. Report the installed sizes.

## 5. Hard rules

- No new npm/Rust dependency without the user's OK (see §4.5).
- Do not run `git`/`gh`; do not commit. Do not run `cargo` or `vite build` on this
  VM (CI-only); `tsc --noEmit`, `eslint --max-warnings 0` and
  `node --test apps/desktop/src/components/TagForge/*.test.ts` are the local gate.
- Keep Code Health 10.0: run `pre_commit_code_health_safeguard` after every round.
- Fail soft everywhere: an unreadable file yields no thumbnail, never a stalled job.
- No product/brand names other than PolyStash.

## 6. Acceptance

- [ ] Every extension in §1 resolves to the stated kind in both TS and Rust.
- [ ] Category 4 renders an icon card with no preview and no stalled job.
- [ ] Audio plays in the details panel; video extensions resolve to the player or
      the poster fallback.
- [ ] `3mf lwo bvh pcd` load live in `ThreeViewer`.
- [ ] New Category 1/2 formats produce a thumbnail where the container actually
      carries one (verify against a real sample, not synthetically).
- [ ] `tsc --noEmit` clean, `eslint --max-warnings 0` clean, CodeScene gate passed.
