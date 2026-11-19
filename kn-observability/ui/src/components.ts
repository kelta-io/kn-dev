// kn-observability's components entry (kn-dev spec p5/17 C26, spec p5/18 C15): one
// `registerComponent` per component; the descriptors are the JSON files in `descriptors/`.
import { registerComponent } from '@kn/shell-api';
import { EndpointTable } from './EndpointTable.tsx';
import { LogList } from './LogList.tsx';
import { MetricChart } from './MetricChart.tsx';
import { MetricRange } from './MetricRange.tsx';
import { MetricSummary } from './MetricSummary.tsx';
import { RequestDetail } from './RequestDetail.tsx';
import { RequestList } from './RequestList.tsx';

export const requestList = registerComponent('kn-observability.request-list', RequestList);
export const requestDetail = registerComponent('kn-observability.request-detail', RequestDetail);
export const logList = registerComponent('kn-observability.log-list', LogList);
export const metricRange = registerComponent('kn-observability.metric-range', MetricRange);
export const metricSummary = registerComponent('kn-observability.metric-summary', MetricSummary);
export const metricChart = registerComponent('kn-observability.metric-chart', MetricChart);
export const endpointTable = registerComponent('kn-observability.endpoint-table', EndpointTable);
