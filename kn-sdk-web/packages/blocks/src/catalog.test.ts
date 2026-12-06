/**
 * The generated catalogs' prop schemas (kn-dev spec p8/18 R18): `^[a-z][A-Za-z0-9]*$` is the name
 * of a view's state entry or source, so only a prop marked `x-kn-state` or `x-kn-source` carries
 * it. A field name takes view.v1's rule (`^[a-zA-Z][a-zA-Z0-9_]*$`, R17).
 */
import { describe, expect, it } from 'vitest';
import uiCatalog from '../../ui/catalog.json' with { type: 'json' };
import blocksCatalog from '../catalog.json' with { type: 'json' };

const NAME_PATTERN = '^[a-z][A-Za-z0-9]*$';

/** The pointers of every schema in `schema` that has the name pattern and neither mark. */
function unmarkedNamePatterns(schema: unknown, pointer = ''): string[] {
  if (Array.isArray(schema)) {
    return schema.flatMap((item, index) => unmarkedNamePatterns(item, `${pointer}/${index}`));
  }
  if (schema === null || typeof schema !== 'object') {
    return [];
  }
  const record = schema as Readonly<Record<string, unknown>>;
  const own =
    record.pattern === NAME_PATTERN && !('x-kn-state' in record) && !('x-kn-source' in record) ? [pointer] : [];
  return [
    ...own,
    ...Object.entries(record).flatMap(([name, inner]) => unmarkedNamePatterns(inner, `${pointer}/${name}`)),
  ];
}

describe('the component catalogs', () => {
  it('the name pattern is only on state and source props', () => {
    const entries = [...blocksCatalog, ...uiCatalog] as readonly {
      readonly key: string;
      readonly propsSchema: unknown;
    }[];
    const found = entries.flatMap((entry) =>
      unmarkedNamePatterns(entry.propsSchema).map((pointer) => `${entry.key}${pointer}`),
    );
    expect(found).toEqual([]);
  });

  it('finds an unmarked name pattern', () => {
    const props = {
      properties: {
        field: { type: 'string', pattern: NAME_PATTERN },
        state: { type: 'string', pattern: NAME_PATTERN, 'x-kn-state': 'string' },
        source: { type: 'string', pattern: NAME_PATTERN, 'x-kn-source': true },
      },
    };
    expect(unmarkedNamePatterns(props)).toEqual(['/properties/field']);
  });
});
