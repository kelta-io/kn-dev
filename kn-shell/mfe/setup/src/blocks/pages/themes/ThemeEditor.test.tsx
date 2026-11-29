import { DARK, LIGHT } from '@kn/ui';
import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { apiError, jsonApi } from '../../../../../../src/testing/shell.tsx';
import { renderBlock, renderScreen } from '../../../testing.tsx';
import { ThemeEditor } from './ThemeEditor.tsx';

const ID = '0190a8f2-7b3c-7d4e-8f5a-00000000aa01';
const THEME = {
  type: 'ui-themes',
  id: ID,
  attributes: { name: 'brand', displayName: 'Brand', tokens: { light: { ...LIGHT }, dark: { ...DARK } }, logo: null },
};

// Typing a color re-renders every contrast readout: slower than one render under a loaded CI node.
describe('kn.theme-editor', { timeout: 15_000 }, () => {
  it('saves the edited colors with PATCH, then activates the theme by name', async () => {
    const writes: unknown[] = [];
    const settings: unknown[] = [];
    const { user } = renderBlock(
      ThemeEditor,
      { id: ID },
      {
        api: {
          [`GET /api/ui-themes/${ID}`]: () => jsonApi(200, { data: THEME }, { ETag: '"1"' }),
          [`PATCH /api/ui-themes/${ID}`]: (request) => {
            writes.push(request.body);
            return jsonApi(200, { data: THEME });
          },
          'POST /api/admin/setting-values': (request) => {
            settings.push(['POST', request.body]);
            return apiError(409, 'CONFLICT', 'exists');
          },
        },
      },
    );
    const tokens = await screen.findByTestId('theme-tokens');
    const primary = within(tokens).getByLabelText('primary, light');
    await user.clear(primary);
    await user.type(primary, '#0f3d7a');
    await user.click(screen.getByRole('button', { name: 'Save' }));
    await waitFor(() => expect(writes).toHaveLength(1));
    const body = writes[0] as { data: { attributes: { tokens: { light: Record<string, string> } } } };
    expect(body.data.attributes.tokens.light.primary).toBe('#0f3d7a');
    await user.click(screen.getByRole('button', { name: 'Activate' }));
    await waitFor(() =>
      expect(settings).toEqual([
        [
          'POST',
          { data: { type: 'setting-values', attributes: { key: 'ui.theme.active', scope: 'tenant', value: 'brand' } } },
        ],
      ]),
    );
  });

  it('a stored value is changed in place on 409', async () => {
    const patched: unknown[] = [];
    const { user } = renderBlock(
      ThemeEditor,
      { id: ID },
      {
        api: {
          [`GET /api/ui-themes/${ID}`]: () => jsonApi(200, { data: THEME }),
          'POST /api/admin/setting-values': () =>
            jsonApi(409, { errors: [{ status: '409', code: 'CONFLICT', detail: 'exists', meta: { id: 'sv1' } }] }),
          'PATCH /api/admin/setting-values/sv1': (request) => {
            patched.push(request.body);
            return jsonApi(200, { data: { type: 'setting-values', id: 'sv1', attributes: {} } });
          },
        },
      },
    );
    await user.click(await screen.findByRole('button', { name: 'Activate' }));
    await waitFor(() =>
      expect(patched).toEqual([{ data: { type: 'setting-values', id: 'sv1', attributes: { value: 'brand' } } }]),
    );
  });

  it('new mode creates from the built-in colors and opens the theme route', async () => {
    const created: unknown[] = [];
    const { user, router } = renderScreen(
      '/setup',
      () => (
        <ThemeEditor
          testId="n"
          nodeId="n"
          slotIds={{}}
          dispatch={() => undefined}
          slots={{}}
          on={{}}
          pending={false}
          props={{ mode: 'new', recordRoute: 'core.collections.detail' }}
        />
      ),
      {
        api: {
          'POST /api/ui-themes': (request) => {
            created.push(request.body);
            return jsonApi(201, { data: { ...THEME, id: 'new-1' } });
          },
          'GET /api/collections/new-1': () => jsonApi(404),
        },
      },
    );
    await user.type(await screen.findByTestId('theme-editor-display-name'), 'Brand');
    await user.type(screen.getByTestId('theme-editor-name'), 'brand');
    await user.click(screen.getByRole('button', { name: 'Save' }));
    await waitFor(() => expect(created).toHaveLength(1));
    const body = created[0] as { data: { attributes: Record<string, unknown> } };
    expect(body.data.attributes).toEqual({ name: 'brand', displayName: 'Brand', tokens: { light: LIGHT, dark: DARK } });
    await waitFor(() => expect(router.state.location.pathname).toBe('/acme-co/collections/new-1'));
  });
});
