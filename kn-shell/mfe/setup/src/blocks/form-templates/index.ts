// The form template editor (kn-dev spec p6/17 R37–R39): its own entry, so its code loads on the
// form template edit route only. The New page (R36) imports `NewFormTemplate.tsx`.
import { defineBlock } from '../define.ts';
import { FormTemplateEditor } from './FormTemplateEditor.tsx';

export const formTemplateEditorBlock = defineBlock('kn.form-template-editor', FormTemplateEditor);
