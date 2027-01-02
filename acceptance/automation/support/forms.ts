/**
 * Support for the P6.17 form documents cases (kn-dev specs/p6/17-form-documents.md §6): the paths
 * and a small PDF form, written object by object, so no official form is in the repository.
 */

export const FORM_TEMPLATES = '/api/form-templates';
export const FORM_INSPECTIONS = '/api/form-template-inspections';
export const FORM_PREVIEWS = '/api/form-template-previews';

export interface FormPdfOptions {
  /** Drawn at the top of every page: another title is another PDF. ASCII without `(`, `)` or `\`. */
  readonly title?: string;
  /** Letter pages; the fields are on the first. */
  readonly pages?: number;
  /** Text fields from the top down, 40 points apart: the first at x 180, y 100, 240 by 18. */
  readonly textFields?: readonly string[];
  /** Checkboxes under the text fields, whose value is `Yes` when on. */
  readonly checkboxes?: readonly string[];
}

const LETTER = { width: 612, height: 792 };

function plain(text: string): string {
  if (!/^[\x20-\x7e]*$/.test(text) || /[()\\]/.test(text)) throw new Error(`not a plain PDF string: ${text}`);
  return text;
}

function stream(data: string, entries = ''): string {
  return `<<${entries}/Length ${data.length}>>stream\n${data}\nendstream`;
}

/**
 * A PDF with an AcroForm, base64: by default one Letter page with the text fields `name` and `ssn`
 * and the checkbox `agree`, each with its name printed beside it.
 */
export function formPdf(options: FormPdfOptions = {}): string {
  const { title = 'Acceptance form', pages = 1, textFields = ['name', 'ssn'], checkboxes = ['agree'] } = options;
  // Objects are numbered from 1 in this order; the catalog and the page tree are set at the end.
  const objects: string[] = ['', ''];
  const add = (object: string): string => `${objects.push(object)} 0 R`;
  const font = add('<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>');
  const mark = '/Type/XObject/Subtype/Form/BBox[0 0 12 12]';
  const on = add(stream('1 w 2 2 m 10 10 l 2 10 m 10 2 l S', mark));
  const off = add(stream('', mark));

  let content = '';
  let y = 100;
  const label = (name: string) => {
    content += `BT /F1 11 Tf 60 ${LETTER.height - y - 13} Td (${plain(name)}) Tj ET\n`;
  };
  // A PDF's own y runs up from the page's bottom.
  const widget = (name: string, width: number, height: number, entries: string): string => {
    const rect = `180 ${LETTER.height - y - height} ${180 + width} ${LETTER.height - y}`;
    label(name);
    y += 40;
    return add(`<</Type/Annot/Subtype/Widget/F 4/T(${plain(name)})/Rect[${rect}]${entries}>>`);
  };
  const fields = [
    ...textFields.map((name) => widget(name, 240, 18, '/FT/Tx/DA(/F1 11 Tf 0 g)')),
    ...checkboxes.map((name) => widget(name, 12, 12, `/FT/Btn/V/Off/AS/Off/AP<</N<</Yes ${on}/Off ${off}>>>>`)),
  ].join(' ');

  const kids = Array.from({ length: pages }, (_, index) => {
    const heading = `BT /F1 16 Tf 60 732 Td (${plain(title)}) Tj ET\n`;
    const contents = add(stream(index === 0 ? heading + content : heading));
    return add(
      `<</Type/Page/Parent 2 0 R/MediaBox[0 0 ${LETTER.width} ${LETTER.height}]` +
        `/Resources<</Font<</F1 ${font}>>>>/Contents ${contents}${index === 0 ? `/Annots[${fields}]` : ''}>>`,
    );
  });
  objects[0] = `<</Type/Catalog/Pages 2 0 R/AcroForm<</Fields[${fields}]/DR<</Font<</F1 ${font}>>>>>>>>`;
  objects[1] = `<</Type/Pages/Kids[${kids.join(' ')}]/Count ${pages}>>`;

  // Every character is ASCII, so a string index is a byte offset.
  let pdf = '%PDF-1.7\n';
  const offsets = objects.map((object, index) => {
    const offset = pdf.length;
    pdf += `${index + 1} 0 obj\n${object}\nendobj\n`;
    return offset;
  });
  const table = pdf.length;
  pdf += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  for (const offset of offsets) pdf += `${String(offset).padStart(10, '0')} 00000 n \n`;
  pdf += `trailer\n<</Size ${objects.length + 1}/Root 1 0 R>>\nstartxref\n${table}\n%%EOF\n`;
  return Buffer.from(pdf, 'latin1').toString('base64');
}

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
