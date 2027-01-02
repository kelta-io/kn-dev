/**
 * Support for the P6.17 form documents cases (kn-dev specs/p6/17-form-documents.md §6): the paths
 * and the small PDF form of `acceptance/support/form-pdf.ts`.
 */

export const FORM_TEMPLATES = '/api/form-templates';
export const FORM_INSPECTIONS = '/api/form-template-inspections';
export const FORM_PREVIEWS = '/api/form-template-previews';

export { formPdf, type FormPdfOptions } from '../../support/form-pdf';

export const FORM_DOCUMENTS = '/api/form-documents';
export const FORM_REVIEWS = '/api/form-reviews';

/** A box on the first page, `y` points from its top. */
export function at(y: number, page = 1): Record<string, number> {
  return { page, x: 180, y, width: 240, height: 18 };
}

type Node = Record<string, unknown>;

/** A paragraph of a layout: plain text, or the given inlines. */
export const words = (...content: readonly (string | Node)[]): Node => ({
  type: 'paragraph',
  content: content.map((part) => (typeof part === 'string' ? { type: 'text', text: part } : part)),
});

/** One row of a grid with one column and an exact height in millimetres. */
export const exactRow = (height: number, ...blocks: readonly Node[]): Node => ({ height: { exact: height }, cells: [{ blocks }] });

export const oneColumn = (...rows: readonly Node[]): Node => ({ type: 'grid', columns: [{ fr: 1 }], rows });
