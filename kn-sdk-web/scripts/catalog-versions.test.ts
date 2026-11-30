/** K8 (spec p2/09 → Versions): component versions against the catalog at the latest `v*` tag. */

import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { ComponentDescriptor } from '@kn/protocol';
import { describe, expect, it } from 'vitest';
import { recordListDescriptor } from '../packages/blocks/src/descriptors/record-list.ts';
import compat from '../packages/sdk/src/schemas/component-compat-vectors.json' with { type: 'json' };
import { buttonDescriptor as currentButton } from '../packages/ui/src/descriptors/button.ts';
import { CATALOGS } from './catalog.ts';
import {
  breakingChanges,
  checkAgainstLatestTag,
  contractChanges,
  k8Verdict,
  latestTag,
  shellReleased,
  versionProblems,
} from './catalog-versions.ts';

/** The fixture's released button: these cases fix its version, whatever the current one is. */
const buttonDescriptor: ComponentDescriptor = { ...currentButton, version: '1.0.0' };

function changed(
  base: ComponentDescriptor,
  version: string,
  edit: (copy: ComponentDescriptor) => void,
): ComponentDescriptor {
  const copy = structuredClone(base);
  copy.version = version;
  edit(copy);
  return copy;
}

const props = (descriptor: ComponentDescriptor): Record<string, Record<string, unknown>> =>
  descriptor.propsSchema.properties as Record<string, Record<string, unknown>>;

