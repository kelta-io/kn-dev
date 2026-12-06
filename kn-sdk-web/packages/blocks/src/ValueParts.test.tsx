/**
 * The icons a value draws from the core's models (kn-dev spec p8/14 R10, R11): a picklist value's
 * icon in place of its badge's dot, a reference's target collection icon and the record header's
 * collection icon, all decorative.
 */
import type { RenderModelRecordHeader, RenderModelRecordListDisplay } from '@kn/protocol';
import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { DisplayValue } from './list/DisplayValue.tsx';
import { RecordHeaderNode } from './RecordHeader.tsx';
import { renderBlock } from './testing/render.tsx';
import { iconOf, ToneBadges } from './ValueParts.tsx';
import type { ViewComponentProps } from './view-runtime/registry.tsx';

/** A display object with the `icon` member the core adds (R10, R11). */
const withIcon = <T,>(value: T, icon: string): T => ({ ...value, icon }) as T;

describe('value icons', () => {
  it('a picklist icon replaces the dot', () => {
    render(
      <ToneBadges
        testId="badges"
        badges={[
          { text: 'Germany', tone: 'neutral', icon: 'flag:de', color: '#112233' },
          { text: 'Open', tone: 'info', color: '#112233' },
          { text: 'Won', tone: 'success' },
        ]}
      />,
    );
    const [germany, open, won] = screen.getAllByText(/Germany|Open|Won/).map((text) => text.closest('[data-tone]'));
    // The icon takes the dot's place; the free color is not drawn beside an icon.
    expect(germany?.querySelector('[data-icon="flag:de"]')).toHaveAttribute('aria-hidden', 'true');
    expect(germany?.parentElement).not.toHaveAttribute('data-color');
    expect(germany?.querySelector('span.rounded-full')).toBeNull();
    // Without an icon a color is still only the dot.
    expect(open?.parentElement).toHaveAttribute('data-color', '#112233');
    expect(open?.querySelector('[data-icon]')).toBeNull();
    expect(won?.querySelector('span.rounded-full')).not.toBeNull();
  });

  it("a reference draws its collection's icon before its text", () => {
    const value: RenderModelRecordListDisplay = withIcon(
      { text: 'Acme', link: { route: 'core.record', params: { collection: 'accounts', id: '1' } } },
      'building',
    );
    renderBlock(<DisplayValue value={value} testId="ref" />);
    const link = screen.getByTestId('ref');
    expect(link).toHaveTextContent('Acme');
    expect(link.querySelector('[data-icon="building"]')).toHaveAttribute('aria-hidden', 'true');
  });

  it('a value without an icon draws none', () => {
    renderBlock(<DisplayValue value={{ text: 'Plain' }} testId="plain" />);
    expect(screen.getByTestId('plain').querySelector('[data-icon]')).toBeNull();
    expect(iconOf({ icon: '' })).toBeUndefined();
    expect(iconOf({ icon: 3 })).toBeUndefined();
    expect(iconOf(Object.create({ icon: 'house' }))).toBeUndefined();
  });

  it("the record header shows the collection's icon", () => {
    const model: RenderModelRecordHeader = withIcon(
      { status: 'ready', title: 'Alpha', avatar: null, meta: [] },
      'briefcase',
    );
    const props = {
      testId: 'view-node-h',
      nodeId: 'h',
      props: {},
      model,
      slots: {},
      slotIds: {},
      on: {},
      dispatch: () => {},
      pending: false,
    } satisfies ViewComponentProps<RenderModelRecordHeader>;
    renderBlock(<RecordHeaderNode {...props} />);
    const header = screen.getByTestId('record-header');
    expect(header.querySelector('[data-icon="briefcase"]')).toHaveAttribute('aria-hidden', 'true');
    expect(screen.getByRole('heading', { level: 1, name: 'Alpha' })).toBeInTheDocument();
  });
});
