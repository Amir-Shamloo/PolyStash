import * as THREE from 'three';
import type { LazPerfInstance } from 'laz-perf';
import { DEFAULT_CLAY_COLOR } from './ThreeViewerUtils';

const LAS_MAGIC = [0x4c, 0x41, 0x53, 0x46] as const;
const MIN_LAS_HEADER_SIZE = 227;
const LAS_14_EXTENDED_COUNT_END = 255;
const VLR_HEADER_SIZE = 54;
const LASZIP_USER_ID = 'laszip encoded';
const LASZIP_RECORD_ID = 22204;
const MAX_LAS_POINTS = 2_000_000;

interface PointFormatSpec {
  minLength: number;
  classificationOffset: number;
  classificationMask: number;
  rgbOffset: number | null;
}

const POINT_FORMAT_SPECS: Record<number, PointFormatSpec> = {
  0: { minLength: 20, classificationOffset: 15, classificationMask: 0x1f, rgbOffset: null },
  1: { minLength: 28, classificationOffset: 15, classificationMask: 0x1f, rgbOffset: null },
  2: { minLength: 26, classificationOffset: 15, classificationMask: 0x1f, rgbOffset: 20 },
  3: { minLength: 34, classificationOffset: 15, classificationMask: 0x1f, rgbOffset: 28 },
  4: { minLength: 57, classificationOffset: 15, classificationMask: 0x1f, rgbOffset: null },
  5: { minLength: 63, classificationOffset: 15, classificationMask: 0x1f, rgbOffset: 28 },
  6: { minLength: 30, classificationOffset: 16, classificationMask: 0xff, rgbOffset: null },
  7: { minLength: 36, classificationOffset: 16, classificationMask: 0xff, rgbOffset: 30 },
  8: { minLength: 38, classificationOffset: 16, classificationMask: 0xff, rgbOffset: 30 },
  9: { minLength: 59, classificationOffset: 16, classificationMask: 0xff, rgbOffset: null },
  10: { minLength: 67, classificationOffset: 16, classificationMask: 0xff, rgbOffset: 30 },
};

const LAZ_SUPPORTED_FORMATS = new Set([0, 1, 2, 3, 6, 7, 8]);

// ASPRS standard classification palette (hex sRGB).
const ASPRS_CLASS_PALETTE: Record<number, number> = {
  0: 0xb0b7c3, // Created, never classified
  1: 0xcbd5e1, // Unclassified
  2: 0xa17c56, // Ground
  3: 0x74b857, // Low Vegetation
  4: 0x4ca64c, // Medium Vegetation
  5: 0x267339, // High Vegetation
  6: 0xd96b43, // Building
  7: 0xef4444, // Low Point (noise)
  8: 0xf59e0b, // Model Key-point
  9: 0x3b82f6, // Water
  10: 0x94a3b8, // Rail
  11: 0x64748b, // Road Surface
  13: 0xeab308, // Wire - Guard
  14: 0xfacc15, // Wire - Conductor
  15: 0xa855f7, // Transmission Tower
  17: 0x06b6d4, // Bridge Deck
};

export interface LasHeader {
  versionMajor: number;
  versionMinor: number;
  headerSize: number;
  offsetToPointData: number;
  vlrCount: number;
  isCompressed: boolean;
  pointFormat: number;
  pointRecordLength: number;
  pointCount: number;
  scaleX: number;
  scaleY: number;
  scaleZ: number;
  offsetX: number;
  offsetY: number;
  offsetZ: number;
}

interface RawOrigin {
  x: number;
  y: number;
  z: number;
  initialized: boolean;
}

interface PointCloudBuffers {
  positions: Float32Array;
  classifications: Uint8Array;
  rawRgb: Uint16Array | null;
  maxRgb: number;
  hasNonZeroClass: boolean;
  written: number;
}

interface PointReaderState {
  header: LasHeader;
  spec: PointFormatSpec;
  origin: RawOrigin;
  buffers: PointCloudBuffers;
}

interface HeaderValidationInput {
  header: LasHeader;
  byteLength: number;
}

