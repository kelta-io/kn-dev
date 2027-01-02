/**
 * kn-dev spec p8/14 R27: a field's Display section offers only the format kinds its type takes
 * (R18) and previews three samples of the type in the user's locale.
 */
import { I18nProvider } from '@kn/ui';
import { screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { type ReactNode, useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { FieldDisplayEditor } from './FieldDisplayEditor.tsx';
import { type FieldDisplay, fitDisplay, formatKindsFor } from './field-display/model.ts';
import { MESSAGES, renderBlock } from './testing/render.tsx';

function Harness({
  type,
  returnType,
  initial = null,
  locale = 'en-US',
  onValue = () => {},
}: {
  readonly type: string;
  readonly returnType?: string;
  readonly initial?: FieldDisplay | null;
  readonly locale?: string;
  readonly onValue?: (value: FieldDisplay | null) => void;
}): ReactNode {
  const [value, setValue] = useState<FieldDisplay | null>(initial);
  return (
    <I18nProvider messages={MESSAGES} locale={locale}>
      <FieldDisplayEditor
        value={value}
        onChange={(next) => {
          setValue(next);
          onValue(next);
        }}
        fieldType={type}
        {...(returnType === undefined ? {} : { returnType })}
        fieldSchema={{ amount: { type: 'NUMBER', nullable: true } }}
      />
    </I18nProvider>
  );
}

/** The kind select's option values, the built-in choice first. */
function kindOptions(): string[] {
  const select = screen.getByTestId('field-display-editor-kind');
  return within(select)
    .getAllByRole('option')
    .map((option) => (option as HTMLOptionElement).value);
}

const previewTexts = (): string[] =>
  within(screen.getByTestId('field-display-editor-preview'))
    .getAllByRole('listitem')
    .map((item) => item.textContent ?? '');

describe('FieldDisplayEditor', () => {
  it("shows only the type's kinds", () => {
    const { unmount } = renderBlock(<Harness type="MONEY" />);
    expect(kindOptions()).toEqual(['', 'currency', 'number']);
    unmount();

    const date = renderBlock(<Harness type="DATETIME" />);
    expect(kindOptions()).toEqual(['', 'datetime', 'date']);
    date.unmount();

    const integer = renderBlock(<Harness type="INTEGER" />);
    expect(kindOptions()).toEqual(['', 'integer', 'number', 'unit']);
    integer.unmount();

    const formula = renderBlock(<Harness type="FORMULA" returnType="NUMBER" />);
    expect(kindOptions()).toEqual(['', 'number', 'integer', 'percent', 'currency', 'unit', 'duration', 'bytes']);
    formula.unmount();

    // A type that takes no format, AUTO_NUMBER and a text formula among them, has no format control;
    // only STRING and the picklists offer the value's flag.
    for (const type of ['STRING', 'AUTO_NUMBER', 'BOOLEAN']) {
      const other = renderBlock(<Harness type={type} />);
      expect(screen.queryByTestId('field-display-editor-kind')).toBeNull();
      expect(screen.queryByTestId('field-display-editor-flag') !== null).toBe(type === 'STRING');
      other.unmount();
    }
    expect(formatKindsFor('FORMULA', 'TEXT')).toEqual([]);
    expect(formatKindsFor('PICKLIST')).toEqual([]);
    expect(formatKindsFor('PERCENT')).toEqual(['percent', 'number']);
    expect(formatKindsFor('DATE')).toEqual(['date']);
  });

  it("shows a kind's members and keeps those that fit a new kind", async () => {
    const user = userEvent.setup();
    const onValue = vi.fn();
    renderBlock(<Harness type="DOUBLE" onValue={onValue} />);
    await user.selectOptions(screen.getByTestId('field-display-editor-kind'), 'currency');
    expect(screen.getByTestId('field-display-editor-currency')).toBeTruthy();
    expect(screen.getByTestId('field-display-editor-accounting')).toBeTruthy();
    expect(screen.queryByTestId('field-display-editor-scale')).toBeNull();
    await user.selectOptions(screen.getByTestId('field-display-editor-digits'), '2');
    await user.selectOptions(screen.getByTestId('field-display-editor-currency'), 'EUR');
    await user.click(screen.getByTestId('field-display-editor-accounting'));
    expect(onValue).toHaveBeenLastCalledWith({
      format: { kind: 'currency', digits: 2, currency: 'EUR', accounting: true },
    });

    // Percent keeps the digits; the currency's own members go.
    await user.selectOptions(screen.getByTestId('field-display-editor-kind'), 'percent');
    expect(onValue).toHaveBeenLastCalledWith({ format: { kind: 'percent', digits: 2 } });
    expect(screen.getByTestId('field-display-editor-scale')).toBeTruthy();

    // Back to the built-in format: no display is left.
    await user.selectOptions(screen.getByTestId('field-display-editor-kind'), '');
    expect(onValue).toHaveBeenLastCalledWith(null);
  });

  it('a money format names no currency of its own', async () => {
    const user = userEvent.setup();
    renderBlock(<Harness type="MONEY" />);
    await user.selectOptions(screen.getByTestId('field-display-editor-kind'), 'currency');
    // The value's currency is the display's (spec p10/03 R34): a `currency` member is a formatMismatch.
    expect(screen.queryByTestId('field-display-editor-currency')).toBeNull();
  });

  it('preview formats samples', async () => {
    const user = userEvent.setup();
    renderBlock(<Harness type="DOUBLE" locale="de-DE" initial={{ format: { kind: 'currency', currency: 'EUR' } }} />);
    // A number's samples are drawn in the user's locale.
    expect(previewTexts()).toEqual(['1.234,57 €', '-0,25 €', '1.250.000,00 €']);

    await user.selectOptions(screen.getByTestId('field-display-editor-digits'), '0');
    expect(previewTexts()).toEqual(['1.235 €', '-0 €', '1.250.000 €']);

    // Compact with no digits takes the locale's compact rounding.
    await user.selectOptions(screen.getByTestId('field-display-editor-digits'), '');
    await user.selectOptions(screen.getByTestId('field-display-editor-notation'), 'compact');
    expect(previewTexts()[2]).toBe('1,3 Mio. €');

    // With no format the type keeps its built-in one (R19): a plain number.
    await user.selectOptions(screen.getByTestId('field-display-editor-kind'), '');
    expect(previewTexts()).toEqual(['1.234,568', '-0,25', '1.250.000']);
  });

  it('previews a date in its form', async () => {
    const user = userEvent.setup();
    renderBlock(<Harness type="DATE" initial={{ format: { kind: 'date' } }} />);
    expect(previewTexts()[0]).toBe('Mar 14, 2026');
    await user.selectOptions(screen.getByTestId('field-display-editor-dateForm'), 'monthYear');
    expect(previewTexts()[0]).toBe('March 2026');
    expect(
      within(screen.getByTestId('field-display-editor-dateForm'))
        .getAllByRole('option')
        .map((option) => (option as HTMLOptionElement).value),
    ).not.toContain('time');
  });

  it('a date and time in a form of its date takes its time too (p8/45 R17)', async () => {
    const user = userEvent.setup();
    const onValue = vi.fn();
    renderBlock(<Harness type="DATETIME" initial={{ format: { kind: 'datetime' } }} onValue={onValue} />);
    const form = screen.getByTestId('field-display-editor-dateForm');
    // Medium shows its time already, so there is nothing to ask.
    expect(screen.queryByTestId('field-display-editor-time')).toBeNull();
    await user.selectOptions(form, 'long');
    expect(previewTexts()[0]).toBe('March 14, 2026');
    await user.click(screen.getByTestId('field-display-editor-time'));
    expect(onValue).toHaveBeenLastCalledWith({ format: { kind: 'datetime', dateForm: 'long', time: true } });
    expect(previewTexts()[0]).toMatch(/^March 14, 2026 at \d/);
    await user.selectOptions(form, 'year');
    expect(onValue).toHaveBeenLastCalledWith({ format: { kind: 'datetime', dateForm: 'year' } });
  });

  it('edits rules: at most ten, each with an icon or a tone', async () => {
    const user = userEvent.setup();
    const onValue = vi.fn();
    renderBlock(<Harness type="MONEY" onValue={onValue} />);
    await user.click(screen.getByTestId('field-display-editor-add-rule'));
    expect(onValue).toHaveBeenLastCalledWith({ rules: [{ when: '', tone: 'info' }] });
    expect(screen.getByTestId('field-display-editor-rule-0-problem').textContent).toBe('Enter the condition.');
    await user.type(
      within(await screen.findByTestId('field-display-editor-rule-0-when')).getByTestId('formula-expression'),
      'amount < 0',
    );
    await user.selectOptions(screen.getByTestId('field-display-editor-rule-0-tone'), '');
    expect(onValue).toHaveBeenLastCalledWith({ rules: [{ when: 'amount < 0' }] });
    expect(screen.getByTestId('field-display-editor-rule-0-problem').textContent).toBe(
      'Give the rule an icon or a tone.',
    );
    await user.selectOptions(screen.getByTestId('field-display-editor-rule-0-tone'), 'danger');
    expect(screen.queryByTestId('field-display-editor-rule-0-problem')).toBeNull();
    for (let i = 1; i < 10; i += 1) await user.click(screen.getByTestId('field-display-editor-add-rule'));
    expect((screen.getByTestId('field-display-editor-add-rule') as HTMLButtonElement).disabled).toBe(true);
    await user.click(screen.getByTestId('field-display-editor-rule-9-remove'));
    expect((screen.getByTestId('field-display-editor-add-rule') as HTMLButtonElement).disabled).toBe(false);
  });

  it('drops what a changed type does not take', () => {
    const display: FieldDisplay = { format: { kind: 'currency' }, valueIcon: 'flag', icon: 'coins' };
    expect(fitDisplay(display, 'MONEY')).toEqual({ format: { kind: 'currency' }, icon: 'coins' });
    expect(fitDisplay(display, 'STRING')).toEqual({ valueIcon: 'flag', icon: 'coins' });
    expect(fitDisplay({ format: { kind: 'date' } }, 'BOOLEAN')).toBeNull();
  });
});
