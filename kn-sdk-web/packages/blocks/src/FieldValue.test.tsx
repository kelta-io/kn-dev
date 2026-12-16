import { fireEvent, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { FieldValue, formatCurrency } from './FieldValue.tsx';
import { RichTextView } from './RichTextView.tsx';
import { createFakeServer } from './testing/fakeServer.ts';
import { FIELD_TYPES, field, TASKS, VENUES } from './testing/fixtures.ts';
import { renderBlock } from './testing/render.tsx';

function fieldOf(name: string) {
  const found = [...TASKS.fields, ...VENUES.fields].find((candidate) => candidate.name === name);
  if (found === undefined) {
    throw new Error(name);
  }
  return found;
}

async function shows(name: string, value: unknown): Promise<HTMLElement> {
  const { unmount } = renderBlock(<FieldValue field={fieldOf(name)} value={value} testId="value" />);
  const element = await screen.findByTestId('value');
  const text = element.textContent;
  unmount();
  return Object.assign(document.createElement('span'), { textContent: text });
}

describe('FieldValue', () => {
  it('empty is a dash', async () => {
    // Kn-dev spec ops/ui-ledger R18: the dash in muted-fg.
    renderBlock(<FieldValue field={fieldOf('title')} value={null} testId="empty" />);
    const empty = await screen.findByTestId('empty');
    expect(empty).toHaveTextContent(/^—$/);
    expect(empty.className).toContain('text-muted-fg');
  });

  it('JSON draws key/value rows and toggles raw', async () => {
    const value = Object.fromEntries(Array.from({ length: 10 }, (_, i) => [`key${i}`, i === 0 ? { nested: true } : i]));
    renderBlock(<FieldValue field={fieldOf('details')} value={value} testId="json" />);
    const shown = await screen.findByTestId('json');
    const keys = [...shown.querySelectorAll('dt')].map((dt) => dt.textContent);
    expect(keys).toEqual(['key0', 'key1', 'key2', 'key3', 'key4', 'key5', 'key6', 'key7']);
    expect(shown.querySelector('dd')).toHaveTextContent('{"nested":true}');
    expect(shown).toHaveTextContent('2 more');
    expect(shown.querySelector('dl')?.className).toContain('font-mono');
    await userEvent.click(screen.getByTestId('json-toggle'));
    expect(screen.getByTestId('json-raw').textContent).toBe(JSON.stringify(value, null, 2));
    expect(screen.getByTestId('json-toggle')).toHaveAttribute('aria-pressed', 'true');
  });

  it('email has a copy button', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    renderBlock(<FieldValue field={field('contact', 'EMAIL')} value="sam@example.com" testId="email" />);
    expect(await screen.findByTestId('email')).toHaveAttribute('href', 'mailto:sam@example.com');
    await userEvent.click(screen.getByRole('button', { name: 'Copy sam@example.com' }));
    expect(writeText).toHaveBeenCalledWith('sam@example.com');
    expect(await screen.findByRole('button', { name: 'Copied' })).toBeVisible();
  });

  it('shows an em dash for an empty value', async () => {
    expect(await shows('title', null)).toHaveTextContent('—');
    expect(await shows('notes', '')).toHaveTextContent('—');
  });

  it('shows Yes and No for a checkbox', async () => {
    renderBlock(
      <>
        <FieldValue field={fieldOf('done')} value={true} testId="yes" />
        <FieldValue field={fieldOf('done')} value={false} testId="no" />
      </>,
    );
    await vi.waitFor(() => expect(screen.getByTestId('yes')).toHaveTextContent('Yes'));
    expect(screen.getByTestId('no')).toHaveTextContent('No');
  });

  it('formats numbers, dates and JSON, and keeps line breaks', async () => {
    renderBlock(
      <>
        <FieldValue field={fieldOf('budget')} value={1250.5} testId="number" />
        <FieldValue field={fieldOf('dueOn')} value="2026-02-01" testId="date" />
        <FieldValue field={fieldOf('remindAt')} value="2026-01-31T09:30:00Z" testId="datetime" />
        <FieldValue field={fieldOf('details')} value={{ a: 1 }} testId="json" />
        <FieldValue field={fieldOf('notes')} value={'one\ntwo'} testId="notes" />
      </>,
    );
    await vi.waitFor(() =>
      expect(screen.getByTestId('number')).toHaveTextContent(new Intl.NumberFormat().format(1250.5)),
    );
    expect(screen.getByTestId('date')).toHaveTextContent(
      new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeZone: 'UTC' }).format(
        new Date('2026-02-01T00:00:00Z'),
      ),
    );
    expect(screen.getByTestId('datetime')).toHaveTextContent(
      new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' }).format(
        new Date('2026-01-31T09:30:00Z'),
      ),
    );
    // Kn-dev spec ops/ui-ledger R18: an object shows as key/value rows; the raw text is a toggle away.
    expect(screen.getByTestId('json')).toHaveTextContent('a1');
    expect(screen.getByTestId('notes')).toHaveClass('whitespace-pre-line');
  });

  it('shows a reference by its display value, or an unavailable label, and links it with a record route', async () => {
    renderBlock(
      <>
        <FieldValue field={fieldOf('owner')} value="0190a000-0000-7000-8000-000000000001" testId="bare" />
        <FieldValue
          field={fieldOf('owner')}
          value="p1"
          reference={{ label: 'Sam Rivera', collection: 'people', id: 'p1' }}
          testId="linked"
        />
      </>,
      { recordRoute: (collection, id) => ({ route: 'app.record', params: { collection, id } }) },
    );
    await vi.waitFor(() => expect(screen.getByTestId('linked')).toHaveAttribute('href', '/app.record/people/p1'));
    expect(screen.getByTestId('linked')).toHaveTextContent('Sam Rivera');
    expect(screen.getByTestId('bare')).toHaveAttribute('title', 'Record unavailable');
    expect(screen.getByTestId('bare').querySelector('[aria-hidden]')).toHaveTextContent('—');
  });

  it('falls back to text with a warning for an unknown renderer key', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const server = createFakeServer({
      collections: [],
      fieldTypes: [...FIELD_TYPES, { key: 'RATING', displayName: 'Rating', renderer: 'stars' }],
    });
    renderBlock(<FieldValue field={field('score', 'RATING')} value={4} testId="value" />, { server });
    await vi.waitFor(() => expect(warn).toHaveBeenCalledWith(expect.stringContaining("'stars'")));
    expect(screen.getByTestId('value')).toHaveTextContent('4');
  });

  it('money shows its own currency', async () => {
    // Spec p10/03 R34: the value's own currency, the digits of its own amount.
    renderBlock(
      <>
        <FieldValue field={fieldOf('fee')} value={{ amount: '1234.57', currency: 'EUR' }} testId="coded" />
        <FieldValue field={fieldOf('fee')} value={{ amount: '1200', currency: 'JPY' }} testId="yen" />
        <FieldValue field={fieldOf('fee')} value={{ amount: '1.234', currency: 'KWD' }} testId="dinar" />
      </>,
    );
    const digits = (n: number) => ({ minimumFractionDigits: n, maximumFractionDigits: n });
    await vi.waitFor(() =>
      expect(screen.getByTestId('coded')).toHaveTextContent(
        new Intl.NumberFormat(undefined, { style: 'currency', currency: 'EUR', ...digits(2) }).format(1234.57),
      ),
    );
    expect(screen.getByTestId('yen')).toHaveTextContent(
      new Intl.NumberFormat(undefined, { style: 'currency', currency: 'JPY', ...digits(0) }).format(1200),
    );
    expect(screen.getByTestId('dinar')).toHaveTextContent(
      new Intl.NumberFormat(undefined, { style: 'currency', currency: 'KWD', ...digits(3) })
        .format(1.234)
        .replace(/\u00a0/g, ' '),
    );
  });

  it('percent', async () => {
    renderBlock(<FieldValue field={fieldOf('occupancy')} value={87.5} testId="value" />);
    await vi.waitFor(() =>
      expect(screen.getByTestId('value')).toHaveTextContent(
        `${new Intl.NumberFormat(undefined, { minimumFractionDigits: 2, maximumFractionDigits: 2 }).format(87.5)}%`,
      ),
    );
  });

  it('phone, email and url are links', async () => {
    renderBlock(
      <>
        <FieldValue field={fieldOf('phone')} value="+1 555 0100" testId="phone" />
        <FieldValue field={fieldOf('email')} value="someone@example.com" testId="email" />
        <FieldValue field={fieldOf('website')} value="https://example.com/a" testId="url" />
        <FieldValue field={fieldOf('website')} value="javascript:alert(1)" testId="unsafe" />
        <FieldValue field={field('contact', 'CONTACT')} value="team@example.com" testId="formatted" />
      </>,
    );
    await vi.waitFor(() => expect(screen.getByTestId('phone')).toHaveAttribute('href', 'tel:+1 555 0100'));
    expect(screen.getByTestId('email')).toHaveAttribute('href', 'mailto:someone@example.com');
    const url = screen.getByTestId('url');
    expect(url).toHaveAttribute('href', 'https://example.com/a');
    expect(url).toHaveAttribute('target', '_blank');
    expect(url).toHaveAttribute('rel', 'noopener noreferrer');
    expect(screen.getByTestId('phone')).not.toHaveAttribute('target');
    // Only http(s) and ftp are linked.
    expect(screen.getByTestId('unsafe').tagName).toBe('SPAN');
    expect(screen.getByTestId('unsafe')).toHaveTextContent('javascript:alert(1)');
    // A formatter is the display's key: a text type shown as an email.
    expect(screen.getByTestId('formatted')).toHaveAttribute('href', 'mailto:team@example.com');
  });

  const RICH = {
    type: 'doc',
    version: 1,
    children: [
      { type: 'heading', level: 1, children: [{ type: 'text', text: 'Hall' }] },
      {
        type: 'paragraph',
        children: [
          { type: 'text', text: 'A ' },
          { type: 'text', text: 'bright', marks: ['bold'] },
          { type: 'text', text: ' hall, ' },
          { type: 'link', href: 'https://example.com/', children: [{ type: 'text', text: 'site' }] },
        ],
      },
      {
        type: 'list',
        ordered: false,
        items: [
          { children: [{ type: 'paragraph', children: [{ type: 'text', text: '200 seats' }] }] },
          { children: [{ type: 'paragraph', children: [{ type: 'text', text: 'Step-free' }] }] },
        ],
      },
    ],
  };

  it('rich_text detail shows formatting', async () => {
    renderBlock(<FieldValue field={fieldOf('about')} value={RICH} map testId="value" />);
    const value = await screen.findByTestId('value');
    expect(value.querySelector('h3')).toHaveTextContent('Hall');
    expect(value.querySelector('.font-semibold:not(h3)')).toHaveTextContent('bright');
    expect([...value.querySelectorAll('li')].map((li) => li.textContent)).toEqual(['200 seats', 'Step-free']);
    // A link opens with noopener; an href that fails hrefIsValid is never a link (the view checks again).
    const links = value.querySelectorAll('a');
    expect(links).toHaveLength(1);
    expect(links[0]).toHaveAttribute('href', 'https://example.com/');
    expect(links[0]).toHaveAttribute('rel', 'noopener noreferrer');
    const trap = {
      type: 'doc',
      version: 1,
      children: [
        {
          type: 'paragraph',
          children: [{ type: 'link', href: 'javascript:alert(1)', children: [{ type: 'text', text: 'trap' }] }],
        },
      ],
    } as const;
    renderBlock(<RichTextView document={trap} links testId="trap" />);
    expect(await screen.findByTestId('trap')).toHaveTextContent('trap');
    expect(screen.getByTestId('trap').querySelector('a')).toBeNull();
    // A value written before rich-text.v1 (HTML) is read as data, never inserted.
    const { unmount } = renderBlock(
      <FieldValue
        field={fieldOf('about')}
        value={'<p>x<script>alert(1)</script><img src=x onerror=alert(1)></p>'}
        map
        testId="legacy"
      />,
    );
    expect(await screen.findByTestId('legacy')).toHaveTextContent('x');
    expect(document.querySelector('img, script')).toBeNull();
    unmount();
  });

  it('list cell shows one line of text', async () => {
    renderBlock(<FieldValue field={fieldOf('about')} value={RICH} testId="value" />);
    const value = await screen.findByTestId('value');
    expect(value.textContent).toBe('Hall A bright hall, site 200 seats Step-free');
    expect(value.children).toHaveLength(0);
  });

  it('geolocation shows a map only with a token', async () => {
    const point = { latitude: 52.37, longitude: 4.89 };
    const template = 'https://maps.example.test/{style}/{lng},{lat},{zoom}/{width}x{height}.png?access={token}';
    const { unmount } = renderBlock(<FieldValue field={fieldOf('location')} value={point} map testId="value" />, {
      settings: { 'ui.map.image-url': template, 'ui.map.style': 'light' },
    });
    const value = await screen.findByTestId('value');
    expect(value).toHaveTextContent('52.37, 4.89');
    expect(value.querySelector('svg')).not.toBeNull();
    expect(screen.queryByTestId('value-map')).toBeNull();
    unmount();

    renderBlock(
      <>
        <FieldValue field={fieldOf('location')} value={point} map testId="detail" />
        <FieldValue field={fieldOf('location')} value={point} testId="list" />
      </>,
      { settings: { 'ui.map.image-url': template, 'ui.map.style': 'light', 'ui.map.access-token': 'pk.public' } },
    );
    expect(await screen.findByTestId('detail-map')).toBeInTheDocument();
    // Only a record's detail shows the map.
    expect(screen.queryByTestId('list-map')).toBeNull();
    expect(screen.getByTestId('list')).toHaveTextContent('52.37, 4.89');
  });

  it('geolocation fills the map template and falls back on error', async () => {
    renderBlock(
      <FieldValue field={fieldOf('location')} value={{ latitude: -33.5, longitude: 151 }} map testId="value" />,
      {
        settings: {
          'ui.map.image-url':
            'https://maps.example.test/styles/{style}/static/{lng},{lat},{zoom}/{width}x{height}?token={token}',
          'ui.map.style': 'team/dark mode',
          'ui.map.access-token': 'pk.a&b',
        },
      },
    );
    const image = await screen.findByTestId('value-map');
    expect(image).toHaveAttribute(
      'src',
      'https://maps.example.test/styles/team%2Fdark%20mode/static/151,-33.5,14/600x300?token=pk.a%26b',
    );
    expect(image).toHaveAttribute('alt', '');
    fireEvent.error(image);
    await vi.waitFor(() => expect(screen.queryByTestId('value-map')).toBeNull());
    expect(screen.getByTestId('value')).toHaveTextContent('-33.5, 151');
  });

  it("draws the core's icon and tone", async () => {
    // Kn-dev spec p8/14 R23, R25: the core's display object, drawn as it is: the icon before the
    // text (decorative), the tone as a tone badge with its text; no formatting of its own.
    const amount = field('amount', 'MONEY');
    renderBlock(
      <>
        <FieldValue
          field={amount}
          value={{ amount: '-1234.50', currency: 'EUR' }}
          display={{ text: '(€1,234.50)', icon: 'arrow-down', tone: 'danger', numeric: true }}
          testId="ruled"
        />
        <FieldValue
          field={field('origin', 'STRING')}
          value="fr"
          display={{ text: 'fr', icon: 'flag:fr' }}
          testId="flag"
        />
        <FieldValue
          field={amount}
          value={{ amount: '10.00', currency: 'EUR' }}
          display={{ text: '€10.00', numeric: true }}
          testId="plain"
        />
      </>,
    );
    const ruled = await screen.findByTestId('ruled');
    expect(ruled).toHaveTextContent('(€1,234.50)');
    const badge = ruled.querySelector('[data-tone="danger"]');
    expect(badge).not.toBeNull();
    expect(badge).toHaveTextContent('(€1,234.50)');
    const icon = ruled.querySelector('[data-icon="arrow-down"]');
    expect(icon).not.toBeNull();
    expect(icon).toHaveAttribute('aria-hidden', 'true');
    const flag = screen.getByTestId('flag');
    expect(flag.querySelector('img[data-icon="flag:fr"]')).not.toBeNull();
    expect(flag).toHaveTextContent('fr');
    expect(flag.querySelector('[data-tone]')).toBeNull();
    // No tone and no icon: the text alone, as the core gave it (not reformatted).
    const plain = screen.getByTestId('plain');
    expect(plain).toHaveTextContent(/^€10\.00$/);
    expect(plain.querySelector('[data-tone], [data-icon]')).toBeNull();
    expect(plain.className).toContain('tabular-nums');
  });
});

