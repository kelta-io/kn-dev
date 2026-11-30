/**
 * The web host's `Ink` port (kn-dev spec p2/45 R3; a security path with the rest of `host/`): an
 * `ink.render` effect becomes a PNG on a detached canvas (`OffscreenCanvas`, else a canvas element
 * never attached to the page), its bytes stay in the host's file table, and the core gets only the
 * handle, the size and the SHA-256. Strokes are normalized points of the pad; text is drawn in the
 * platform's system font. Nothing here sends anything: the core's `upload` effect does.
 */

/** What an `ink.render` asks for (core-effect.v1 `$defs/ink`). */
export interface InkRequest {
  readonly strokes?: readonly (readonly (readonly number[])[])[];
  readonly text?: string;
  /** The pad's size in points. */
  readonly width: number;
  readonly height: number;
  /** Pixels per point. */
  readonly scale: number;
  readonly background: string;
}

/** The render's limits (R14): 1200 × 400 pixels, 100 strokes of 1,000 points, 100 characters. */
const MAX_PIXELS = { width: 1200, height: 400 } as const;
const MAX_STROKES = 100;
const MAX_STROKE_POINTS = 1000;
const MAX_TEXT = 100;
const COLOR = /^#[0-9a-f]{6}$/;

/** The pixel size of a request, rounded; null when it is out of bounds. */
export function inkPixels(request: InkRequest): { width: number; height: number } | null {
  const { width, height, scale } = request;
  if (![width, height, scale].every((value) => typeof value === 'number' && Number.isFinite(value) && value > 0)) {
    return null;
  }
  const pixels = { width: Math.round(width * scale), height: Math.round(height * scale) };
  return pixels.width >= 1 &&
    pixels.height >= 1 &&
    pixels.width <= MAX_PIXELS.width &&
    pixels.height <= MAX_PIXELS.height
    ? pixels
    : null;
}

/** Whether the host renders `request`: one of strokes or text, in bounds, with a hex background. */
export function inkAllowed(request: InkRequest): boolean {
  if (inkPixels(request) === null || typeof request.background !== 'string' || !COLOR.test(request.background)) {
    return false;
  }
  const { strokes, text } = request;
  if ((strokes === undefined) === (text === undefined)) return false;
  if (text !== undefined) {
    return typeof text === 'string' && text.trim() !== '' && [...text].length <= MAX_TEXT;
  }
  return (
    Array.isArray(strokes) &&
    strokes.length <= MAX_STROKES &&
    strokes.every(
      (stroke) =>
        Array.isArray(stroke) &&
        stroke.length >= 1 &&
        stroke.length <= MAX_STROKE_POINTS &&
        stroke.every(
          (point) =>
            Array.isArray(point) &&
            point.length === 2 &&
            point.every((value) => typeof value === 'number' && value >= 0 && value <= 1),
        ),
    )
  );
}

/** The 2D drawing calls the port uses: an `OffscreenCanvas`'s or a canvas element's context. */
export type InkContext = Pick<
  CanvasRenderingContext2D,
  | 'fillStyle'
  | 'strokeStyle'
  | 'lineWidth'
  | 'lineCap'
  | 'lineJoin'
  | 'font'
  | 'textAlign'
  | 'textBaseline'
  | 'fillRect'
  | 'beginPath'
  | 'moveTo'
  | 'lineTo'
  | 'arc'
  | 'fill'
  | 'stroke'
  | 'fillText'
  | 'measureText'
>;

/** Draws `request` on `context` of `pixels`' size: the background, then the strokes or the text. */
export function drawInk(context: InkContext, request: InkRequest, pixels: { width: number; height: number }): void {
  context.fillStyle = request.background;
  context.fillRect(0, 0, pixels.width, pixels.height);
  context.fillStyle = '#000000';
  context.strokeStyle = '#000000';
  if (request.text !== undefined) {
    // The system font, sized to the pad's height and shrunk to fit its width.
    let size = Math.round(pixels.height * 0.4);
    const font = (px: number) => `${px}px system-ui, -apple-system, "Segoe UI", Roboto, sans-serif`;
    context.font = font(size);
    const room = pixels.width * 0.9;
    const measured = context.measureText(request.text).width;
    if (measured > room && measured > 0) {
      size = Math.max(8, Math.floor((size * room) / measured));
      context.font = font(size);
    }
    context.textAlign = 'center';
    context.textBaseline = 'middle';
    context.fillText(request.text, pixels.width / 2, pixels.height / 2);
    return;
  }
  const line = 2 * request.scale;
  context.lineWidth = line;
  context.lineCap = 'round';
  context.lineJoin = 'round';
  for (const stroke of request.strokes ?? []) {
    const at = (point: readonly number[]) => [(point[0] ?? 0) * pixels.width, (point[1] ?? 0) * pixels.height] as const;
    const [first, ...rest] = stroke;
    if (first === undefined) continue;
    const [x, y] = at(first);
    context.beginPath();
    if (rest.length === 0) {
      context.arc(x, y, line / 2, 0, Math.PI * 2);
      context.fill();
      continue;
    }
    context.moveTo(x, y);
    for (const point of rest) {
      const [px, py] = at(point);
      context.lineTo(px, py);
    }
    context.stroke();
  }
}

/** Renders `request` to a PNG on a detached canvas: `OffscreenCanvas` where it exists. */
export async function renderInk(request: InkRequest): Promise<Blob> {
  const pixels = inkPixels(request);
  if (pixels === null) throw new Error('ink out of bounds');
  if (typeof OffscreenCanvas !== 'undefined') {
    const canvas = new OffscreenCanvas(pixels.width, pixels.height);
    const context = canvas.getContext('2d');
    if (context === null) throw new Error('no 2d context');
    drawInk(context as unknown as InkContext, request, pixels);
    return canvas.convertToBlob({ type: 'image/png' });
  }
  const canvas = document.createElement('canvas');
  canvas.width = pixels.width;
  canvas.height = pixels.height;
  const context = canvas.getContext('2d');
  if (context === null) throw new Error('no 2d context');
  drawInk(context, request, pixels);
  return new Promise<Blob>((resolve, reject) =>
    canvas.toBlob((blob) => (blob === null ? reject(new Error('no png')) : resolve(blob)), 'image/png'),
  );
}
