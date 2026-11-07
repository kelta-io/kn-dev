// A view's render read, from the tenant's rows or, in safe mode, from the package's (kn-dev spec
// p2/41 → Safe mode: `GET /api/ui/safe/views/{name}`, the same `view-renders` document). Each read
// is a full admission: nothing is cached and the shell keeps no definition past unmount.
import { admittedView, isViewName, readView, type ViewRead } from '@kn/blocks/view-runtime';
import { type ApiClient, classifyError } from '@kn/sdk';
import { uiPaths } from '../boot/safeMode.ts';

export async function readUiView(
  client: ApiClient,
  name: string,
  safeMode: boolean,
  signal: AbortSignal,
): Promise<ViewRead> {
  if (!safeMode) {
    return readView(client, name, { signal });
  }
  if (!isViewName(name)) {
    return { kind: 'not-found' };
  }
  try {
    const response = await client.get<unknown>(uiPaths(true).view(name), { signal });
    const view = admittedView(response.data, name);
    return view === null
      ? { kind: 'unavailable', error: new TypeError('The render document is not usable') }
      : { kind: 'view', view };
  } catch (error) {
    if (signal.aborted) {
      throw error;
    }
    return classifyError(error) === 'not-found' ? { kind: 'not-found' } : { kind: 'unavailable', error };
  }
}
