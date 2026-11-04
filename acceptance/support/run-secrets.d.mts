/** One framework-free private inventory shared by Node, native probes and Playwright suites. */
export function registerRunSecret(secret: string): void;
export function markRunSecretCaptureIncomplete(): void;
export function beginRunSecretCapture(): () => void;
export const CAPTURE_INCOMPLETE: "KN_GATE_SECRET_CAPTURE_INCOMPLETE";
