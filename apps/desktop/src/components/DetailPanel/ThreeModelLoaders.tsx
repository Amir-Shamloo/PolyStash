import {
  lazy,
  Suspense,
  useMemo,
  useEffect,
  useState,
  type ComponentType,
  type ReactNode,
} from 'react';
import { useFrame, useLoader, useThree } from '@react-three/fiber';
import { useFBX } from '@react-three/drei';
import { convertFileSrc } from '@tauri-apps/api/core';
import * as THREE from 'three';
import { GLTFLoader } from 'three/examples/jsm/loaders/GLTFLoader.js';
import { DRACOLoader } from 'three/examples/jsm/loaders/DRACOLoader.js';
import { KTX2Loader } from 'three/examples/jsm/loaders/KTX2Loader.js';
import { MeshoptDecoder } from 'three/examples/jsm/libs/meshopt_decoder.module.js';
import { OBJLoader } from 'three/examples/jsm/loaders/OBJLoader.js';
import { STLLoader } from 'three/examples/jsm/loaders/STLLoader.js';
import { ColladaLoader } from 'three/examples/jsm/loaders/ColladaLoader.js';
import { PLYLoader } from 'three/examples/jsm/loaders/PLYLoader.js';
import { TDSLoader } from 'three/examples/jsm/loaders/TDSLoader.js';
import { VRMLLoader } from 'three/examples/jsm/loaders/VRMLLoader.js';
import type { FlatMesh, IfcAPI, PlacedGeometry } from 'web-ifc';
import type { OcctBrepFace, OcctMesh, OcctModule, OcctModuleArg } from 'occt-import-js';
import {
  centerObject,
  createDefaultClayMaterial,
  ensureGeometryNormals,
  sanitizeModelMaterialsAndNormals,
} from './ThreeViewerUtils';

export type SbsarTextures = Partial<
  Record<'baseColor' | 'normal' | 'roughness' | 'metallic' | 'height' | 'ambientOcclusion' | 'opacity', string>
>;

export interface ModelLoadProps {
  url: string;
  extension?: string;
  sbsarTextures?: SbsarTextures;
  onLoaded?: (obj: THREE.Object3D) => void;
}

const DIRECT_URL_REGEX = /^(blob:|https?:|asset:)/;

export function ensureConvertedModelUrl(rawUrl: string): string {
  if (!rawUrl) return '';
  return DIRECT_URL_REGEX.test(rawUrl) ? rawUrl : convertFileSrc(rawUrl);
}

let sharedDracoLoader: DRACOLoader | null = null;
let sharedKtx2Loader: KTX2Loader | null = null;

function resolvePublicSubpath(subpath: string): string {
  const baseUrl = (typeof import.meta !== 'undefined' && import.meta.env?.BASE_URL) || '/';
  const normalizedBase = baseUrl.endsWith('/') ? baseUrl : `${baseUrl}/`;
  const cleanSub = subpath.replace(/^\/+/, '');
  return `${normalizedBase}${cleanSub}`;
}

export function createGltfLoader(renderer?: THREE.WebGLRenderer): GLTFLoader {
  if (!sharedDracoLoader) {
    sharedDracoLoader = new DRACOLoader().setDecoderPath(resolvePublicSubpath('draco/gltf/'));
  }
  if (!sharedKtx2Loader) {
    sharedKtx2Loader = new KTX2Loader().setTranscoderPath(resolvePublicSubpath('basis/'));
  }
  if (renderer) {
    sharedKtx2Loader.detectSupport(renderer);
  }
  return new GLTFLoader()
    .setDRACOLoader(sharedDracoLoader)
    .setKTX2Loader(sharedKtx2Loader)
    .setMeshoptDecoder(MeshoptDecoder);
}

function ModelObjectWrapper({
  object,
  extension,
  onLoaded,
}: {
  object: THREE.Object3D;
  extension?: string;
  onLoaded?: (obj: THREE.Object3D) => void;
}) {
  const preparedObject = useMemo(() => {
    const root = new THREE.Group();
    const cloned = object.clone(true);
    cloned.updateMatrixWorld(true);
    root.add(cloned);
    root.updateMatrixWorld(true);
    sanitizeModelMaterialsAndNormals(root, extension);
    centerObject(root);
    return root;
  }, [object, extension]);

  useEffect(() => {
    onLoaded?.(preparedObject);
  }, [preparedObject, onLoaded]);

  return <primitive object={preparedObject} />;
}

function BufferGeometryModel({
  geometry,
  onLoaded,
}: {
  geometry: THREE.BufferGeometry;
  onLoaded?: (obj: THREE.Object3D) => void;
}) {
  const mesh = useMemo(() => {
    const geom = geometry.clone();
    ensureGeometryNormals(geom);
    geom.center();
    const material = createDefaultClayMaterial();
    const m = new THREE.Mesh(geom, material);
    m.frustumCulled = false;
    return m;
  }, [geometry]);

  useEffect(() => {
    onLoaded?.(mesh);
  }, [mesh, onLoaded]);

  return <primitive object={mesh} />;
}

function normalizePathSegments(fullPath: string): string {
  const isWinDrive = /^[a-zA-Z]:\//.test(fullPath);
  const prefix = isWinDrive ? fullPath.slice(0, 2) : '';
  const rest = isWinDrive ? fullPath.slice(2) : fullPath;
  const stack: string[] = [];
  for (const part of rest.split('/')) {
    if (!part || part === '.') continue;
    if (part === '..') stack.pop();
    else stack.push(part);
  }
  return `${prefix}/${stack.join('/')}`;
}

