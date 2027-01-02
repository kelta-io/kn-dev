// The mail template editor (kn-dev spec p8/45 R37) and its New page: an entry of their own, so
// their code loads on the mail template routes only.
import { defineBlock } from '../define.ts';
import { MessageTemplateEditor } from './MessageTemplateEditor.tsx';
import { NewMessageTemplate } from './NewMessageTemplate.tsx';

export const messageTemplateEditorBlock = defineBlock('kn.message-template-editor', MessageTemplateEditor);
export const messageTemplateNewBlock = defineBlock('kn.message-template-new', NewMessageTemplate);
