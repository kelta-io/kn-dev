// English messages of the sign-in pages (spec p1/11 C15: strings are message keys). The shell
// merges these with the catalog's messages.
export const authMessages = {
  'auth.error.access_denied': 'Sign-in was cancelled or denied.',
  'auth.error.login_required': 'Sign in to continue.',
  'auth.error.invalid_request': 'The sign-in request was not valid. Try again.',
  'auth.error.server_error': 'The sign-in service had a problem. Try again.',
  'auth.error.temporarily_unavailable': 'The sign-in service is busy. Try again in a moment.',
  'auth.error.state_mismatch': 'The sign-in could not be checked. Try again.',
  'auth.error.iss_mismatch': 'The sign-in answer came from an unexpected issuer. Try again.',
  'auth.error.exchange_failed': 'The sign-in could not be completed. Try again.',
  'auth.error.no_active_assignment': 'Your account has no access to this workspace. Contact your administrator.',
  'auth.error.generic': 'Sign-in failed. Try again.',
  'auth.sessionNotStarted': 'Your session could not be started',
  'auth.signedOut': 'You are signed out.',
  'auth.signIn': 'Sign in',
  'auth.signOut': 'Sign out',
  'auth.loggedInAs': 'Logged in as: {email}',
} as const satisfies Readonly<Record<string, string>>;
