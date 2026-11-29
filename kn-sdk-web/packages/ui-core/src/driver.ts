/**
 * The TS driver (kn-dev spec p2/46 R16): the web's loop over the core's synchronous
 * `handle(inputJson, now) → outputJson`. It hands each patch to the renderer, runs `timer` with
 * `setTimeout`, gives every answered effect its own `AbortController` (a `cancel` aborts it), and
 * passes the rest to the host (`host/`). Every answer goes back as the next input, as JSON text.
 */
import { execute, FileTable, type Host } from './host/index.ts';
import type { AnswerResult, CoreEffect, CoreInput, CoreOutput, RenderPatch } from './types.ts';

/** The core as the driver calls it: the WASM's `UiCore`, or a fake in tests. */
export interface CoreHandle {
  handle(input: string, now?: string): string;
  free?(): void;
}

export interface DriverOptions {
  readonly core: CoreHandle;
  readonly host: Host;
  /** Called with each patch, in order. */
  readonly onPatch: (patch: RenderPatch) => void;
  /** The current instant, RFC 3339; the core never reads a clock. */
  readonly now?: () => string;
  readonly setTimeout?: (run: () => void, ms: number) => unknown;
  readonly clearTimeout?: (handle: unknown) => void;
}

export interface Driver {
  /** Hands one input to the core and carries out what it asks for; answers the core's output. */
  send(input: CoreInput): CoreOutput;
  /** Aborts every pending effect and stops answering. */
  dispose(): void;
}

export function createDriver(options: DriverOptions): Driver {
  const now = options.now ?? (() => new Date().toISOString());
  const later = options.setTimeout ?? ((run: () => void, ms: number) => globalThis.setTimeout(run, ms));
  const stop = options.clearTimeout ?? ((handle: unknown) => globalThis.clearTimeout(handle as number));
  const controllers = new Map<string, AbortController>();
  const timers = new Map<string, unknown>();
  const files = new FileTable();
  let disposed = false;

  function answer(id: string, result: AnswerResult): void {
    if (disposed || !controllers.delete(id)) return;
    send({ kind: 'answer', id, result });
  }

  function run(effect: CoreEffect): void {
    switch (effect.kind) {
      case 'timer': {
        const { id, afterMs } = effect as { id: string; afterMs: number };
        controllers.set(id, new AbortController());
        timers.set(
          id,
          later(() => {
            timers.delete(id);
            answer(id, { fired: true });
          }, afterMs),
        );
        return;
      }
      case 'cancel': {
        const { id } = effect as { id: string };
        controllers.get(id)?.abort();
        controllers.delete(id);
        const timer = timers.get(id);
        if (timer !== undefined) {
          stop(timer);
          timers.delete(id);
        }
        return;
      }
      default: {
        const controller = new AbortController();
        const pending = execute(options.host, effect, controller.signal, files);
        if (pending === null) return;
        controllers.set(pending.id, controller);
        void pending.answer.then((result) => answer(pending.id, result));
      }
    }
  }

  function send(input: CoreInput): CoreOutput {
    if (disposed) return { patches: [], effects: [] } as unknown as CoreOutput;
    const output = JSON.parse(options.core.handle(JSON.stringify(input), now())) as CoreOutput;
    for (const patch of output.patches) options.onPatch(patch);
    for (const effect of output.effects) run(effect);
    return output;
  }

  return {
    send,
    dispose() {
      disposed = true;
      for (const controller of controllers.values()) controller.abort();
      for (const timer of timers.values()) stop(timer);
      controllers.clear();
      timers.clear();
      files.clear();
      options.core.free?.();
    },
  };
}
