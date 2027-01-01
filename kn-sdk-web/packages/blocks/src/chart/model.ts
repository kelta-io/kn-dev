/** `kn.chart`'s model once its source answered, and the pixels `kn-chart` gives for it. */
import type { RenderModelChart } from '@kn/protocol';
import type { ChartGeometry } from '@kn/ui-core';

export type ReadyChart = Extract<RenderModelChart, { data: 'ready' }>;
export type { ChartGeometry };
