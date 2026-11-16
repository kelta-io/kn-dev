// The flow designer's blocks (kn-dev spec p3/13 C2, D1): their own entry, so the canvas libraries
// load in this chunk only, on the flow routes.
import { defineBlock } from '../define.ts';
import { FlowDesigner } from './FlowDesigner.tsx';
import { FlowRun } from './FlowRun.tsx';
import { JobRuns } from './JobRuns.tsx';

export const flowDesignerBlock = defineBlock('kn.flow-designer', FlowDesigner);
export const flowRunBlock = defineBlock('kn.flow-run', FlowRun);
export const jobRunsBlock = defineBlock('kn.job-runs', JobRuns);
