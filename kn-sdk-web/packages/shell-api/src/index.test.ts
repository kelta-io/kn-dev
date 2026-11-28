// @kn/shell-api's root is the first-party shell API (kn-dev spec p4/16 C16): no call registers
// module code, and no module component type is exported.
import { describe, expect, it } from 'vitest';
import * as root from './index.ts';

describe('@kn/shell-api', () => {
  it('the root exports no registerComponent', () => {
    expect(Object.keys(root)).not.toContain('registerComponent');
    expect(Object.keys(root).sort()).toEqual([
      'byOrderThenName',
      'mayOpen',
      'useCollections',
      'useNavigation',
      'usePermissions',
      'useRouteTable',
      'useWorkspace',
    ]);
  });
});