function extractDirFromConvertedUrl(safeUrl: string): string {
  let decoded = safeUrl;
  try {
    decoded = decodeURIComponent(safeUrl);
  } catch {}
  const pathPart = decoded
    .replace(/^https?:\/\/asset\.localhost\/?/i, '')
    .replace(/^asset:\/\/localhost\/?/i, '')
    .replace(/^asset:\/+/i, '');
  const normalized = /^[a-zA-Z]:[/\\]/.test(pathPart)
    ? pathPart.replace(/\\/g, '/')
    : `/${pathPart.replace(/^\/+/, '')}`;
  const lastSlash = normalized.lastIndexOf('/');
  return lastSlash !== -1 ? normalized.slice(0, lastSlash + 1) : '';
}

interface GltfResourceItem {
  uri?: unknown;
}

function resolveCleanedUri(clean: string, baseDirPath: string): string | null {
  if (/^file:/i.test(clean)) {
    const rawFile = clean.replace(/^file:\/\/\/?/, '');
    const filePath = /^[a-zA-Z]:\//.test(rawFile) ? rawFile : `/${rawFile}`;
    return convertFileSrc(normalizePathSegments(filePath));
  }
  if (/^([a-zA-Z]:\/|\/)/.test(clean)) {
    return convertFileSrc(normalizePathSegments(clean));
  }
  if (baseDirPath) {
    return convertFileSrc(normalizePathSegments(`${baseDirPath}${clean}`));
  }
  return null;
}

function resolveGltfResourceUri(item: GltfResourceItem, baseDirPath: string): unknown {
  const { uri } = item;
  if (typeof uri !== 'string' || uri === '') return uri;
  if (/^(blob:|data:|https?:|asset:)/i.test(uri)) return uri;

  let decoded = uri;
  try {
    decoded = decodeURIComponent(uri);
  } catch {}
  return resolveCleanedUri(decoded.replace(/\\/g, '/'), baseDirPath) ?? uri;
}

/**
 * Load a .gltf JSON, rewriting buffer/image URIs that desktop exporters write
 * as absolute paths, file:/// URLs, URL-encoded paths, or ../ relative paths.
 */
export async function loadGltfResolvingUris(
  safeUrl: string,
  renderer?: THREE.WebGLRenderer
): Promise<THREE.Object3D> {
  const res = await fetch(safeUrl);
  if (!res.ok) throw new Error(`HTTP ${res.status} loading ${safeUrl}`);
  const json = await res.json();
  const base = safeUrl.replace(/\/[^/]*$/, '/');
  const baseDirPath = extractDirFromConvertedUrl(safeUrl);
  for (const b of json.buffers ?? []) b.uri = resolveGltfResourceUri(b, baseDirPath);
  for (const i of json.images ?? []) i.uri = resolveGltfResourceUri(i, baseDirPath);
  const loader = createGltfLoader(renderer);
  return new Promise((resolve, reject) => {
    loader.parse(
      JSON.stringify(json),
      base,
      (g: { scene: THREE.Object3D }) => resolve(g.scene),
      reject
    );
  });
}

export async function loadGltfOrGlb(
  safeUrl: string,
  extension?: string,
  renderer?: THREE.WebGLRenderer
): Promise<THREE.Object3D> {
  const ext = extension?.toLowerCase();
  const isGlb = ext === 'glb' || safeUrl.toLowerCase().split('?')[0].endsWith('.glb');
  if (isGlb) {
    const gltf = await createGltfLoader(renderer).loadAsync(safeUrl);
    return gltf.scene;
  }
  return loadGltfResolvingUris(safeUrl, renderer);
}

