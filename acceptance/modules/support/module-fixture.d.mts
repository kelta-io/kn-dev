/** Types of ./module-fixture.mjs (the module fixture, spec p4/01). See that file's header. */

export declare const FIXTURE_HOST: 'module-fixture';
export declare const MAX_RECORDED_BODY_BYTES: number;

export interface FixtureConfig {
  /** The origin the stack fetches from: `https://module-fixture[:<port>]`. */
  readonly origin: string;
  /** The port this process listens on; `0` takes a free one. */
  readonly port: number;
  /** The address this process listens on. */
  readonly bind: string;
}

/** One request the fixture received. Header names are lower case. */
export interface RecordedRequest {
  readonly method: string;
  readonly path: string;
  /** The query string with its `?`, or empty. */
  readonly query: string;
  readonly headers: Readonly<Record<string, string>>;
  /** The raw body (empty above MAX_RECORDED_BODY_BYTES, which answers `413`). */
  readonly body: Buffer;
  /** When it arrived (ms since the epoch). */
  readonly at: number;
  /** When an HTTP response was abandoned before completion (ms since the epoch). */
  readonly responseAbortedAt?: number;
}

/** What one path answers. Every field is optional: the default is `200`, an empty body. */
export interface FixtureResponse {
  /** Default `200`, or `302` with `redirectTo`. */
  readonly status?: number;
  /** Default from the path's extension (`.json` application/json, `.js` text/javascript, `.wasm`, `.tgz`, …); `null` sends none. */
  readonly contentType?: string | null;
  readonly headers?: Readonly<Record<string, string>>;
  readonly body?: string | Uint8Array;
  /** A body of `bytes` bytes (each `byte`, default a space), written in chunks and never held whole. */
  readonly filler?: { readonly bytes: number; readonly byte?: number };
  /** Waits this long before the status line. */
  readonly delayMs?: number;
  /** Writes the body `chunkBytes` at a time (a filler: 64 KiB at a time), `intervalMs` apart. */
  readonly trickle?: { readonly chunkBytes: number; readonly intervalMs: number };
  /** Sets `Location`. */
  readonly redirectTo?: string;
  /** Sends no `Content-Length` (chunked). */
  readonly omitContentLength?: boolean;
}

/** Makes the response for one request. */
export type FixtureHandler = (request: RecordedRequest) => FixtureResponse | Promise<FixtureResponse>;

/** How a path answers a WebSocket handshake (spec p4/06). The default accepts it. */
export interface FixtureSocket {
  /** A status other than `101` refuses the handshake with a plain response. */
  readonly status?: number;
  /** The subprotocol it picks: default the first one offered; `null` picks none. */
  readonly protocol?: string | null;
}

/** Makes the handshake answer for one request (recorded with an empty body). */
export type FixtureSocketHandler = (request: RecordedRequest) => FixtureSocket | Promise<FixtureSocket>;

/** A path prefix of the fixture that one case owns. */
export interface FixtureSpace {
  /** `/<label>-<random>/`. */
  readonly prefix: string;
  /** The URL the stack fetches `relativePath` of this space from. */
  url(relativePath?: string): string;
  /** Serves `relativePath` of this space; returns its URL. */
  serve(relativePath: string, response: FixtureResponse | FixtureHandler): string;
  /** Takes WebSocket handshakes on `relativePath` of this space and echoes every message; returns its URL. */
  serveSocket(relativePath: string, answer?: FixtureSocket | FixtureSocketHandler): string;
  /** The requests this space received, oldest first. */
  requests(): RecordedRequest[];
  /** Stops serving every path of this space (its requests stay recorded). */
  forget(): void;
}

export interface ModuleFixture {
  /** The origin the stack fetches from. */
  readonly origin: string;
  /** The port this process listens on. */
  readonly port: number;
  /** An origin this process reaches the fixture at; connect with servername `module-fixture`. */
  readonly localOrigin: string;
  /** The CA certificate (PEM) the fixture's leaf chains to. */
  readonly caPem: string;
  /** The URL the stack fetches `urlPath` from. */
  url(urlPath: string): string;
  /** A fresh path prefix that no other case or run uses. */
  space(label?: string): FixtureSpace;
  /** Serves `urlPath` (exact, without a query); replaces what it served before. Returns its URL. */
  serve(urlPath: string, response: FixtureResponse | FixtureHandler): string;
  /** Takes WebSocket handshakes on `urlPath` (exact, without a query) and echoes every message. Returns its URL. */
  serveSocket(urlPath: string, answer?: FixtureSocket | FixtureSocketHandler): string;
  /**
   * Forwards every request whose raw path is `prefix` or below it (spec p4/10 C35) to `upstream`
   * (`http://<host>:<port>`): the method, the raw path below the prefix and the raw query as
   * received, the headers and body unchanged and streamed with no cap; the answer streams back
   * unchanged, and WebSocket upgrades are tunnelled. Nothing it forwards is recorded. Replaces an
   * earlier upstream of the prefix. Returns the prefix's URL (no trailing slash).
   */
  proxy(prefix: string, upstream: string): string;
  /** Stops serving every path that starts with `prefix`. */
  forget(prefix: string): void;
  /** Every request received whose path starts with `prefix` (default: all), oldest first. */
  requests(prefix?: string): RecordedRequest[];
  /** Forgets the recorded requests. */
  clearRequests(): void;
  /** Stops listening and drops every open connection. */
  close(): Promise<void>;
}

/** The lower-case hex SHA-256 of `bytes` (a string is hashed as UTF-8). */
export declare function sha256Hex(bytes: string | Uint8Array): string;
/** The test-only CA certificate (PEM) a stack trusts for the fixture. */
export declare function fixtureCaPem(): string;
/** The fixture's settings from `env`; throws on a value it cannot use. */
export declare function fixtureConfig(env?: Readonly<Record<string, string | undefined>>): FixtureConfig;
/** Starts the fixture; each config field can be overridden. Resolves once it listens. */
export declare function startModuleFixture(options?: Partial<FixtureConfig>): Promise<ModuleFixture>;
