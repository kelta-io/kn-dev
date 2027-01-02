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
