/**
 * Fails the case when a sign-in reached the client with a code, without printing the URL.
 *
 * The code in a client redirect is a run secret: the credential capture (`credential-results.ts`)
 * registers every `code` of a `Location` header, so the gate's secret scan searches the run's output
 * for it. `expect(url).toBeNull()` prints the received URL, code included, into the suite's report,
 * and the scan then drops the report and fails the run. This check names what was expected and never
 * the value. No Playwright import: every suite resolves this file.
 */
export function expectNoCode(url: URL | null, what = 'the sign-in is refused'): void {
  if (url !== null) {
    throw new Error(`${what}: the client got a code (the URL is not printed: its code is a run secret)`);
  }
}
