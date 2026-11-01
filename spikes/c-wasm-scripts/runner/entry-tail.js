// javy entry: stdin carries the request JSON, stdout the response JSON, stderr the script's
// console output. `core` (runner/core.js) is prepended by scripts/build-engine.sh.
// The response is written before javy drains the promise job queue (it does so after the
// top level returns), so a job cannot change the result. GraalJS drains jobs first; closing
// that needs a custom javy plugin that drains between start() and finish() (see RESULT.md).
// A javy WIT export (`finish`) does not work: javy re-evaluates the module per export call.
const io = (typeof Javy.IO === 'object' && Javy.IO) ? Javy.IO : Javy;
const readSync = io.readSync;
const writeSync = io.writeSync;
const encoder = new TextEncoder();
const decoder = new TextDecoder();

function readAll(fd) {
  const chunks = [];
  let total = 0;
  for (;;) {
    const buf = new Uint8Array(16384);
    const n = readSync(fd, buf);
    if (n <= 0) break;
    chunks.push(buf.subarray(0, n));
    total += n;
  }
  const out = new Uint8Array(total);
  let off = 0;
  for (const c of chunks) { out.set(c, off); off += c.length; }
  return out;
}

function writeAll(fd, bytes) {
  let off = 0;
  while (off < bytes.length) {
    const n = writeSync(fd, bytes.subarray(off));
    if (n <= 0) break;
    off += n;
  }
}

const api = core(globalThis, (s) => writeAll(2, encoder.encode(s)));
api.start(decoder.decode(readAll(0)));
writeAll(1, encoder.encode(api.finish()));
