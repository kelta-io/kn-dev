// The shared core's realtime frames on the tab's socket (kn-dev spec p2/46 R40; a security path).
// The core asks for view watches and collections as `realtime.v1` frames (`realtime.send`). Here
// they go through the tab's registry, which already owns the socket, the token, reconnects and the
// view-frame checks (`viewFrames.ts`). What the registry reports goes back to the core as frames
// under the core's own subscription ids: an ack is `view.subscribed`, a closing event its frame, a
// lost socket or token the host events `disconnected` and `credentialsLost`. The core decides what
// each one means for the page; the socket's own ids never reach it.
import type { CollectionFrames, RealtimeFrames, RealtimeRegistry, ViewWatchPort } from './provider.tsx';
import type { ViewWatchEvent } from './viewFrames.ts';

export type CoreFrame = Readonly<Record<string, unknown>> & { readonly type: string };

export interface CoreRealtime {
  /** A `realtime.send` frame of the core. */
  send(frame: unknown): void;
  /** Retires every watch and collection the core holds. */
  stop(): void;
}

interface Watch {
  readonly retire: () => void;
  readonly generation: string;
  sequence: number;
}

function generationId(): string {
  // A lease id for the frames this bridge writes: the core compares only the subscription id.
  return crypto.randomUUID();
}

/**
 * Bridges one core to the tab's realtime registry; `deliver` hands a frame to the core. Without a
 * registry (no `API_ACCESS`), every watch is refused at once as unavailable, as today's gate did.
 */
export function bridgeCoreRealtime(
  registry: (RealtimeRegistry & RealtimeFrames) | null,
  watches: ViewWatchPort | null,
  deliver: (frame: CoreFrame) => void,
): CoreRealtime {
  const views = new Map<string, Watch>();
  const collections = new Map<string, () => void>();

  function frame(id: string, watch: Watch, body: Record<string, unknown> & { type: string }): CoreFrame {
    watch.sequence += 1;
    return { ...body, subscriptionId: id, watchGeneration: watch.generation, sequence: String(watch.sequence) };
  }

  function heard(id: string, event: ViewWatchEvent): void {
    const watch = views.get(id);
    if (watch === undefined) return;
    if (event.kind === 'acked') {
      deliver(frame(id, watch, { type: 'view.subscribed' }));
      return;
    }
    // Every other event ends the watch: the core opens a new one if it re-admits.
    views.delete(id);
    switch (event.kind) {
      case 'invalidated':
        deliver(frame(id, watch, { type: 'view.invalidated', reason: event.reason }));
        return;
      case 'denied':
        deliver(frame(id, watch, { type: 'view.denied', code: 'VIEW_NOT_FOUND' }));
        return;
      case 'unavailable':
      case 'unsupported':
        deliver(frame(id, watch, { type: 'view.unavailable' }));
        return;
      case 'lost':
        if (event.cause === 'token') {
          deliver({ type: 'credentialsLost' });
        } else if (event.cause === 'disconnect') {
          deliver({ type: 'disconnected' });
        } else {
          // A gap or a malformed frame: the watch can no longer vouch for the view.
          deliver(frame(id, watch, { type: 'view.invalidated', reason: 'resync' }));
        }
        return;
    }
  }

  function collectionFrames(frames: CollectionFrames): void {
    if (frames.kind === 'stale') {
      deliver({ type: 'resync' });
      return;
    }
    for (const change of frames.changes) deliver(change as unknown as CoreFrame);
  }

  return {
    send(value) {
      if (typeof value !== 'object' || value === null) return;
      const sent = value as Readonly<Record<string, unknown>>;
      switch (sent.type) {
        case 'view.subscribe': {
          const id = sent.subscriptionId;
          const view = sent.view;
          if (typeof id !== 'string' || typeof view !== 'string' || views.has(id)) return;
          if (watches === null) {
            queueMicrotask(() => deliver({ type: 'view.unavailable', subscriptionId: id }));
            return;
          }
          const watch: Watch = { retire: () => {}, generation: generationId(), sequence: 0 };
          views.set(id, watch);
          const retire = watches.watchView(view, (event) => heard(id, event));
          (watch as { retire: () => void }).retire = retire;
          return;
        }
        case 'view.unsubscribe': {
          const id = sent.subscriptionId;
          if (typeof id !== 'string') return;
          views.get(id)?.retire();
          views.delete(id);
          return;
        }
        case 'subscribe': {
          const collection = sent.collection;
          if (typeof collection !== 'string' || registry === null || collections.has(collection)) return;
          const release = registry.hold(collection);
          const stop = registry.listen(collection, collectionFrames);
          collections.set(collection, () => {
            stop();
            release();
          });
          return;
        }
        case 'unsubscribe': {
          const collection = sent.collection;
          if (typeof collection !== 'string') return;
          collections.get(collection)?.();
          collections.delete(collection);
          return;
        }
        default:
          return;
      }
    },
    stop() {
      for (const watch of views.values()) watch.retire();
      views.clear();
      for (const release of collections.values()) release();
      collections.clear();
    },
  };
}