it('formats exact decimal currency strings without rounding pennies', () => {
  expect(formatCurrency('1234567890123456.12', 'USD', 'en-US')).toBe('$1,234,567,890,123,456.12');
  expect(formatCurrency('-1234567890123456.12', null, 'en-US')).toBe('-1,234,567,890,123,456.12');
  expect(formatCurrency('1234567890123456.12', 'invalid', 'en-US')).toBe('1,234,567,890,123,456.12 invalid');
});

it('keeps noncomputed tenant decimal strings exact with number and percent formatters', async () => {
  const server = createFakeServer({
    collections: [],
    fieldTypes: [
      {
        key: 'TENANT_NUMBER',
        displayName: 'Exact number',
        storageType: 'decimal',
        renderer: 'text',
        formatter: 'number',
      },
      {
        key: 'TENANT_PERCENT',
        displayName: 'Exact percent',
        storageType: 'decimal',
        renderer: 'text',
        formatter: 'percent',
      },
    ],
  });
  renderBlock(
    <>
      <FieldValue field={field('amount', 'TENANT_NUMBER')} value="1234567890123456.12" testId="exact-number" />
      <FieldValue field={field('rate', 'TENANT_PERCENT')} value="1234567890123456.12" testId="exact-percent" />
    </>,
    { server },
  );
  await vi.waitFor(() => expect(screen.getByTestId('exact-number')).toHaveTextContent('1,234,567,890,123,456.12'));
  expect(screen.getByTestId('exact-percent')).toHaveTextContent('1,234,567,890,123,456.12%');
});
