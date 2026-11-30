/**
 * The web's `Scanner` port (kn-dev spec p2/45 R1, R31, §5 Q1; a security path): the
 * `BarcodeDetector` API over `getUserMedia`, in a WAI-ARIA dialog with a viewfinder, its text
 * alternative and Cancel. Offered only where both APIs exist; no decoder library. The camera
 * stream stops when the dialog closes, whatever closed it.
 */

/** A `scanner.scan` effect's request: the formats to read and the dialog's copy (the core's). */
export interface ScanRequest {
  readonly formats: readonly string[];
  readonly prompt: string;
  readonly cancelLabel: string;
  readonly viewfinderText: string;
}

/** What a scan read; `null` is a cancel. */
export interface ScanResult {
  readonly format: string;
  readonly text: string;
}

/** R1's format names and `BarcodeDetector`'s. */
const FORMATS: Readonly<Record<string, string>> = {
  qr: 'qr_code',
  'ean-13': 'ean_13',
  'ean-8': 'ean_8',
  'upc-a': 'upc_a',
  'upc-e': 'upc_e',
  'code-128': 'code_128',
  'code-39': 'code_39',
  itf: 'itf',
  'data-matrix': 'data_matrix',
  pdf417: 'pdf417',
};

/** How often the viewfinder's frame is read, in milliseconds. */
const INTERVAL_MS = 250;

interface Detected {
  readonly format: string;
  readonly rawValue: string;
}

interface Detector {
  detect(source: HTMLVideoElement): Promise<readonly Detected[]>;
}

type DetectorClass = new (options: { formats: string[] }) => Detector;

function detectorClass(): DetectorClass | undefined {
  const found = (globalThis as { BarcodeDetector?: unknown }).BarcodeDetector;
  return typeof found === 'function' ? (found as DetectorClass) : undefined;
}

/** Whether this browser can scan: `BarcodeDetector` and a camera API both exist. */
export function scannerAvailable(): boolean {
  return (
    detectorClass() !== undefined &&
    typeof navigator !== 'undefined' &&
    typeof navigator.mediaDevices?.getUserMedia === 'function'
  );
}

/** R1's name for a `BarcodeDetector` format, or `undefined` for one R1 does not list. */
function knFormat(detected: string): string | undefined {
  return Object.keys(FORMATS).find((name) => FORMATS[name] === detected);
}

/**
 * Opens the camera dialog and resolves the first code read in one of `request.formats`, or
 * `null` when the user cancels, the camera is refused or `signal` aborts.
 */
export async function webScan(request: ScanRequest, signal: AbortSignal): Promise<ScanResult | null> {
  const Detector = detectorClass();
  if (Detector === undefined || signal.aborted) return null;
  const formats = request.formats.map((name) => FORMATS[name]).filter((name): name is string => name !== undefined);
  if (formats.length === 0) return null;
  let stream: MediaStream;
  try {
    stream = await navigator.mediaDevices.getUserMedia({ video: { facingMode: 'environment' }, audio: false });
  } catch {
    return null;
  }
  const detector = new Detector({ formats });
  const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;

  return new Promise<ScanResult | null>((resolve) => {
    const dialog = document.createElement('div');
    const titleId = `kn-scanner-${Math.random().toString(36).slice(2)}`;
    dialog.setAttribute('role', 'dialog');
    dialog.setAttribute('aria-modal', 'true');
    dialog.setAttribute('aria-labelledby', titleId);
    dialog.dataset.testid = 'kn-scanner-dialog';
    dialog.className = 'fixed inset-0 z-50 flex flex-col items-center justify-center gap-3 bg-bg p-4';
    const title = document.createElement('h2');
    title.id = titleId;
    title.className = 'font-medium text-fg text-lg';
    title.textContent = request.prompt;
    const video = document.createElement('video');
    video.setAttribute('aria-hidden', 'true');
    video.muted = true;
    video.playsInline = true;
    video.className = 'max-h-[60vh] w-full max-w-md rounded-md bg-muted object-cover';
    // The viewfinder's text alternative (R31): what the video shows, for a screen reader.
    const alternative = document.createElement('p');
    alternative.className = 'text-muted-fg text-sm';
    alternative.textContent = request.viewfinderText;
    const cancel = document.createElement('button');
    cancel.type = 'button';
    cancel.className = 'min-h-11 rounded-md border border-input-border px-4 text-sm';
    cancel.textContent = request.cancelLabel;
    dialog.append(title, video, alternative, cancel);

    let done = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const finish = (result: ScanResult | null) => {
      if (done) return;
      done = true;
      if (timer !== undefined) clearTimeout(timer);
      for (const track of stream.getTracks()) track.stop();
      signal.removeEventListener('abort', onAbort);
      dialog.remove();
      opener?.focus();
      resolve(result);
    };
    const onAbort = () => finish(null);
    signal.addEventListener('abort', onAbort);
    cancel.addEventListener('click', () => finish(null));
    dialog.addEventListener('keydown', (event) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        finish(null);
      } else if (event.key === 'Tab') {
        // Cancel is the dialog's one control: focus stays on it.
        event.preventDefault();
        cancel.focus();
      }
    });

    const read = async () => {
      if (done) return;
      try {
        if (video.readyState >= 2) {
          for (const code of await detector.detect(video)) {
            const format = knFormat(code.format);
            if (format !== undefined && code.rawValue !== '') {
              finish({ format, text: code.rawValue });
              return;
            }
          }
        }
      } catch {
        // A frame that cannot be read yet: try the next one.
      }
      if (!done) timer = setTimeout(read, INTERVAL_MS);
    };

    document.body.append(dialog);
    cancel.focus();
    video.srcObject = stream;
    video.play().catch(() => {});
    timer = setTimeout(read, INTERVAL_MS);
  });
}