describe('component versions', () => {
  it('a new entry starts at 1.0.0', () => {
    expect(versionProblems([], [buttonDescriptor])).toEqual([]);
    expect(versionProblems([], [changed(buttonDescriptor, '1.1.0', () => {})])).toEqual([
      'kn.button: a new descriptor starts at 1.0.0, not 1.1.0',
    ]);
  });

  it('an unchanged contract keeps its version; a description is not contract', () => {
    const edited = changed(buttonDescriptor, '1.0.0', (copy) => {
      copy.description = 'Another sentence.';
    });
    expect(versionProblems([buttonDescriptor], [edited])).toEqual([]);
  });

  it('a changed contract without a bump fails', () => {
    const added = changed(buttonDescriptor, '1.0.0', (copy) => {
      props(copy).tooltip = { type: 'string' };
    });
    expect(versionProblems([buttonDescriptor], [added])).toEqual([
      'kn.button: propsSchema changed; raise version 1.0.0',
    ]);
    expect(versionProblems([buttonDescriptor], [{ ...added, version: '1.1.0' }])).toEqual([]);
  });

  it('a required member of a new prop is not a breaking change; of an existing prop it is', () => {
    const added = changed(buttonDescriptor, '1.1.0', (copy) => {
      props(copy).tooltip = { type: 'object', properties: { text: { type: 'string' } }, required: ['text'] };
    });
    expect(versionProblems([buttonDescriptor], [added])).toEqual([]);
    const released = changed(added, '1.1.0', (copy) => {
      delete props(copy).tooltip?.required;
    });
    expect(versionProblems([released], [changed(added, '1.2.0', () => {})])[0]).toContain(
      'prop tooltip.text newly required',
    );
  });

  it('setting surface and renderers for the first time is no change (ops/ui-portability R5)', () => {
    const { surface: _s, renderers: _r, ...unclassified } = buttonDescriptor;
    const classified = changed(buttonDescriptor, '1.0.0', (copy) => {
      copy.surface = 'runtime';
      copy.renderers = ['web'];
    });
    expect(versionProblems([unclassified as ComponentDescriptor], [classified])).toEqual([]);
  });

  it('an added renderer is a minor change, a removed one or a changed surface a major one (R5)', () => {
    const base = changed(buttonDescriptor, '1.0.0', (copy) => {
      copy.surface = 'runtime';
      copy.renderers = ['web'];
    });
    const added = changed(base, '1.0.0', (copy) => {
      copy.renderers = ['web', 'apple'];
    });
    expect(versionProblems([base], [added])).toEqual(['kn.button: renderers changed; raise version 1.0.0']);
    expect(versionProblems([base], [{ ...added, version: '1.1.0' }])).toEqual([]);
    const removed = changed(added, '1.1.0', (copy) => {
      copy.renderers = ['web'];
    });
    expect(versionProblems([added], [removed])[0]).toContain('renderer apple removed');
    expect(versionProblems([added], [{ ...removed, version: '2.0.0' }])).toEqual([]);
    const authoring = changed(base, '1.1.0', (copy) => {
      copy.surface = 'authoring';
    });
    expect(versionProblems([base], [authoring])[0]).toContain('surface changed from runtime to authoring');
  });

  it('a lower version fails', () => {
    const released = changed(buttonDescriptor, '2.0.0', () => {});
    expect(versionProblems([released], [buttonDescriptor])).toEqual([
      'kn.button: version 1.0.0 is lower than the released 2.0.0',
    ]);
  });

  it.each([
    [
      'a removed prop',
      (copy: ComponentDescriptor) => {
        delete props(copy).asChild;
      },
      'prop asChild removed',
    ],
    [
      'a removed nested prop',
      (copy: ComponentDescriptor) => {
        delete (props(copy).routes as { properties: Record<string, unknown> }).properties.edit;
      },
      'prop routes.edit removed',
    ],
    [
      'a removed event',
      (copy: ComponentDescriptor) => {
        copy.events = [];
      },
      'event click removed',
    ],
    [
      'a removed slot',
      (copy: ComponentDescriptor) => {
        copy.slots = [];
      },
      'slot children removed',
    ],
    [
      'a removed test-id part',
      (copy: ComponentDescriptor) => {
        copy.testIds.parts = copy.testIds.parts.filter((part) => part.id !== 'row-{index}');
      },
      'test-id part row-{index} removed',
    ],
    [
      'a newly required prop',
      (copy: ComponentDescriptor) => {
        copy.propsSchema.required = [...(copy.propsSchema.required ?? []), 'disabled'];
      },
      'prop disabled newly required',
    ],
    [
      'a narrowed enum',
      (copy: ComponentDescriptor) => {
        props(copy).variant = { ...props(copy).variant, enum: ['primary', 'secondary'] };
      },
      "prop variant's enum narrowed",
    ],
    [
      'a narrowed type',
      (copy: ComponentDescriptor) => {
        props(copy).disabled = { ...props(copy).disabled, type: 'null' };
      },
      "prop disabled's type narrowed",
    ],
  ])('%s needs a higher major', (_, edit, reason) => {
    const descriptor = reason.includes('routes') || reason.includes('row-') ? recordListDescriptor : buttonDescriptor;
    const base = changed(descriptor, '1.0.0', () => {});
    const minor = changed(base, '1.1.0', edit);
    const problems = versionProblems([base], [minor]);
    expect(problems).toHaveLength(1);
    expect(problems[0]).toContain(reason);
    expect(problems[0]).toContain('needs a higher major than 1.0.0');
    expect(versionProblems([base], [{ ...minor, version: '2.0.0' }])).toEqual([]);
  });

  /** A repository with a release `v0.1.0` that lacks the button, then one commit adding it at 1.1.0. */
  function repoAddingButton(subject: string): string {
    const dir = mkdtempSync(join(tmpdir(), 'kn-catalog-versions-'));
    const git = (...args: string[]) =>
      execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@example.com', ...args], { cwd: dir });
    const write = (entries: ComponentDescriptor[]) => {
      for (const catalog of CATALOGS) {
        mkdirSync(join(dir, catalog.path, '..'), { recursive: true });
        writeFileSync(join(dir, catalog.path), JSON.stringify(catalog === CATALOGS[0] ? entries : []));
      }
    };
    git('init', '-q');
    write([]);
    git('add', '.');
    git('commit', '-q', '-m', 'baseline');
    git('tag', 'v0.1.0');
    write([{ ...buttonDescriptor, version: '1.1.0' }]);
    git('commit', '-q', '-am', subject);
    return dir;
  }

  it('a mirror commit squashes kn-dev history: its unreleased entries are a starting point', () => {
    expect(checkAgainstLatestTag(repoAddingButton('mirror: kn-dev@0123abc')).problems).toEqual([]);
    const [problem] = checkAgainstLatestTag(repoAddingButton('feat: add the button')).problems;
    expect(problem).toContain('a new descriptor starts at 1.0.0, not 1.1.0');
  });

  // kn-dev only: the exported mirror has neither kn-shell beside the package nor kn-dev's tags.
  it.runIf(existsSync(join(import.meta.dirname, '../../kn-shell/catalog/components.json')))(
    "a key moved from the shell's released catalog keeps its version as the baseline",
    { timeout: 120_000 },
    () => {
      expect(shellReleased(null).size).toBe(0);
      // A CI checkout has no tags: `latestTag` fetches the release tags first.
      expect(latestTag()).not.toBeNull();
      expect(shellReleased('sdk-web/v0.12.0').get('kn.wizard')?.version).toBe('1.0.0');
    },
  );

  it('in the mirror (no kn-shell beside the package) there is nothing to move from', () => {
    expect(shellReleased(null).size).toBe(0);
    expect(shellReleased('v0.1.0', repoAddingButton('feat: add the button')).size).toBe(0);
  });

  it('the committed catalogs agree with the latest release', { timeout: 120_000 }, () => {
    const { problems } = checkAgainstLatestTag();
    expect(problems).toEqual([]);
  });
});

// kn-protocol's compat vectors (kn-dev spec p4/08 C17), shared with kn-core's module upgrade plan.
describe("kn-protocol's component compat vectors", () => {
  it.each(compat.vectors.map((vector) => [vector.name, vector] as const))('%s', (_name, vector) => {
    const before = vector.before as unknown as ComponentDescriptor;
    const after = vector.after as unknown as ComponentDescriptor;
    expect(contractChanges(before, after)).toEqual(vector.verdict.changed);
    expect(breakingChanges(before, after)).toEqual(vector.verdict.breaking);
    expect(k8Verdict(before, after)).toBe(vector.verdict.k8);
    expect(versionProblems([before], [after]).length === 0).toBe(vector.verdict.k8 === 'ok');
  });
});
