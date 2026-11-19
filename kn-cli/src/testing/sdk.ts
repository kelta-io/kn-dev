/** The fake platform of `kelta sdk types`' tests (kn-dev spec p5/22 C15). */
import { FakePlatform, type FakeRuntime, fakeRuntime, jsonApi, SLUG } from './fakes.ts';
import { browserLogin } from './seed.ts';

export const SCHEMA = (name: string, extra: Record<string, unknown> = {}) => ({
  $schema: 'https://json-schema.org/draft/2020-12/schema',
  'x-kn-type': name,
  type: 'object',
  properties: { name: { type: 'string' }, ...extra },
  required: ['name'],
});

/** A platform serving `/api/collection-definitions` in pages of one. */
export async function sdkWorld() {
  const platform = new FakePlatform();
  const schemas = new Map<string, Record<string, unknown>>([
    ['accounts', SCHEMA('accounts')],
    ['contacts', SCHEMA('contacts')],
  ]);
  platform.extra = async (request) => {
    const url = new URL(request.url);
    if (url.pathname !== `/${SLUG}/api/collection-definitions`) return new Response(null, { status: 599 });
    if (!platform.authorized(request)) return jsonApi({ errors: [{ status: '401', code: 'UNAUTHENTICATED' }] }, 401);
    const names = [...schemas.keys()];
    const at = Number(url.searchParams.get('page[number]') ?? '1');
    const name = names[at - 1] as string;
    const next = new URL(url);
    next.searchParams.set('page[number]', String(at + 1));
    return jsonApi({
      data: [
        {
          type: 'collection-definitions',
          id: name,
          attributes: {
            name,
            schema: schemas.get(name),
            schemaHash: `hash-${name}-${JSON.stringify(schemas.get(name)).length}`,
          },
        },
      ],
      links: at < names.length ? { next: `${next.pathname}${next.search}` } : {},
    });
  };
  const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
  if ((await browserLogin(rt)) !== 0) throw new Error('sign-in failed');
  rt.captured.out = '';
  rt.captured.err = '';
  rt.requests.length = 0;
  return { platform, rt, schemas, cwd: rt.process.cwd() };
}

export function errorCode(rt: FakeRuntime): string {
  const line =
    rt.captured.err
      .split('\n')
      .filter((l) => l.startsWith('{'))
      .pop() ?? '{}';
  return (JSON.parse(line) as { errors: Array<{ code: string }> }).errors[0]?.code ?? '';
}