function hasValidMagic(bytes: Uint8Array): boolean {
  return LAS_MAGIC.every((b, idx) => bytes[idx] === b);
}

interface HasExtendedPointCountInput {
  versionMajor: number;
  versionMinor: number;
  headerSize: number;
  byteLength: number;
}

function hasExtendedPointCount(input: HasExtendedPointCountInput): boolean {
  if (input.versionMajor !== 1 || input.versionMinor < 4) return false;
  return (
    input.headerSize >= LAS_14_EXTENDED_COUNT_END &&
    input.byteLength >= LAS_14_EXTENDED_COUNT_END
  );
}

interface ReadPointCountInput {
  view: DataView;
  byteLength: number;
  versionMajor: number;
  versionMinor: number;
  headerSize: number;
}

function readPointCount(input: ReadPointCountInput): number {
  const legacyCount = input.view.getUint32(107, true);
  if (
    hasExtendedPointCount({
      versionMajor: input.versionMajor,
      versionMinor: input.versionMinor,
      headerSize: input.headerSize,
      byteLength: input.byteLength,
    })
  ) {
    const extendedCount = Number(input.view.getBigUint64(247, true));
    if (extendedCount > 0) return extendedCount;
  }
  return legacyCount;
}

function sanitizeScale(value: number): number {
  return Number.isFinite(value) ? value : 1;
}

function validatePointFormat(spec: PointFormatSpec | undefined, pointFormat: number): void {
  if (!spec) {
    throw new Error(`Unsupported LAS point data record format ${pointFormat}`);
  }
}

function validatePointRecordLength(header: LasHeader, spec: PointFormatSpec): void {
  if (header.pointRecordLength < spec.minLength) {
    throw new Error(
      `Invalid LAS point record length ${header.pointRecordLength} for format ${header.pointFormat} (expected >= ${spec.minLength})`
    );
  }
}

function validatePointCount(header: LasHeader): void {
  if (header.pointCount <= 0) {
    throw new Error('LAS/LAZ file contains no points');
  }
}

function validatePointDataOffset(header: LasHeader, byteLength: number): void {
  if (header.offsetToPointData >= byteLength) {
    throw new Error('Invalid LAS/LAZ file: point data offset exceeds file size');
  }
}

function validateParsedHeader({ header, byteLength }: HeaderValidationInput): void {
  const spec = POINT_FORMAT_SPECS[header.pointFormat];
  validatePointFormat(spec, header.pointFormat);
  validatePointRecordLength(header, spec!);
  validatePointCount(header);
  validatePointDataOffset(header, byteLength);
}

export function parseLasHeader(bytes: Uint8Array): LasHeader {
  if (bytes.byteLength < MIN_LAS_HEADER_SIZE) {
    throw new Error('Invalid LAS/LAZ file: header is truncated');
  }
  if (!hasValidMagic(bytes)) {
    throw new Error('Invalid LAS/LAZ file: missing LASF signature');
  }

  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const versionMajor = view.getUint8(24);
  const versionMinor = view.getUint8(25);
  const headerSize = view.getUint16(94, true);
  const rawPointFormat = view.getUint8(104);

  const header: LasHeader = {
    versionMajor,
    versionMinor,
    headerSize,
    offsetToPointData: view.getUint32(96, true),
    vlrCount: view.getUint32(100, true),
    isCompressed: (rawPointFormat & 0x80) !== 0,
    pointFormat: rawPointFormat & 0x3f,
    pointRecordLength: view.getUint16(105, true),
    pointCount: readPointCount({
      view,
      byteLength: bytes.byteLength,
      versionMajor,
      versionMinor,
      headerSize,
    }),
    scaleX: sanitizeScale(view.getFloat64(131, true)),
    scaleY: sanitizeScale(view.getFloat64(139, true)),
    scaleZ: sanitizeScale(view.getFloat64(147, true)),
    offsetX: view.getFloat64(155, true),
    offsetY: view.getFloat64(163, true),
    offsetZ: view.getFloat64(171, true),
  };

  validateParsedHeader({ header, byteLength: bytes.byteLength });
  return header;
}

