// Compatibility entry point; the framework-free implementation has one explicit ESM identity.
export {
  registerRunSecret,
  markRunSecretCaptureIncomplete,
  beginRunSecretCapture,
  CAPTURE_INCOMPLETE,
} from "../../support/run-secrets.mjs";
