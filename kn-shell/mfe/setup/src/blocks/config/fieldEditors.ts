// The field editors `kn.config-editor`'s `fieldEditors` prop may name (kn-dev spec p5/05 C14): a
// component key of the catalog to the code that edits one field in place of its generic control.
// A view picks which field gets which editor as data; this table only says which keys have code.
import type { FieldEditor } from '@kn/blocks';
import { MfaRuleEditor } from '../../core/mfaRule.tsx';
import { RouteTargetEditor } from '../routes/RouteTarget.tsx';

export const FIELD_EDITORS: Readonly<Record<string, FieldEditor>> = {
  'core.auth-methods.mfa-rule': MfaRuleEditor,
  'kn.route-target': RouteTargetEditor,
};
