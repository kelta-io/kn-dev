// A made-up two-page form for the tests: never a real official one.
import type { Inspection, PdfField } from './model.ts';

export const pdfField = (name: string, extra: Partial<PdfField> = {}): PdfField => ({
  name,
  label: null,
  kind: 'text',
  maxLength: null,
  required: false,
  readOnly: false,
  multiline: false,
  options: [],
  boxes: [],
  ...extra,
});

export const box = (x: number, y: number, onValue: string | null = null, extra: object = {}) => ({
  page: 1,
  x,
  y,
  width: onValue === null ? 100 : 8,
  height: onValue === null ? 14 : 8,
  border: 'none',
  onValue,
  ...extra,
});

export const INSPECTION: Inspection = {
  pageCount: 2,
  sizes: [
    { number: 1, width: 600, height: 800 },
    { number: 2, width: 600, height: 800 },
  ],
  fields: [
    pdfField('form[0].page1[0].f1_01[0]', { label: 'Full name', required: true, maxLength: 40, boxes: [box(50, 100)] }),
    pdfField('form[0].page1[0].f1_02[0]', { boxes: [box(50, 130)] }),
    pdfField('plan', {
      kind: 'radio',
      label: 'Plan',
      options: ['basic', 'full'],
      boxes: [box(50, 160, 'basic'), box(120, 160, 'full')],
    }),
    pdfField('form[0].page1[0].c1_1[0]', { kind: 'checkbox', label: 'Weekly', boxes: [box(50, 200, '1')] }),
    pdfField('form[0].page1[0].c1_1[1]', { kind: 'checkbox', label: 'Monthly', boxes: [box(120, 200, '2')] }),
    pdfField('form[0].page1[0].c1_1[2]', { kind: 'checkbox', label: 'Yearly', boxes: [box(190, 200, '3')] }),
    pdfField('extra1', { kind: 'checkbox', boxes: [box(50, 230, 'Yes')] }),
    pdfField('extra2', { kind: 'checkbox', boxes: [box(70, 230, 'Yes')] }),
    pdfField('sign', { kind: 'signature', boxes: [box(50, 700)] }),
    pdfField('print', { kind: 'other', boxes: [box(500, 10)] }),
    pdfField('notes', { multiline: true, boxes: [box(50, 100, null, { page: 2, height: 60, border: 'box' })] }),
  ],
};
