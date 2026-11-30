// A host block's draft (kn-dev spec p2/41 → Drafts): what a setup block such as `kn.collection-wizard` was
// typing, kept by the host for the life of the view's route, so a close and reopen keeps it. The
// shared core holds no draft of a host block's own state; only setup views get a port.
import { createContext, useContext, useMemo } from 'react';

export interface ViewDraftPort {
  read(nodeId: string): Readonly<Record<string, unknown>> | undefined;
  write(nodeId: string, values: Readonly<Record<string, unknown>>): void;
}

export const ViewDraftContext = createContext<ViewDraftPort | null>(null);

export interface NodeDraft {
  /** The node's last kept draft, if any. */
  readonly draft: Readonly<Record<string, unknown>> | undefined;
  /** Keeps the node's draft; absent where the host keeps none. */
  readonly onDraft?: ((values: Readonly<Record<string, unknown>>) => void) | undefined;
}

/** The draft the host keeps for `nodeId`. */
export function useNodeDraft(nodeId: string): NodeDraft {
  const port = useContext(ViewDraftContext);
  return useMemo(
    () =>
      port === null
        ? { draft: undefined }
        : {
            draft: port.read(nodeId),
            onDraft: (values: Readonly<Record<string, unknown>>) => port.write(nodeId, values),
          },
    [port, nodeId],
  );
}

/** A draft port over one map: the host's for one route's view. */
export function memoryDrafts(): ViewDraftPort {
  const drafts = new Map<string, Readonly<Record<string, unknown>>>();
  return { read: (nodeId) => drafts.get(nodeId), write: (nodeId, values) => void drafts.set(nodeId, values) };
}
