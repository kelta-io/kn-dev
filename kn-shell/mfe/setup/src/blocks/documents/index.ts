// The document template editor (kn-dev spec p6/12 C32): its own entry, so its code loads in this
// chunk only, on the template edit route.
import { defineBlock } from '../define.ts';
import { DocumentTemplateEditor } from './DocumentTemplateEditor.tsx';

export const documentTemplateEditorBlock = defineBlock('kn.document-template-editor', DocumentTemplateEditor);
