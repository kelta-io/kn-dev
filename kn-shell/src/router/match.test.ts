// The shared route vectors (kn-dev spec p2/46 R36, p8/02 R50; kn-protocol
// `ui/conformance/routes/match.json`) through React Router: the route shapes `buildRoutes` makes
// (a row `/` is the chrome layout's index route, any other its path without the leading slash, a
// final `*` the not-found page), matched under the workspace basename as `createBrowserRouter`
// does. kn-ui-core's `routes::tests` run the same file, so the core and the shell map every path
// alike.
import { matchRoutes, type RouteObject } from 'react-router';
import { describe, expect, it } from 'vitest';
import vectors from './route-match.json' with { type: 'json' };

const rows: RouteObject[] = vectors.routes.map((row) =>
  row.path === '/' ? { id: row.name, index: true } : { id: row.name, path: row.path.slice(1) },
);
const routes: RouteObject[] = [
  {
    id: '#shell',
    children: [{ id: '#chrome-app', children: [...rows, { id: '#not-found', path: '*' }] }],
  },
];

function matchPath(path: string): unknown {
  const url = new URL(path, 'https://example.test/');
  const relative = path.startsWith('/');
  const matches = relative ? matchRoutes(routes, url.pathname, `/${vectors.slug}`) : null;
  const leaf = matches?.at(-1);
  if (leaf === undefined || leaf.route.id === '#not-found') {
    return { notFound: true };
  }
  return { route: leaf.route.id, params: { ...leaf.params } };
}

describe('routes/match.json through React Router', () => {
  for (const vector of vectors.cases) {
    it(`${vector.note}: ${vector.path}`, () => {
      expect(matchPath(vector.path)).toEqual(vector.expect);
    });
  }
});
