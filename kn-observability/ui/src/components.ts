// kn-observability's components entry (kn-dev spec p5/17 C26): one `registerComponent` per
// component; the descriptors are the JSON files in `descriptors/`.
import { registerComponent } from '@kn/shell-api';
import { LogList } from './LogList.tsx';
import { RequestDetail } from './RequestDetail.tsx';
import { RequestList } from './RequestList.tsx';

export const requestList = registerComponent('kn-observability.request-list', RequestList);
export const requestDetail = registerComponent('kn-observability.request-detail', RequestDetail);
export const logList = registerComponent('kn-observability.log-list', LogList);
