declare module 'laz-perf' {
  export interface LazPerfInstance {
    HEAPU8: Uint8Array;
    _malloc(size: number): number;
    _free(ptr: number): void;
    LASZip: {
      new (): {
        open(dataPtr: number, length: number): void;
        getPoint(destPtr: number): void;
        getCount(): number;
        getPointLength(): number;
        getPointFormat(): number;
        delete(): void;
      };
    };
  }

  export interface LazPerfModuleArg {
    locateFile?: (path: string, prefix?: string) => string;
  }

  export function createLazPerf(moduleArg?: LazPerfModuleArg): Promise<LazPerfInstance>;
  export const create: typeof createLazPerf;
}
