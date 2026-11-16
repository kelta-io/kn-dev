// The view runtime's adapters the shell installs (spec p2/29 Q2; kn-dev spec p3/12 C13): `flow`, whose
// `flow.launch` reads the flow, confirms with its display name and launches a run. An adapter the
// shell does not install fails closed (`VIEW_ACTION_FAILED`). Every `ViewRuntime` the shell mounts
// takes this one table: a route's view, a slot's view and the setup chrome.
import { createFlowAdapter, type ViewAdapters } from '@kn/blocks/view-runtime';

export const VIEW_ADAPTERS: ViewAdapters = { flow: createFlowAdapter() };