function decodeAsciiFixed(bytes: Uint8Array, start: number, maxLen: number): string {
  let end = start;
  const limit = Math.min(start + maxLen, bytes.length);
  while (end < limit && bytes[end] !== 0) {
    end++;
  }
  let out = '';
  for (let i = start; i < end; i++) {
    out += String.fromCharCode(bytes[i]);
  }
  return out;
}

export function scanLasVlrs(
  bytes: Uint8Array,
  header: LasHeader
): { hasLaszipVlr: boolean } {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let cursor = header.headerSize;
  const limit = Math.min(header.offsetToPointData, bytes.byteLength);

  for (let i = 0; i < header.vlrCount; i++) {
    if (cursor + VLR_HEADER_SIZE > limit) break;
    const userId = decodeAsciiFixed(bytes, cursor + 2, 16);
    const recordId = view.getUint16(cursor + 18, true);
    const payloadLen = view.getUint16(cursor + 20, true);
    if (userId === LASZIP_USER_ID && recordId === LASZIP_RECORD_ID) {
      return { hasLaszipVlr: true };
    }
    cursor += VLR_HEADER_SIZE + payloadLen;
  }

  return { hasLaszipVlr: false };
}

interface CreateReaderStateInput {
  header: LasHeader;
  spec: PointFormatSpec;
  outputCount: number;
  pointLength: number;
}

function createReaderState(input: CreateReaderStateInput): PointReaderState {
  const { header, spec, outputCount, pointLength } = input;
  const hasRgb = spec.rgbOffset !== null && pointLength >= spec.rgbOffset + 6;
  return {
    header,
    spec,
    origin: { x: 0, y: 0, z: 0, initialized: false },
    buffers: {
      positions: new Float32Array(outputCount * 3),
      classifications: new Uint8Array(outputCount),
      rawRgb: hasRgb ? new Uint16Array(outputCount * 3) : null,
      maxRgb: 0,
      hasNonZeroClass: false,
      written: 0,
    },
  };
}

interface WritePointRgbInput {
  view: DataView;
  recordOffset: number;
  rgbOffset: number;
  buffers: PointCloudBuffers;
  p3: number;
}

function writePointRgb(input: WritePointRgbInput): void {
  if (!input.buffers.rawRgb) return;
  const r = input.view.getUint16(input.recordOffset + input.rgbOffset, true);
  const g = input.view.getUint16(input.recordOffset + input.rgbOffset + 2, true);
  const b = input.view.getUint16(input.recordOffset + input.rgbOffset + 4, true);
  input.buffers.rawRgb[input.p3] = r;
  input.buffers.rawRgb[input.p3 + 1] = g;
  input.buffers.rawRgb[input.p3 + 2] = b;
  const localMax = Math.max(r, g, b);
  if (localMax > input.buffers.maxRgb) {
    input.buffers.maxRgb = localMax;
  }
}

interface ReadPointRecordInput {
  view: DataView;
  recordOffset: number;
  state: PointReaderState;
}

function readPointRecord(input: ReadPointRecordInput): void {
  const { view, recordOffset, state } = input;
  const { header, spec, origin, buffers } = state;
  const idx = buffers.written;
  const p3 = idx * 3;
  if (p3 + 2 >= buffers.positions.length) return;

  const rawX = view.getInt32(recordOffset, true);
  const rawY = view.getInt32(recordOffset + 4, true);
  const rawZ = view.getInt32(recordOffset + 8, true);

  // Subtract first-point raw coordinates in float64 before writing float32 to preserve precision on UTM offsets.
  if (!origin.initialized) {
    origin.x = rawX;
    origin.y = rawY;
    origin.z = rawZ;
    origin.initialized = true;
  }

  buffers.positions[p3] = (rawX - origin.x) * header.scaleX;
  buffers.positions[p3 + 1] = (rawY - origin.y) * header.scaleY;
  buffers.positions[p3 + 2] = (rawZ - origin.z) * header.scaleZ;

  const cls = view.getUint8(recordOffset + spec.classificationOffset) & spec.classificationMask;
  buffers.classifications[idx] = cls;
  if (cls !== 0) {
    buffers.hasNonZeroClass = true;
  }

  if (spec.rgbOffset !== null) {
    writePointRgb({
      view,
      recordOffset,
      rgbOffset: spec.rgbOffset,
      buffers,
      p3,
    });
  }

  buffers.written = idx + 1;
}

