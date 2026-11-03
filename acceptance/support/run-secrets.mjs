/** Register dynamic test credentials in the runner's private, excluded scan inventory. */
import {
  closeSync,
  constants,
  fstatSync,
  openSync,
  writeSync,
  unlinkSync,
} from "node:fs";
import { randomUUID } from "node:crypto";

function appendRunSecret(secret) {
  const fixtures = process.env.KN_GATE_SECRETS;
  if (!fixtures) return; // Standalone local runs have no retained gate output.
  if (
    !secret ||
    Buffer.byteLength(secret) > 64 * 1024 ||
    /[\r\n\0]/.test(secret)
  )
    throw new Error("invalid run secret registration");
  const fd = openSync(
    `${fixtures}.minted`,
    constants.O_WRONLY |
      constants.O_APPEND |
      constants.O_CREAT |
      constants.O_NOFOLLOW |
      constants.O_NONBLOCK,
    0o600,
  );
  try {
    const info = fstatSync(fd);
    if (
      !info.isFile() ||
      info.uid !== process.getuid?.() ||
      (info.mode & 0o777) !== 0o600 ||
      info.nlink !== 1
    ) {
      throw new Error(
        "run secret inventory must be a private owned regular file",
      );
    }
    if (info.size + Buffer.byteLength(secret) + 1 > 32 * 1024 * 1024)
      throw new Error("run secret inventory limit");
    const bytes = Buffer.from(`${secret}\n`);
    if (writeSync(fd, bytes) !== bytes.length)
      throw new Error("run secret registration was incomplete");
  } finally {
    closeSync(fd);
  }
}

/** Registration failures must not leave retained output looking completely scanned. */
export function registerRunSecret(secret) {
  try {
    appendRunSecret(secret);
  } catch (error) {
    markRunSecretCaptureIncomplete();
    const safe = new Set([
      "invalid run secret registration",
      "run secret inventory must be a private owned regular file",
      "run secret inventory limit",
      "run secret registration was incomplete",
    ]);
    if (error instanceof Error && safe.has(error.message))
      throw new Error(error.message);
    throw new Error("run secret inventory registration failed");
  }
}

/** Fixed non-secret sentinel. The scanner rejects it even if no output contains a token. */
export const CAPTURE_INCOMPLETE = "KN_GATE_SECRET_CAPTURE_INCOMPLETE";
export function markRunSecretCaptureIncomplete() {
  const fixtures = process.env.KN_GATE_SECRETS;
  if (!fixtures) return;
  try {
    const fd = openSync(
      `${fixtures}.minted.incomplete`,
      constants.O_WRONLY |
        constants.O_CREAT |
        constants.O_EXCL |
        constants.O_NOFOLLOW,
      0o600,
    );
    try {
      writeSync(fd, "authentication secret capture incomplete\n");
    } finally {
      closeSync(fd);
    }
  } catch {
    // A pre-existing marker already closes scanning. If marker creation itself is unavailable,
    // an owned inventory may still accept the fixed non-secret failure sentinel.
    try {
      appendRunSecret(CAPTURE_INCOMPLETE);
    } catch {
      /* Pending observer marker remains. */
    }
  }
}

/** An uncompleted observer remains visible even if a later error cannot create a marker. */
export function beginRunSecretCapture() {
  const fixtures = process.env.KN_GATE_SECRETS;
  if (!fixtures) return () => {};
  const file = `${fixtures}.capture-${randomUUID()}`;
  try {
    const fd = openSync(
      file,
      constants.O_WRONLY |
        constants.O_CREAT |
        constants.O_EXCL |
        constants.O_NOFOLLOW,
      0o600,
    );
    try {
      writeSync(fd, "capture pending\n");
    } finally {
      closeSync(fd);
    }
  } catch {
    throw new Error("authentication secret capture could not start");
  }
  return () => {
    try {
      unlinkSync(file);
    } catch {
      markRunSecretCaptureIncomplete();
      throw new Error("authentication secret capture incomplete");
    }
  };
}
