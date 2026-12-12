declare module 'occt-import-js' {
  export interface OcctModuleArg {
    locateFile?: (path: string, prefix: string) => string;
  }

  export interface OcctImportParams {
    linearUnit?: 'millimeter' | 'centimeter' | 'meter' | 'inch' | 'foot';
    linearDeflectionType?: 'bounding_box_ratio' | 'absolute_value';
    linearDeflection?: number;
    angularDeflection?: number;
  }

  export type OcctColor = [number, number, number];

  export interface OcctBrepFace {
    first: number;
    last: number;
    color: OcctColor | null;
  }

  export interface OcctMesh {
    name?: string;
    color?: OcctColor;
    brep_faces?: OcctBrepFace[];
    attributes: {
      position: { array: number[] };
      normal?: { array: number[] };
    };
    index: { array: number[] };
  }

  export interface OcctNode {
    name: string;
    meshes: number[];
    children: OcctNode[];
  }

  export interface OcctImportResult {
    success: boolean;
    root?: OcctNode;
    meshes?: OcctMesh[];
  }

  export interface OcctModule {
    ReadStepFile(content: Uint8Array, params: OcctImportParams | null): OcctImportResult;
    ReadIgesFile(content: Uint8Array, params: OcctImportParams | null): OcctImportResult;
    ReadBrepFile(content: Uint8Array, params: OcctImportParams | null): OcctImportResult;
    ReadFile(format: string, content: Uint8Array, params: OcctImportParams | null): OcctImportResult;
  }

  export default function occtimportjs(moduleArg?: OcctModuleArg): Promise<OcctModule>;
}
