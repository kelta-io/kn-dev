// The field editors `kn.config-editor`'s `fieldEditors` prop may name (kn-dev spec p5/05 C14): a
// component key of the catalog to the code that edits one field in place of its generic control.
// A view picks which field gets which editor as data; this table only says which keys have code.
import type { FieldEditor } from '@kn/blocks';
import { FieldDisplayFieldEditor } from '../../core/fieldDisplay.tsx';
import { GlobalPicklistValuesEditor } from '../../core/globalPicklistValues.tsx';
import { MfaRuleEditor } from '../../core/mfaRule.tsx';
import { RouteTargetEditor } from '../routes/RouteTarget.tsx';

export const FIELD_EDITORS: Readonly<Record<string, FieldEditor>> = {
  'core.auth-methods.mfa-rule': MfaRuleEditor,
  // kn-dev spec p8/14 R27: a `fields` item's `display`.
  'core.fields.display': FieldDisplayFieldEditor,
  // R28: a global picklist's `values`, with Add countries.
  'core.global-picklists.values': GlobalPicklistValuesEditor,
  // kn-dev spec p2/33 R32: a route's `target`.
  'kn.route-target': RouteTargetEditor,
};
