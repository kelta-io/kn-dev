// The document template editor (kn-dev spec p6/12 C32) and the New page's form (spec p6/17 R36):
// their own entry, so their code loads in this chunk only, on the template routes.
import { defineBlock } from '../define.ts';
import { DocumentTemplateEditor } from './DocumentTemplateEditor.tsx';
import { NewTemplate } from './NewTemplate.tsx';

export const documentTemplateEditorBlock = defineBlock('kn.document-template-editor', DocumentTemplateEditor);
export const documentTemplateNewBlock = defineBlock('kn.document-template-new', NewTemplate);
