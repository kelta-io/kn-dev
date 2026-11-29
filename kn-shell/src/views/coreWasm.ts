// The shared core's WASM bytes, when a host has them already (a test reads the committed file);
// otherwise `@kn/ui-core` fetches its own module.
export const CORE_WASM: { bytes?: Uint8Array } = {};
