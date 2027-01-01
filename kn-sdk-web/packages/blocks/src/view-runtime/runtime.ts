// The runtime context on its own (kn-dev spec p2/46 R36): the shell mounts it at boot, and a module
// of its own keeps the view registry and every block it imports out of the shell's entry graph (B5).
import type { CoreRuntime } from '@kn/ui-core';
import { type ComponentType, createContext, type ReactNode } from 'react';

/** The runtime a host gives every view of its workspace (one `UiCore`, R36). */
export const CoreRuntimeContext = createContext<CoreRuntime | null>(null);

/**
 * How a block draws one of its child nodes: the open view's `NodeView`, given by `CoreView`. A
 * block that holds child nodes (`kn.record-detail`'s groups and tabs) reads it here rather than
 * importing `CoreView`, so a record page outside a view never loads the view registry. Outside a
 * view it is null, and such a block has no child nodes to draw.
 */
export const ChildNodeContext = createContext<ComponentType<{ readonly id: string }> | null>(null);

/**
 * The drawer the node is drawn in (kn-dev spec p8/28 R20): sends `$close` to it, as the drawer's
 * own close button does. Null outside a drawer. A `kn.record-form`'s `cancel {close: true}` uses it.
 */
export const DrawerCloseContext = createContext<(() => void) | null>(null);

/**
 * What stands in place of a report page's own head (kn-dev spec p11/04 R25): the report builder's
 * title, which is edited where it stands. Undefined everywhere else: the page draws its own.
 */
export const ReportHeadContext = createContext<ReactNode>(undefined);

/**
 * Whether a report page shows its choices (kn-dev spec p11/06 R28): the picture of a message is built
 * with the schedule's, which are chosen beside it.
 */
export const ReportChoicesContext = createContext(true);