function buildRgbVertexColors(rawRgb: Uint16Array, count: number, maxRgb: number): Float32Array {
  const invScale = maxRgb > 255 ? 1 / 65535 : 1 / 255;
  const colors = new Float32Array(count * 3);
  const tmp = new THREE.Color();

  for (let i = 0; i < count; i++) {
    const p3 = i * 3;
    tmp.setRGB(
      rawRgb[p3] * invScale,
      rawRgb[p3 + 1] * invScale,
      rawRgb[p3 + 2] * invScale,
      THREE.SRGBColorSpace
    );
    colors[p3] = tmp.r;
    colors[p3 + 1] = tmp.g;
    colors[p3 + 2] = tmp.b;
  }

  return colors;
}

function buildClassificationVertexColors(classifications: Uint8Array, count: number): Float32Array {
  const colors = new Float32Array(count * 3);
  const tmp = new THREE.Color();

  for (let i = 0; i < count; i++) {
    const hex = ASPRS_CLASS_PALETTE[classifications[i]] ?? 0x94a3b8;
    tmp.setHex(hex, THREE.SRGBColorSpace);
    const p3 = i * 3;
    colors[p3] = tmp.r;
    colors[p3 + 1] = tmp.g;
    colors[p3 + 2] = tmp.b;
  }

  return colors;
}

function resolveColorAttribute(
  buffers: PointCloudBuffers,
  classifications: Uint8Array,
  count: number
): Float32Array | null {
  if (buffers.rawRgb && buffers.maxRgb > 0) {
    return buildRgbVertexColors(buffers.rawRgb, count, buffers.maxRgb);
  }
  if (buffers.hasNonZeroClass) {
    return buildClassificationVertexColors(classifications, count);
  }
  return null;
}

function trimBuffer<T extends Float32Array | Uint8Array>(arr: T, targetLength: number): T {
  return (arr.length === targetLength ? arr : arr.subarray(0, targetLength)) as T;
}

function buildLasPointsFromBuffers(buffers: PointCloudBuffers): THREE.Points {
  const count = buffers.written;
  if (count === 0) {
    throw new Error('LAS/LAZ file yielded zero readable points');
  }

  const positions = trimBuffer(buffers.positions, count * 3);
  const classifications = trimBuffer(buffers.classifications, count);
  const geometry = new THREE.BufferGeometry();
  geometry.setAttribute('position', new THREE.Float32BufferAttribute(positions, 3));
  geometry.setAttribute('classification', new THREE.Uint8BufferAttribute(classifications, 1));

  const colors = resolveColorAttribute(buffers, classifications, count);
  const hasVertexColors = colors !== null;
  if (colors) {
    geometry.setAttribute('color', new THREE.Float32BufferAttribute(colors, 3));
  }

  geometry.computeBoundingBox();
  geometry.computeBoundingSphere();

  const material = new THREE.PointsMaterial({
    size: 0.005,
    vertexColors: hasVertexColors,
    color: hasVertexColors ? 0xffffff : DEFAULT_CLAY_COLOR,
  });

  return new THREE.Points(geometry, material);
}

function computeSamplingStride(totalPoints: number): { stride: number; outputCount: number } {
  const stride = totalPoints > MAX_LAS_POINTS ? Math.ceil(totalPoints / MAX_LAS_POINTS) : 1;
  return { stride, outputCount: Math.ceil(totalPoints / stride) };
}

