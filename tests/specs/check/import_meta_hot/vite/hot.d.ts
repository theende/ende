// The parts of `vite/types/hot.d.ts` that matter here.
export type ModuleNamespace = Record<string, any> & {
  [Symbol.toStringTag]: "Module";
};

interface CustomEventMap {
  "vite:beforeUpdate": { type: "update"; updates: { path: string }[] };
  "vite:ws:connect": { webSocket: WebSocket };
}
type Name = keyof CustomEventMap | (string & {});
type Payload<T extends string> = T extends keyof CustomEventMap
  ? CustomEventMap[T]
  : any;

export interface ViteHotContext {
  readonly data: any;
  accept(): void;
  accept(cb: (mod: ModuleNamespace | undefined) => void): void;
  accept(dep: string, cb: (mod: ModuleNamespace | undefined) => void): void;
  accept(
    deps: readonly string[],
    cb: (mods: Array<ModuleNamespace | undefined>) => void,
  ): void;
  acceptExports(
    exportNames: string | readonly string[],
    cb?: (mod: ModuleNamespace | undefined) => void,
  ): void;
  dispose(cb: (data: any) => void): void;
  prune(cb: (data: any) => void): void;
  invalidate(message?: string): void;
  on<T extends Name>(event: T, cb: (payload: Payload<T>) => void): void;
  off<T extends Name>(event: T, cb: (payload: Payload<T>) => void): void;
  send<T extends Name>(event: T, data?: Payload<T>): void;
}
