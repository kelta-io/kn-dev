import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiRequest, jsonApi } from '../../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../../testing.tsx';
import { errorDocument, INSTALL_ID, installResource, MODULE_ADMIN, VERSION_ID, versionResource } from './fixtures.ts';
import { ModuleSettings } from './ModuleSettings.tsx';

const INSTALL = `/api/tenant-modules/${INSTALL_ID}`;

const settingsPackage = (settings: readonly unknown[]) => ({
  formatVersion: 1,
  files: [{ path: 'module-settings.json', content: JSON.stringify({ formatVersion: 1, settings }) }],
});

function setup(settings: readonly unknown[], api: Record<string, (request: ApiRequest) => Response>) {
  return renderBlock(
    ModuleSettings,
    { install: INSTALL_ID },
    {
      system: MODULE_ADMIN,
      api: {
        [`GET /api/module-versions/${VERSION_ID}`]: () =>
          jsonApi(200, { data: versionResource({ package: settingsPackage(settings) }) }),
        ...api,
      },
    },
  );
}

describe('kn.module-settings (kn-dev spec p4/09 C12)', () => {
  it('saves the whole object', async () => {
    let stored: Record<string, unknown> = { region: 'eu' };
    const view = setup(
      [
        { key: 'greeting', displayName: 'Greeting', schema: { type: 'string', maxLength: 5 }, default: 'hi' },
        { key: 'region', displayName: 'Region', schema: { type: 'string' }, default: 'us' },
      ],
      {
        [`GET ${INSTALL}`]: () =>
          jsonApi(200, {
            data: installResource({ settings: stored, resolvedSettings: { greeting: 'hi', ...stored } }),
          }),
        [`PATCH ${INSTALL}`]: (request) => {
          const next = (request.body as { data: { attributes: { settings: Record<string, unknown> } } }).data.attributes
            .settings;
          if (typeof next.greeting === 'string' && next.greeting.length > 5) {
            return jsonApi(
              400,
              errorDocument(400, 'VALIDATION_FAILED', 'must be at most 5 characters', {
                source: { pointer: '/data/attributes/settings/greeting' },
              }),
            );
          }
          stored = next;
          return jsonApi(200, { data: installResource({ settings: stored }) });
        },
      },
    );
    const greeting = within(await screen.findByTestId('module-setting-greeting')).getByRole('textbox');
    expect(greeting).toHaveValue('hi');
    expect(within(screen.getByTestId('module-setting-region')).getByRole('textbox')).toHaveValue('eu');
    await view.user.clear(greeting);
    await view.user.type(greeting, 'far too long');
    await view.user.click(screen.getByTestId('module-settings-save'));
    expect(await screen.findByTestId('module-setting-error-greeting')).toHaveTextContent(
      'must be at most 5 characters',
    );
    expect(screen.queryByTestId('module-settings-saved')).toBeNull();
    await view.user.clear(greeting);
    await view.user.type(greeting, 'hey');
    await view.user.click(screen.getByTestId('module-settings-save'));
    expect(await screen.findByTestId('module-settings-saved')).toBeVisible();
    await waitFor(() => expect(screen.queryByTestId('module-setting-error-greeting')).toBeNull());
    const writes = view.requests.filter((request) => request.method === 'PATCH');
    // The whole object: the stored value of the untouched key travels with the edited one.
    expect(writes.at(-1)?.body).toEqual({
      data: { type: 'tenant-modules', id: INSTALL_ID, attributes: { settings: { region: 'eu', greeting: 'hey' } } },
    });
  });

  it('a module without settings shows the empty state', async () => {
    setup([], { [`GET ${INSTALL}`]: () => jsonApi(200, { data: installResource() }) });
    expect(await screen.findByTestId('module-settings-empty')).toBeVisible();
  });
});
