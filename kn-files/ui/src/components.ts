// kn-files' components entry (kn-dev spec p6/04 C15): one `registerComponent` per component; the
// descriptors are the JSON files in `descriptors/`.
import { registerComponent } from '@kn/shell-api';
import { Attachments } from './Attachments.tsx';

export const attachments = registerComponent('kn-files.attachments', Attachments);
