/** `CoreFieldControl` (kn-dev spec p2/46 R46) drawing the core's control model. */
import type { RenderModelRecordFormControl } from '@kn/protocol';
import { fireEvent, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { CoreFieldControl } from './CoreFieldControl.tsx';
import { AMOUNT, CURRENCY } from './fields.ts';
import { renderBlock } from './testing/render.tsx';

function control(extra: Partial<RenderModelRecordFormControl>): RenderModelRecordFormControl {
  return {
    field: 'rate',
    label: 'Rate',
    renderer: 'percent',
    value: '',
    error: null,
    required: false,
    help: null,
    disabled: false,
    ...extra,
  };
}

describe('CoreFieldControl', () => {
  it('affix is drawn, typing is not reformatted', async () => {
    // Kn-dev spec p8/14 R26: the core's affix beside the input; the typed text goes out as typed.
    const dispatch = vi.fn();
    renderBlock(
      <>
        <CoreFieldControl
          control={control({ value: '12.5', decimal: true, affix: { end: '%' } })}
          dispatch={dispatch}
        />
        <CoreFieldControl
          control={control({
            field: 'amount',
            label: 'Amount',
            renderer: 'money',
            value: { [AMOUNT]: '10', [CURRENCY]: 'EUR' },
            affix: { start: '€' },
            money: { fixed: true, code: 'EUR', currencies: [{ code: 'EUR', exponent: 2 }] },
          } as unknown as Partial<RenderModelRecordFormControl>)}
          dispatch={dispatch}
        />
        <CoreFieldControl control={control({ field: 'plain', label: 'Plain', renderer: 'text' })} dispatch={dispatch} />
      </>,
    );
    const rate = await screen.findByTestId('field-rate');
    expect(screen.getByTestId('field-rate-affix-end')).toHaveTextContent('%');
    expect(screen.queryByTestId('field-rate-affix-start')).toBeNull();
    expect(rate).toHaveValue('12.5');
    fireEvent.change(rate, { target: { value: '1234.500' } });
    expect(dispatch).toHaveBeenLastCalledWith('change', { field: 'rate', value: '1234.500' });

    const amount = screen.getByTestId('field-amount');
    expect(screen.getByTestId('field-amount-affix-start')).toHaveTextContent('€');
    fireEvent.change(amount, { target: { value: '1234.5' } });
    expect(dispatch).toHaveBeenLastCalledWith('change', {
      field: 'amount',
      value: { [AMOUNT]: '1234.5', [CURRENCY]: 'EUR' },
    });
    // A digit beyond the exponent is refused as typed (spec p10/03 R33).
    dispatch.mockClear();
    fireEvent.change(amount, { target: { value: '1234.505' } });
    expect(dispatch).not.toHaveBeenCalled();
    expect(screen.getByTestId('field-amount-currency')).toHaveTextContent('EUR');

    // No affix in the model: none drawn.
    expect(screen.getByTestId('field-plain')).toBeInTheDocument();
    expect(screen.queryByTestId('field-plain-affix-start')).toBeNull();
    expect(screen.queryByTestId('field-plain-affix-end')).toBeNull();
  });
});