export function parseUncompressedLas(bytes: Uint8Array, header: LasHeader): THREE.Points {
  const spec = POINT_FORMAT_SPECS[header.pointFormat];
  const readablePoints = Math.floor((bytes.byteLength - header.offsetToPointData) / header.pointRecordLength);
  const totalPoints = Math.min(header.pointCount, readablePoints);
  if (totalPoints <= 0) {
    throw new Error('LAS file contains no readable point records');
  }

  const { stride, outputCount } = computeSamplingStride(totalPoints);
  const state = createReaderState({
    header,
    spec,
    outputCount,
    pointLength: header.pointRecordLength,
  });
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);

  for (let i = 0; i < totalPoints; i += stride) {
    const recordOffset = header.offsetToPointData + i * header.pointRecordLength;
    readPointRecord({ view, recordOffset, state });
  }

  return buildLasPointsFromBuffers(state.buffers);
}

export type LocateWasmFile = (file: string) => string;
type LasZipReader = InstanceType<LazPerfInstance['LASZip']>;

let sharedLazPerfPromise: Promise<LazPerfInstance> | null = null;

function resolveCreateLazPerf(mod: Record<string, unknown>): ((arg?: { locateFile?: LocateWasmFile }) => Promise<LazPerfInstance>) | null {
  if (typeof mod.createLazPerf === 'function') {
    return mod.createLazPerf as (arg?: { locateFile?: LocateWasmFile }) => Promise<LazPerfInstance>;
  }
  if (typeof mod.create === 'function') {
    return mod.create as (arg?: { locateFile?: LocateWasmFile }) => Promise<LazPerfInstance>;
  }
  const def = mod.default as Record<string, unknown> | undefined;
  if (def && typeof def.createLazPerf === 'function') {
    return def.createLazPerf as (arg?: { locateFile?: LocateWasmFile }) => Promise<LazPerfInstance>;
  }
  return null;
}

async function getSharedLazPerf(locateFile?: LocateWasmFile): Promise<LazPerfInstance> {
  if (!sharedLazPerfPromise) {
    sharedLazPerfPromise = (async () => {
      const mod = await import('laz-perf');
      const createFn = resolveCreateLazPerf(mod as unknown as Record<string, unknown>);
      if (!createFn) {
        throw new Error('Unable to initialize laz-perf WASM module');
      }
      return createFn(locateFile ? { locateFile } : undefined);
    })().catch((err) => {
      sharedLazPerfPromise = null;
      throw err;
    });
  }
  return sharedLazPerfPromise;
}

function assertValidChunkTable(bytes: Uint8Array, offsetToPointData: number): void {
  if (offsetToPointData + 8 > bytes.byteLength) {
    throw new Error('LAZ file is truncated before the chunk table offset');
  }
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const chunkTableOffset = view.getBigInt64(offsetToPointData, true);
  if (chunkTableOffset < 0n || chunkTableOffset >= BigInt(bytes.byteLength)) {
    throw new Error('LAZ file has a missing or incomplete chunk table');
  }
}

function validateLazPrerequisites(bytes: Uint8Array, header: LasHeader): void {
  const { hasLaszipVlr } = scanLasVlrs(bytes, header);
  if (!hasLaszipVlr) {
    throw new Error('LAZ file is missing the LASzip VLR header');
  }
  if (!LAZ_SUPPORTED_FORMATS.has(header.pointFormat)) {
    throw new Error(`LAZ decompression does not support point format ${header.pointFormat}`);
  }
  assertValidChunkTable(bytes, header.offsetToPointData);
}

function formatLazError(err: unknown): Error {
  if (typeof err === 'number') {
    sharedLazPerfPromise = null;
    return new Error('Failed to decompress LAZ point data');
  }
  return err instanceof Error ? err : new Error(String(err));
}

function allocateWasmBuffer(lp: LazPerfInstance, byteLength: number, label: string): number {
  const ptr = lp._malloc(byteLength);
  if (!ptr) {
    throw new Error(`Out of WASM memory allocating ${label}`);
  }
  return ptr;
}

