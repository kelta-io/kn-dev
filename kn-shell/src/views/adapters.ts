// The view runtime's adapters the shell installs (spec p2/29 Q2): `flow` (kn-dev spec p3/12 C13),
// whose `flow.launch` reads the flow, confirms with its display name and launches a run; and
// `module` (kn-dev spec p6/06 C15), which calls any installed module's direct action
// (`<moduleId>.<key>`) with `POST /api/module-action-calls` as the signed-in user. An adapter the
// shell does not install fails closed (`VIEW_ADAPTER_UNAVAILABLE`). Every `ViewRuntime` the shell
// mounts takes this one table: a route's view, a slot's view and the setup chrome.
import { createFlowAdapter, createModuleAdapter, type ViewAdapters } from '@kn/blocks/view-runtime';

export const VIEW_ADAPTERS: ViewAdapters = { flow: createFlowAdapter(), module: createModuleAdapter() };
