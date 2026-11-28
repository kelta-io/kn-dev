/**
 * The frame document of `kn.html-document` (kn-dev spec p4/16 G8; a security path). The HTML is
 * the server's sanitized markup (mail, an imported page), shown in a frame that can do nothing:
 * the `sandbox` attribute is the empty string (no script, form, popup or same origin), the frame's
 * own CSP blocks every request but `data:` images and inline style, and it sends no referrer. The
 * sanitizer is half the defence; this frame does not depend on it. Remote images stay parked as
 * `data-kn-remote-src` until the reader asks: Load images rewrites that attribute to `src` in the
 * string (no parse) and widens `img-src` to `data: https:`. `cid:` images stay placeholders.
 */

/** The frame's CSP while remote images are blocked (exactly this text). */
export const CSP_BLOCKED =
  "default-src 'none'; img-src data:; style-src 'unsafe-inline'; font-src 'none'; form-action 'none'; base-uri 'none'";

/** The frame's CSP after Load images: only `img-src` widens, to `data: https:`. */
export const CSP_IMAGES =
  "default-src 'none'; img-src data: https:; style-src 'unsafe-inline'; font-src 'none'; form-action 'none'; base-uri 'none'";

/**
 * The frame document's own style, fixed: system colors (the host's sheet is not in the frame),
 * images no wider than the frame, and a dashed placeholder for an image with no `src` (a parked
 * remote image or a `cid:` image).
 */
const FRAME_STYLE =
  'html{color-scheme:light}body{margin:0;padding:12px;background:Canvas;color:CanvasText;font:14px/1.5 system-ui,sans-serif;overflow-wrap:anywhere}img{max-width:100%;height:auto}img:not([src]){display:inline-block;min-width:16px;min-height:16px;outline:1px dashed GrayText}table{max-width:100%}pre{white-space:pre-wrap}';

export const HEIGHT_MIN = 120;
export const HEIGHT_MAX = 2000;
export const HEIGHT_DEFAULT = 480;

/**
 * Each parked remote image's `data-kn-remote-src="…"` becomes `src="…"`, and nothing else
 * changes. A plain string replace: the attribute name must follow whitespace, as the sanitizer
 * writes it; a value never holds a raw `"` (the sanitizer escapes it), so the match cannot start
 * inside another attribute's value.
 */
export function loadRemoteImages(html: string): string {
  return html.replace(/(\s)data-kn-remote-src="/g, '$1src="');
}

/**
 * The frame's whole document: its CSP, no referrer, its style, then `html` as given. The CSP meta
 * comes first, right after `<head>`: the shell's Trusted Types `default` policy accepts a `srcdoc`
 * only in that form (kn-shell `src/boot/trustedTypes.ts`).
 */
export function frameDocument(html: string, images: boolean): string {
  return [
    '<!doctype html><html><head>',
    `<meta http-equiv="Content-Security-Policy" content="${images ? CSP_IMAGES : CSP_BLOCKED}">`,
    '<meta charset="utf-8">',
    '<meta name="referrer" content="no-referrer">',
    `<style>${FRAME_STYLE}</style>`,
    `</head><body>${images ? loadRemoteImages(html) : html}</body></html>`,
  ].join('');
}

/** The frame's height: an integer clamped to the bounds, else the default. */
export function frameHeight(value: unknown): number {
  if (typeof value !== 'number' || !Number.isInteger(value)) {
    return HEIGHT_DEFAULT;
  }
  return Math.min(HEIGHT_MAX, Math.max(HEIGHT_MIN, value));
}