interface DecodeLazPointsFromReaderInput {
  laszip: LasZipReader;
  lp: LazPerfInstance;
  header: LasHeader;
  pointPtr: number;
  pointLength: number;
}

function decodeLazPointsFromReader(
  input: DecodeLazPointsFromReaderInput
): THREE.Points {
  const { laszip, lp, header, pointPtr, pointLength } = input;
  const totalPoints = laszip.getCount() || header.pointCount;
  const pointFormat = laszip.getPointFormat() & 0x3f;
  const spec = POINT_FORMAT_SPECS[pointFormat] ?? POINT_FORMAT_SPECS[header.pointFormat];
  const { stride, outputCount } = computeSamplingStride(totalPoints);
  const state = createReaderState({
    header,
    spec,
    outputCount,
    pointLength,
  });

  let heapBuffer = lp.HEAPU8.buffer;
  let pointView = new DataView(heapBuffer, pointPtr, pointLength);

  for (let i = 0; i < totalPoints; i++) {
    laszip.getPoint(pointPtr);
    if (i % stride !== 0) continue;
    if (lp.HEAPU8.buffer !== heapBuffer) {
      heapBuffer = lp.HEAPU8.buffer;
      pointView = new DataView(heapBuffer, pointPtr, pointLength);
    }
    readPointRecord({ view: pointView, recordOffset: 0, state });
  }

  return buildLasPointsFromBuffers(state.buffers);
}

function extractLazFileInfo(laszip: LasZipReader, header: LasHeader): {
  totalPoints: number;
  pointLength: number;
  pointFormat: number;
  spec: PointFormatSpec;
} {
  const totalPoints = laszip.getCount() || header.pointCount;
  const pointLength = laszip.getPointLength() || header.pointRecordLength;
  const pointFormat = laszip.getPointFormat() & 0x3f;
  const spec = POINT_FORMAT_SPECS[pointFormat] ?? POINT_FORMAT_SPECS[header.pointFormat];
  return { totalPoints, pointLength, pointFormat, spec };
}

function validateLazFileInfo(info: { totalPoints: number; pointLength: number; spec: PointFormatSpec }): void {
  if (info.totalPoints <= 0 || info.pointLength < info.spec.minLength) {
    throw new Error('LAZ file contains no valid points');
  }
}

export async function decompressLazPoints(
  bytes: Uint8Array,
  header: LasHeader,
  locateFile?: LocateWasmFile
): Promise<THREE.Points> {
  validateLazPrerequisites(bytes, header);
  const lp = await getSharedLazPerf(locateFile);
  const filePtr = allocateWasmBuffer(lp, bytes.byteLength, 'LAZ file');
  lp.HEAPU8.set(bytes, filePtr);
  const laszip = new lp.LASZip();
  let pointPtr = 0;

  try {
    laszip.open(filePtr, bytes.byteLength);
    const info = extractLazFileInfo(laszip, header);
    validateLazFileInfo(info);

    pointPtr = allocateWasmBuffer(lp, info.pointLength, 'LAZ point record');
    return decodeLazPointsFromReader({
      laszip,
      lp,
      header,
      pointPtr,
      pointLength: info.pointLength,
    });
  } catch (err) {
    throw formatLazError(err);
  } finally {
    laszip.delete();
    if (pointPtr) lp._free(pointPtr);
    lp._free(filePtr);
  }
}

export async function parseLasOrLazBytes(
  bytes: Uint8Array,
  locateFile?: LocateWasmFile
): Promise<THREE.Points> {
  const header = parseLasHeader(bytes);
  if (header.isCompressed) {
    return decompressLazPoints(bytes, header, locateFile);
  }
  return parseUncompressedLas(bytes, header);
}

export async function loadLasPoints(
  safeUrl: string,
  locateFile?: LocateWasmFile
): Promise<THREE.Points> {
  const response = await fetch(safeUrl);
  if (!response.ok) {
    throw new Error(`HTTP ${response.status} loading ${safeUrl}`);
  }
  const bytes = new Uint8Array(await response.arrayBuffer());
  return parseLasOrLazBytes(bytes, locateFile);
}