export function GltfModel({ url, extension, onLoaded }: ModelLoadProps) {
  const gl = useThree((s) => s.gl);
  const safeUrl = ensureConvertedModelUrl(url);
  const ext = (extension || 'gltf').toLowerCase();
  const [scene, setScene] = useState<THREE.Object3D | null>(null);
  const [loadError, setLoadError] = useState<Error | null>(null);

  useEffect(() => {
    let cancelled = false;
    setScene(null);
    setLoadError(null);
    loadGltfOrGlb(safeUrl, ext, gl)
      .then((obj) => {
        if (!cancelled) setScene(obj);
      })
      .catch((err) => {
        console.warn('GLTF/GLB load failed:', err);
        if (!cancelled) {
          setLoadError(err instanceof Error ? err : new Error(String(err)));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [safeUrl, ext, gl]);

  if (loadError) throw loadError;
  if (!scene) return null;
  return <ModelObjectWrapper object={scene} extension={ext} onLoaded={onLoaded} />;
}

export function FbxModel({ url, onLoaded }: ModelLoadProps) {
  const safeUrl = ensureConvertedModelUrl(url);
  const fbx = useFBX(safeUrl);
  return <ModelObjectWrapper object={fbx} extension="fbx" onLoaded={onLoaded} />;
}

export function ObjModel({ url, onLoaded }: ModelLoadProps) {
  const safeUrl = ensureConvertedModelUrl(url);
  const obj = useLoader(OBJLoader, safeUrl);
  return <ModelObjectWrapper object={obj} extension="obj" onLoaded={onLoaded} />;
}

export function StlModel({ url, onLoaded }: ModelLoadProps) {
  const safeUrl = ensureConvertedModelUrl(url);
  const geometry = useLoader(STLLoader, safeUrl);
  return <BufferGeometryModel geometry={geometry} onLoaded={onLoaded} />;
}

export function ColladaModel({ url, onLoaded }: ModelLoadProps) {
  const safeUrl = ensureConvertedModelUrl(url);
  const collada = useLoader(ColladaLoader, safeUrl);
  return <ModelObjectWrapper object={collada.scene} extension="dae" onLoaded={onLoaded} />;
}

export function PlyModel({ url, onLoaded }: ModelLoadProps) {
  const safeUrl = ensureConvertedModelUrl(url);
  const geometry = useLoader(PLYLoader, safeUrl);
  return <BufferGeometryModel geometry={geometry} onLoaded={onLoaded} />;
}

export function TdsModel({ url, onLoaded }: ModelLoadProps) {
  const safeUrl = ensureConvertedModelUrl(url);
  const group = useLoader(TDSLoader, safeUrl);
  return <ModelObjectWrapper object={group} extension="3ds" onLoaded={onLoaded} />;
}

export function VrmlModel({ url, onLoaded }: ModelLoadProps) {
  const safeUrl = ensureConvertedModelUrl(url);
  const vrml = useLoader(VRMLLoader, safeUrl);
  return <ModelObjectWrapper object={vrml} extension="wrl" onLoaded={onLoaded} />;
}

type ModelRenderer = (props: ModelLoadProps) => ReactNode;

function createLazyModelComponent(
  factory: () => Promise<{ default: ComponentType<ModelLoadProps> }>
): ModelRenderer {
  const LazyModel = lazy(factory);
  return function LazyModelBoundary(props: ModelLoadProps) {
    return (
      <Suspense fallback={null}>
        <LazyModel {...props} />
      </Suspense>
    );
  };
}

export const ThreeMfModel = createLazyModelComponent(async () => {
  const { ThreeMFLoader } = await import('three/examples/jsm/loaders/3MFLoader.js');
  return {
    default: function ThreeMfModelInner({ url, onLoaded }: ModelLoadProps) {
      const group = useLoader(ThreeMFLoader, ensureConvertedModelUrl(url));
      if (!group) {
        throw new Error('Failed to parse 3MF model');
      }
      return <ModelObjectWrapper object={group} extension="3mf" onLoaded={onLoaded} />;
    },
  };
});

export const LwoModel = createLazyModelComponent(async () => {
  const { LWOLoader } = await import('three/examples/jsm/loaders/LWOLoader.js');
  return {
    default: function LwoModelInner({ url, onLoaded }: ModelLoadProps) {
      const lwo = useLoader(LWOLoader, ensureConvertedModelUrl(url));
      const group = useMemo(() => {
        const root = new THREE.Group();
        for (const mesh of lwo.meshes) {
          root.add(mesh.clone(true));
        }
        return root;
      }, [lwo]);
      return <ModelObjectWrapper object={group} extension="lwo" onLoaded={onLoaded} />;
    },
  };
});

function buildBvhScene(bvh: { skeleton: THREE.Skeleton; clip: THREE.AnimationClip }) {
  const rootBone = bvh.skeleton.bones[0];
  if (!rootBone) {
    throw new Error('BVH file contains no skeleton bones');
  }
  const clonedRootBone = rootBone.clone(true);
  const helper = new THREE.SkeletonHelper(clonedRootBone);
  helper.frustumCulled = false;
  // Bind to local bone matrix so centering `root` does not double-translate the helper.
  helper.matrix = clonedRootBone.matrix;

  const root = new THREE.Group();
  root.add(clonedRootBone);
  root.add(helper);

  const mixer = new THREE.AnimationMixer(clonedRootBone);
  if (bvh.clip.tracks.length > 0) {
    mixer.clipAction(bvh.clip).play();
    mixer.update(0);
  }
  root.updateMatrixWorld(true);
  centerObject(root);

  return { root, rootBone: clonedRootBone, helper, mixer };
}

export const BvhModel = createLazyModelComponent(async () => {
  const { BVHLoader } = await import('three/examples/jsm/loaders/BVHLoader.js');
  return {
    default: function BvhModelInner({ url, onLoaded }: ModelLoadProps) {
      const bvh = useLoader(BVHLoader, ensureConvertedModelUrl(url));
      const sceneState = useMemo(() => buildBvhScene(bvh), [bvh]);

      useFrame((_, delta) => {
        sceneState.mixer.update(delta);
      });

      useEffect(() => {
        const { root, rootBone, helper, mixer } = sceneState;
        if (bvh.clip.tracks.length > 0) {
          mixer.clipAction(bvh.clip).play();
        }
        onLoaded?.(root);
        return () => {
          mixer.stopAllAction();
          mixer.uncacheRoot(rootBone);
          helper.dispose();
        };
      }, [sceneState, bvh.clip, onLoaded]);

      return <primitive object={sceneState.root} />;
    },
  };
});

function preparePointCloud(points: THREE.Points): {
  points: THREE.Points;
  clonedMaterial: THREE.Material | null;
} {
  const cloned = points.clone();
  const box = new THREE.Box3().setFromObject(cloned);
  const size = box.getSize(new THREE.Vector3());
  const maxDim = Math.max(size.x, size.y, size.z) || 1;
  let clonedMaterial: THREE.Material | null = null;
  if (cloned.material instanceof THREE.PointsMaterial) {
    const mat = cloned.material.clone();
    mat.size = Math.max(maxDim * 0.004, 0.005);
    cloned.material = mat;
    clonedMaterial = mat;
  }
  return { points: cloned, clonedMaterial };
}

export const PcdModel = createLazyModelComponent(async () => {
  const { PCDLoader } = await import('three/examples/jsm/loaders/PCDLoader.js');
  return {
    default: function PcdModelInner({ url, onLoaded }: ModelLoadProps) {
      const rawPoints = useLoader(PCDLoader, ensureConvertedModelUrl(url));
      const { points, clonedMaterial } = useMemo(
        () => preparePointCloud(rawPoints),
        [rawPoints]
      );

      useEffect(() => {
        return () => {
          clonedMaterial?.dispose();
        };
      }, [clonedMaterial]);

      return <ModelObjectWrapper object={points} extension="pcd" onLoaded={onLoaded} />;
    },
  };
});

function disposePointsObject(points: THREE.Points | null): void {
  if (!points) return;
  points.geometry?.dispose();
  if (points.material instanceof THREE.Material) {
    points.material.dispose();
  }
}

function useAsyncPointCloud(
  safeUrl: string,
  loader: (url: string) => Promise<THREE.Points>
): { prepared: { points: THREE.Points; clonedMaterial: THREE.Material | null } | null; loadError: Error | null } {
  const [rawPoints, setRawPoints] = useState<THREE.Points | null>(null);
  const [loadError, setLoadError] = useState<Error | null>(null);

  useEffect(() => {
    let cancelled = false;
    setRawPoints(null);
    setLoadError(null);
    loader(safeUrl)
      .then((loaded) => {
        if (cancelled) {
          disposePointsObject(loaded);
          return;
        }
        setRawPoints(loaded);
      })
      .catch((err) => {
        console.warn('LAS/LAZ load failed:', err);
        if (!cancelled) {
          setLoadError(err instanceof Error ? err : new Error(String(err)));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [safeUrl, loader]);

  const prepared = useMemo(
    () => (rawPoints ? preparePointCloud(rawPoints) : null),
    [rawPoints]
  );

  useEffect(() => {
    if (!rawPoints && !prepared) return;
    return () => {
      prepared?.clonedMaterial?.dispose();
      disposePointsObject(rawPoints);
    };
  }, [rawPoints, prepared]);

  return { prepared, loadError };
}

export const LasModel = createLazyModelComponent(async () => {
  const { loadLasPoints } = await import('./lasLoader');
  const locateWasm = (file: string) => resolvePublicSubpath(`laz-perf/${file}`);
  const loadWithWasm = (safeUrl: string) => loadLasPoints(safeUrl, locateWasm);

  return {
    default: function LasModelInner({ url, extension, onLoaded }: ModelLoadProps) {
      const safeUrl = ensureConvertedModelUrl(url);
      const ext = (extension || 'las').toLowerCase();
      const { prepared, loadError } = useAsyncPointCloud(safeUrl, loadWithWasm);

      if (loadError) throw loadError;
      if (!prepared) return null;
      return <ModelObjectWrapper object={prepared.points} extension={ext} onLoaded={onLoaded} />;
    },
  };
});

const IFC_VERTEX_STRIDE = 6;
let sharedIfcApiPromise: Promise<IfcAPI> | null = null;

function getSharedIfcApi(IfcAPIClass: typeof IfcAPI): Promise<IfcAPI> {
  if (!sharedIfcApiPromise) {
    const api = new IfcAPIClass();
    api.SetWasmPath(resolvePublicSubpath('web-ifc/'), true);
    sharedIfcApiPromise = api
      .Init(undefined, true)
      .then(() => api)
      .catch((err) => {
        sharedIfcApiPromise = null;
        throw err;
      });
  }
  return sharedIfcApiPromise;
}

function buildIfcBufferGeometry(
  verts: Float32Array,
  indices: Uint32Array
): THREE.BufferGeometry {
  const vertexCount = Math.floor(verts.length / IFC_VERTEX_STRIDE);
  const positions = new Float32Array(vertexCount * 3);
  const normals = new Float32Array(vertexCount * 3);

  for (let i = 0; i < vertexCount; i++) {
    const src = i * IFC_VERTEX_STRIDE;
    const dst = i * 3;
    positions[dst] = verts[src];
    positions[dst + 1] = verts[src + 1];
    positions[dst + 2] = verts[src + 2];
    normals[dst] = verts[src + 3];
    normals[dst + 1] = verts[src + 4];
    normals[dst + 2] = verts[src + 5];
  }

  const geometry = new THREE.BufferGeometry();
  geometry.setAttribute('position', new THREE.BufferAttribute(positions, 3));
  geometry.setAttribute('normal', new THREE.BufferAttribute(normals, 3));
  geometry.setIndex(new THREE.BufferAttribute(indices, 1));
  return geometry;
}

function getOrCreateIfcMaterial(
  placed: PlacedGeometry,
  cache: Map<string, THREE.Material>
): THREE.Material {
  if (!placed.hasColor) {
    const cachedDefault = cache.get('default');
    if (cachedDefault) return cachedDefault;
    const defaultMat = createDefaultClayMaterial();
    cache.set('default', defaultMat);
    return defaultMat;
  }

  const { x, y, z, w } = placed.color;
  const key = `${x.toFixed(3)},${y.toFixed(3)},${z.toFixed(3)},${w.toFixed(3)}`;
  const cached = cache.get(key);
  if (cached) return cached;

  const isTransparent = w < 0.999;
  const material = new THREE.MeshStandardMaterial({
    color: new THREE.Color().setRGB(x, y, z, THREE.SRGBColorSpace),
    roughness: 0.55,
    metalness: 0.08,
    transparent: isTransparent,
    opacity: w,
    depthWrite: !isTransparent,
  });
  cache.set(key, material);
  return material;
}

interface IfcBuildContext {
  ifcApi: IfcAPI;
  modelID: number;
  group: THREE.Group;
  geometryCache: Map<number, THREE.BufferGeometry | null>;
  materialCache: Map<string, THREE.Material>;
}

function getOrCreateIfcGeometry(
  ctx: IfcBuildContext,
  geometryExpressID: number
): THREE.BufferGeometry | null {
  if (ctx.geometryCache.has(geometryExpressID)) {
    return ctx.geometryCache.get(geometryExpressID) ?? null;
  }

  const ifcGeometry = ctx.ifcApi.GetGeometry(ctx.modelID, geometryExpressID);
  try {
    const verts = ctx.ifcApi.GetVertexArray(
      ifcGeometry.GetVertexData(),
      ifcGeometry.GetVertexDataSize()
    );
    const indices = ctx.ifcApi.GetIndexArray(
      ifcGeometry.GetIndexData(),
      ifcGeometry.GetIndexDataSize()
    );
    const geom =
      verts.length >= IFC_VERTEX_STRIDE && indices.length > 0
        ? buildIfcBufferGeometry(verts, indices)
        : null;
    ctx.geometryCache.set(geometryExpressID, geom);
    return geom;
  } finally {
    ifcGeometry.delete();
  }
}

function appendIfcFlatMesh(ctx: IfcBuildContext, flatMesh: FlatMesh): void {
  const placedGeometries = flatMesh.geometries;
  try {
    const count = placedGeometries.size();
    for (let i = 0; i < count; i++) {
      const placed = placedGeometries.get(i);
      const geometry = getOrCreateIfcGeometry(ctx, placed.geometryExpressID);
      if (!geometry) continue;

      const material = getOrCreateIfcMaterial(placed, ctx.materialCache);
      const mesh = new THREE.Mesh(geometry, material);
      mesh.applyMatrix4(new THREE.Matrix4().fromArray(placed.flatTransformation));
      mesh.frustumCulled = false;
      ctx.group.add(mesh);
    }
  } finally {
    // web-ifc 0.0.79 StreamAllMeshes passes FlatMesh without .delete(), while geometries vector exposes .delete().
    (placedGeometries as unknown as { delete?: () => void }).delete?.();
  }
}

function disposeGroupResources(group: THREE.Object3D): void {
  const geometries = new Set<THREE.BufferGeometry>();
  const materials = new Set<THREE.Material>();
  group.traverse((child) => {
    if (!(child as THREE.Mesh).isMesh) return;
    const mesh = child as THREE.Mesh;
    if (mesh.geometry) geometries.add(mesh.geometry);
    const mats = Array.isArray(mesh.material) ? mesh.material : [mesh.material];
    for (const mat of mats) {
      if (mat) materials.add(mat);
    }
  });
  geometries.forEach((g) => g.dispose());
  materials.forEach((m) => m.dispose());
}

async function loadIfcModelGroup(
  safeUrl: string,
  IfcAPIClass: typeof IfcAPI
): Promise<THREE.Group> {
  const response = await fetch(safeUrl);
  if (!response.ok) {
    throw new Error(`HTTP ${response.status} loading ${safeUrl}`);
  }
  const bytes = new Uint8Array(await response.arrayBuffer());
  const ifcApi = await getSharedIfcApi(IfcAPIClass);

  const modelID = ifcApi.OpenModel(bytes, { COORDINATE_TO_ORIGIN: true });
  if (modelID < 0) {
    throw new Error('Failed to open IFC model');
  }

  const ctx: IfcBuildContext = {
    ifcApi,
    modelID,
    group: new THREE.Group(),
    geometryCache: new Map(),
    materialCache: new Map(),
  };

  try {
    ifcApi.StreamAllMeshes(modelID, (flatMesh) => {
      appendIfcFlatMesh(ctx, flatMesh);
    });
  } catch (err) {
    disposeGroupResources(ctx.group);
    throw err;
  } finally {
    if (ifcApi.IsModelOpen(modelID)) {
      ifcApi.CloseModel(modelID);
    }
  }

  if (ctx.group.children.length === 0) {
    throw new Error('IFC file contains no renderable geometry');
  }

  return ctx.group;
}

export const IfcModel = createLazyModelComponent(async () => {
  const { IfcAPI: IfcAPIClass } = await import('web-ifc');
  return {
    default: function IfcModelInner({ url, onLoaded }: ModelLoadProps) {
      const safeUrl = ensureConvertedModelUrl(url);
      const [group, setGroup] = useState<THREE.Group | null>(null);
      const [loadError, setLoadError] = useState<Error | null>(null);

      useEffect(() => {
        let cancelled = false;
        setGroup(null);
        setLoadError(null);
        loadIfcModelGroup(safeUrl, IfcAPIClass)
          .then((loadedGroup) => {
            if (cancelled) {
              disposeGroupResources(loadedGroup);
              return;
            }
            setGroup(loadedGroup);
          })
          .catch((err) => {
            console.warn('IFC load failed:', err);
            if (!cancelled) {
              setLoadError(err instanceof Error ? err : new Error(String(err)));
            }
          });
        return () => {
          cancelled = true;
        };
      }, [safeUrl]);

      useEffect(() => {
        if (!group) return;
        return () => {
          disposeGroupResources(group);
        };
      }, [group]);

      if (loadError) throw loadError;
      if (!group) return null;
      return <ModelObjectWrapper object={group} extension="ifc" onLoaded={onLoaded} />;
    },
  };
});

type OcctInitFn = (moduleArg?: OcctModuleArg) => Promise<OcctModule>;
const IGES_EXTENSIONS = new Set(['iges', 'igs']);
let sharedOcctModulePromise: Promise<OcctModule> | null = null;

function getSharedOcctModule(initOcct: OcctInitFn): Promise<OcctModule> {
  if (!sharedOcctModulePromise) {
    sharedOcctModulePromise = initOcct({
      locateFile: (file: string) => resolvePublicSubpath(`occt-import-js/${file}`),
    }).catch((err) => {
      sharedOcctModulePromise = null;
      throw err;
    });
  }
  return sharedOcctModulePromise;
}

function getOrCreateCadMaterial(
  color: [number, number, number] | null | undefined,
  cache: Map<string, THREE.Material>
): THREE.Material {
  if (!color || color.length < 3) {
    const cachedDefault = cache.get('default');
    if (cachedDefault) return cachedDefault;
    const defaultMat = createDefaultClayMaterial();
    cache.set('default', defaultMat);
    return defaultMat;
  }

  const [r, g, b] = color;
  const key = `${r.toFixed(4)},${g.toFixed(4)},${b.toFixed(4)}`;
  const cached = cache.get(key);
  if (cached) return cached;

  const material = new THREE.MeshStandardMaterial({
    color: new THREE.Color(r, g, b),
    roughness: 0.55,
    metalness: 0.08,
  });
  cache.set(key, material);
  return material;
}

function hasValidPositions(posArray: number[] | undefined): posArray is number[] {
  return Array.isArray(posArray) && posArray.length >= 9;
}

function hasValidIndices(indexArray: number[] | undefined): indexArray is number[] {
  return Array.isArray(indexArray) && indexArray.length >= 3;
}

function attachCadNormals(
  geometry: THREE.BufferGeometry,
  occtMesh: OcctMesh,
  expectedLength: number
): void {
  const normal = occtMesh.attributes.normal;
  if (!normal) return;
  if (normal.array.length !== expectedLength) return;
  geometry.setAttribute('normal', new THREE.Float32BufferAttribute(normal.array, 3));
}

function buildCadBufferGeometry(occtMesh: OcctMesh): THREE.BufferGeometry | null {
  const posArray = occtMesh.attributes.position.array;
  const indexArray = occtMesh.index.array;
  if (!hasValidPositions(posArray)) return null;
  if (!hasValidIndices(indexArray)) return null;

  const geometry = new THREE.BufferGeometry();
  geometry.setAttribute('position', new THREE.Float32BufferAttribute(posArray, 3));
  attachCadNormals(geometry, occtMesh, posArray.length);
  geometry.setIndex(new THREE.BufferAttribute(Uint32Array.from(indexArray), 1));
  if (occtMesh.name) {
    geometry.name = occtMesh.name;
  }
  return geometry;
}

function hasFaceColors(faces: OcctBrepFace[] | undefined): faces is OcctBrepFace[] {
  if (!faces || faces.length === 0) return false;
  return faces.some((f) => Boolean(f.color));
}

function addCadFaceGroup(
  geometry: THREE.BufferGeometry,
  startTri: number,
  endTri: number,
  matIdx: number
): void {
  if (endTri <= startTri) return;
  geometry.addGroup(startTri * 3, (endTri - startTri) * 3, matIdx);
}

function resolveCadMeshMaterial(
  geometry: THREE.BufferGeometry,
  occtMesh: OcctMesh,
  indexCount: number,
  materialCache: Map<string, THREE.Material>
): THREE.Material | THREE.Material[] {
  const baseMaterial = getOrCreateCadMaterial(occtMesh.color, materialCache);
  const faces = occtMesh.brep_faces;
  if (!hasFaceColors(faces)) return baseMaterial;

  const materials: THREE.Material[] = [baseMaterial];
  const triangleCount = Math.floor(indexCount / 3);
  let tri = 0;

  for (const face of faces) {
    if (tri >= triangleCount) break;
    if (tri < face.first) {
      const gapEnd = Math.min(face.first, triangleCount);
      addCadFaceGroup(geometry, tri, gapEnd, 0);
      tri = gapEnd;
    }
    const faceEnd = Math.min(face.last + 1, triangleCount);
    const matIdx = face.color
      ? materials.push(getOrCreateCadMaterial(face.color, materialCache)) - 1
      : 0;
    addCadFaceGroup(geometry, tri, faceEnd, matIdx);
    tri = Math.max(tri + 1, faceEnd);
  }

  addCadFaceGroup(geometry, tri, triangleCount, 0);
  return materials.length > 1 ? materials : baseMaterial;
}

function resolveCadExtension(url: string, extension?: string): string {
  if (extension) return extension.toLowerCase().replace(/^\./, '');
  const cleanUrl = url.toLowerCase().split('?')[0].split('#')[0];
  const isIges = cleanUrl.endsWith('.igs') || cleanUrl.endsWith('.iges');
  return isIges ? 'iges' : 'step';
}

async function fetchCadBytes(safeUrl: string): Promise<Uint8Array> {
  const response = await fetch(safeUrl);
  if (!response.ok) {
    throw new Error(`HTTP ${response.status} loading ${safeUrl}`);
  }
  return new Uint8Array(await response.arrayBuffer());
}

function parseCadMeshes(occt: OcctModule, bytes: Uint8Array, ext: string): OcctMesh[] {
  const result = IGES_EXTENSIONS.has(ext)
    ? occt.ReadIgesFile(bytes, null)
    : occt.ReadStepFile(bytes, null);
  const meshes = result.meshes;
  if (!result.success || !meshes) {
    throw new Error(`Failed to parse ${ext.toUpperCase()} model`);
  }
  if (meshes.length === 0) {
    throw new Error(`Failed to parse ${ext.toUpperCase()} model`);
  }
  return meshes;
}

function appendCadMesh(
  group: THREE.Group,
  occtMesh: OcctMesh,
  materialCache: Map<string, THREE.Material>
): void {
  const geometry = buildCadBufferGeometry(occtMesh);
  if (!geometry) return;
  const material = resolveCadMeshMaterial(
    geometry,
    occtMesh,
    occtMesh.index.array.length,
    materialCache
  );
  const mesh = new THREE.Mesh(geometry, material);
  mesh.name = occtMesh.name || '';
  mesh.frustumCulled = false;
  group.add(mesh);
}

async function loadCadModelGroup(
  safeUrl: string,
  ext: string,
  initOcct: OcctInitFn
): Promise<THREE.Group> {
  const bytes = await fetchCadBytes(safeUrl);
  const occt = await getSharedOcctModule(initOcct);
  const meshes = parseCadMeshes(occt, bytes, ext);

  const group = new THREE.Group();
  const materialCache = new Map<string, THREE.Material>();

  try {
    for (const occtMesh of meshes) {
      appendCadMesh(group, occtMesh, materialCache);
    }
  } catch (err) {
    disposeGroupResources(group);
    throw err;
  }

  if (group.children.length === 0) {
    throw new Error(`${ext.toUpperCase()} file contains no renderable geometry`);
  }

  return group;
}

export const CadModel = createLazyModelComponent(async () => {
  const mod = await import('occt-import-js');
  const initOcct: OcctInitFn =
    typeof mod.default === 'function' ? mod.default : (mod as unknown as OcctInitFn);

  return {
    default: function CadModelInner({ url, extension, onLoaded }: ModelLoadProps) {
      const safeUrl = ensureConvertedModelUrl(url);
      const ext = resolveCadExtension(safeUrl, extension);
      const [group, setGroup] = useState<THREE.Group | null>(null);
      const [loadError, setLoadError] = useState<Error | null>(null);

      useEffect(() => {
        let cancelled = false;
        setGroup(null);
        setLoadError(null);
        loadCadModelGroup(safeUrl, ext, initOcct)
          .then((loadedGroup) => {
            if (cancelled) {
              disposeGroupResources(loadedGroup);
              return;
            }
            setGroup(loadedGroup);
          })
          .catch((err) => {
            console.warn('CAD load failed:', err);
            if (!cancelled) {
              setLoadError(err instanceof Error ? err : new Error(String(err)));
            }
          });
        return () => {
          cancelled = true;
        };
      }, [safeUrl, ext]);

      useEffect(() => {
        if (!group) return;
        return () => {
          disposeGroupResources(group);
        };
      }, [group]);

      if (loadError) throw loadError;
      if (!group) return null;
      return <ModelObjectWrapper object={group} extension={ext} onLoaded={onLoaded} />;
    },
  };
});

function isPlainObject(val: unknown): val is Record<string, unknown> {
  if (!val || typeof val !== 'object') return false;
  return !Array.isArray(val);
}

export function extractSbsarTextures(
  metadata?: Record<string, unknown>
): SbsarTextures | undefined {
  const raw = metadata?.sbsar_textures;
  if (!isPlainObject(raw)) return undefined;
  const entries = Object.entries(raw).filter(([slot, val]) => {
    if (typeof val !== 'string' || val.trim().length === 0) return false;
    if (slot === 'opacity' && /(?:^|[\\/])mask\.png$/i.test(val)) return false;
    return true;
  });
  if (entries.length === 0) return undefined;
  return Object.fromEntries(entries) as SbsarTextures;
}

interface SbsarTexSpec {
  loader: THREE.TextureLoader;
  rawPath?: string;
  srgb: boolean;
}

/** Sphere UVs span 2:1 (u: 2π, v: π). Repeating 2x1 keeps square Substance tiles undistorted. */
const SBSAR_UV_REPEAT = new THREE.Vector2(2, 1);

function configureSbsarTexture(tex: THREE.Texture, srgb: boolean): THREE.Texture {
  tex.colorSpace = srgb ? THREE.SRGBColorSpace : THREE.NoColorSpace;
  tex.wrapS = THREE.RepeatWrapping;
  tex.wrapT = THREE.RepeatWrapping;
  tex.repeat.copy(SBSAR_UV_REPEAT);
  tex.anisotropy = 8;
  return tex;
}

function loadSbsarTexture({ loader, rawPath, srgb }: SbsarTexSpec): THREE.Texture | null {
  if (!rawPath) return null;
  return configureSbsarTexture(loader.load(ensureConvertedModelUrl(rawPath)), srgb);
}

async function loadSbsarTextureAsync({
  loader,
  rawPath,
  srgb,
}: SbsarTexSpec): Promise<THREE.Texture | null> {
  if (!rawPath) return null;
  try {
    return configureSbsarTexture(await loader.loadAsync(ensureConvertedModelUrl(rawPath)), srgb);
  } catch (err) {
    console.warn('SBSAR texture failed to load:', rawPath, err);
    return null;
  }
}

interface LoadedSbsarMaps {
  baseColor: THREE.Texture | null;
  normal: THREE.Texture | null;
  roughness: THREE.Texture | null;
  metallic: THREE.Texture | null;
  height: THREE.Texture | null;
  ambientOcclusion: THREE.Texture | null;
  opacity: THREE.Texture | null;
}

function buildSbsarMaterialFromMaps(maps: LoadedSbsarMaps): THREE.MeshStandardMaterial {
  const hasAny = Object.values(maps).some(Boolean);
  if (!hasAny) {
    return new THREE.MeshStandardMaterial({
      color: 0x8899aa,
      roughness: 0.35,
      metalness: 0.15,
    });
  }
  return new THREE.MeshStandardMaterial({
    color: maps.baseColor ? 0xffffff : 0x8899aa,
    map: maps.baseColor,
    normalMap: maps.normal,
    // Substance renders DirectX-convention normals (Y-); three.js expects OpenGL (Y+).
    normalScale: new THREE.Vector2(1, -1),
    roughnessMap: maps.roughness,
    roughness: maps.roughness ? 1.0 : 0.35,
    metalnessMap: maps.metallic,
    metalness: maps.metallic ? 1.0 : 0.15,
    aoMap: maps.ambientOcclusion,
    aoMapIntensity: 1.0,
    bumpMap: maps.normal ? null : maps.height,
    bumpScale: 0.02,
    alphaMap: maps.opacity,
    alphaTest: maps.opacity ? 0.5 : 0,
    side: maps.opacity ? THREE.DoubleSide : THREE.FrontSide,
  });
}

/** aoMap samples the uv1 channel in three.js; mirror uv so AO lines up with the other maps. */
function createSbsarSphereGeometry(): THREE.SphereGeometry {
  const geom = new THREE.SphereGeometry(1, 128, 64);
  geom.setAttribute('uv1', geom.attributes.uv);
  return geom;
}

export function createSbsarMaterialSync(textures?: SbsarTextures): THREE.MeshStandardMaterial {
  if (!textures) {
    return new THREE.MeshStandardMaterial({
      color: 0x8899aa,
      roughness: 0.35,
      metalness: 0.15,
    });
  }
  const loader = new THREE.TextureLoader();
  return buildSbsarMaterialFromMaps({
    baseColor: loadSbsarTexture({ loader, rawPath: textures.baseColor, srgb: true }),
    normal: loadSbsarTexture({ loader, rawPath: textures.normal, srgb: false }),
    roughness: loadSbsarTexture({ loader, rawPath: textures.roughness, srgb: false }),
    metallic: loadSbsarTexture({ loader, rawPath: textures.metallic, srgb: false }),
    height: loadSbsarTexture({ loader, rawPath: textures.height, srgb: false }),
    ambientOcclusion: loadSbsarTexture({ loader, rawPath: textures.ambientOcclusion, srgb: false }),
    opacity: loadSbsarTexture({ loader, rawPath: textures.opacity, srgb: false }),
  });
}

export async function createSbsarShaderBallObject(
  textures?: SbsarTextures
): Promise<THREE.Mesh> {
  const geom = createSbsarSphereGeometry();
  if (!textures) {
    const mat = createSbsarMaterialSync();
    return new THREE.Mesh(geom, mat);
  }
  const loader = new THREE.TextureLoader();
  const [baseColor, normal, roughness, metallic, height, ambientOcclusion, opacity] = await Promise.all([
    loadSbsarTextureAsync({ loader, rawPath: textures.baseColor, srgb: true }),
    loadSbsarTextureAsync({ loader, rawPath: textures.normal, srgb: false }),
    loadSbsarTextureAsync({ loader, rawPath: textures.roughness, srgb: false }),
    loadSbsarTextureAsync({ loader, rawPath: textures.metallic, srgb: false }),
    loadSbsarTextureAsync({ loader, rawPath: textures.height, srgb: false }),
    loadSbsarTextureAsync({ loader, rawPath: textures.ambientOcclusion, srgb: false }),
    loadSbsarTextureAsync({ loader, rawPath: textures.opacity, srgb: false }),
  ]);
  const mat = buildSbsarMaterialFromMaps({
    baseColor,
    normal,
    roughness,
    metallic,
    height,
    ambientOcclusion,
    opacity,
  });
  return new THREE.Mesh(geom, mat);
}

export function SbsarShaderBall({
  sbsarTextures,
  onLoaded,
}: {
  sbsarTextures?: SbsarTextures;
  onLoaded?: (obj: THREE.Object3D) => void;
}) {
  const { baseColor, normal, roughness, metallic, height, ambientOcclusion, opacity } = sbsarTextures ?? {};
  const mesh = useMemo(() => {
    const geom = createSbsarSphereGeometry();
    const mat = createSbsarMaterialSync({
      baseColor,
      normal,
      roughness,
      metallic,
      height,
      ambientOcclusion,
      opacity,
    });
    return new THREE.Mesh(geom, mat);
  }, [baseColor, normal, roughness, metallic, height, ambientOcclusion, opacity]);

  useEffect(() => {
    onLoaded?.(mesh);
    return () => {
      mesh.geometry?.dispose();
      if (mesh.material instanceof THREE.Material) {
        const matRecord = mesh.material as unknown as Record<string, unknown>;
        for (const key of Object.keys(matRecord)) {
          const val = matRecord[key];
          if (val && typeof val === 'object' && 'isTexture' in val && typeof (val as THREE.Texture).dispose === 'function') {
            (val as THREE.Texture).dispose();
          }
        }
        mesh.material.dispose();
      }
    };
  }, [mesh, onLoaded]);

  return <primitive object={mesh} />;
}

export const MODEL_RENDERERS: Record<string, ModelRenderer> = {
  sbsar: ({ sbsarTextures, onLoaded }) => (
    <SbsarShaderBall sbsarTextures={sbsarTextures} onLoaded={onLoaded} />
  ),
  '3ds': (props) => <TdsModel {...props} />,
  '3mf': (props) => <ThreeMfModel {...props} />,
  bvh: (props) => <BvhModel {...props} />,
  fbx: (props) => <FbxModel {...props} />,
  ifc: (props) => <IfcModel {...props} />,
  iges: (props) => <CadModel {...props} />,
  igs: (props) => <CadModel {...props} />,
  las: (props) => <LasModel {...props} />,
  laz: (props) => <LasModel {...props} />,
  lwo: (props) => <LwoModel {...props} />,
  obj: (props) => <ObjModel {...props} />,
  pcd: (props) => <PcdModel {...props} />,
  step: (props) => <CadModel {...props} />,
  stp: (props) => <CadModel {...props} />,
  stl: (props) => <StlModel {...props} />,
  dae: (props) => <ColladaModel {...props} />,
  ply: (props) => <PlyModel {...props} />,
  wrl: (props) => <VrmlModel {...props} />,
  gltf: (props) => <GltfModel {...props} />,
  glb: (props) => <GltfModel {...props} />,
};
