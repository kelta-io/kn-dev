// English messages of the boot pages (spec p1/11 → Boot, Errors; C15).
export const bootMessages = {
  'boot.error.title': 'Kelta could not start',
  'boot.error.config': 'The shell configuration could not be loaded.',
  'boot.error.insecure': 'This page needs HTTPS.',
  'boot.error.network': 'The service could not be reached. Try again.',
  'boot.error.busy': 'The service is busy. Try again.',
  'boot.error.csp': 'The sign-in service is blocked by the content security policy.',
  'boot.error.unauthorized-before-session': 'The service refused an anonymous request.',
  'boot.error.unexpected': 'Something went wrong while starting Kelta.',
  'boot.retry': 'Retry',
  'boot.requestId': 'Request id: {requestId}',
  'boot.workspaceUnavailable': 'Workspace not available',
  'boot.workspaceUnavailable.link': 'Choose a workspace',
  'boot.newVersion': 'A new version is available',
  'boot.reload': 'Reload',
} as const satisfies Readonly<Record<string, string>>;
