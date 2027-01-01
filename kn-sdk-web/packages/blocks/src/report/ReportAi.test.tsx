/** The question, a draft's conversation, the summary and what changed, over the core's models (kn-dev spec p11/03 R36, R40–R43). */
import type { RenderModelReportAsk, RenderModelReportPage } from '@kn/protocol';
import { fireEvent, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { renderBlock } from '../testing/render.tsx';
import { fixtureNode } from '../testing/reportFixture.ts';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import library from './conformance/kn.report-ask.json' with { type: 'json' };
import draft from './conformance/kn.report-page.draft.json' with { type: 'json' };
import questions from './conformance/kn.report-page.draft-questions.json' with { type: 'json' };
import summary from './conformance/kn.report-page.summary.json' with { type: 'json' };
import { ReportAskNode } from './ReportAsk.tsx';
import { ReportPageNode } from './ReportPage.tsx';

const page = (fixture: unknown, steps?: number): RenderModelReportPage =>
  fixtureNode(fixture, 'report-page', steps).model as RenderModelReportPage;

function props<Model>(model: Model) {
  const dispatch = vi.fn();
  const given = {
    testId: 'view-node-n',
    nodeId: 'n',
    props: {},
    model,
    slots: { children: <span>body</span> },
    slotIds: {},
    on: {},
    dispatch,
    pending: false,
  } as unknown as ViewComponentProps<Model>;
  return { given, dispatch };
}

function draw(model: RenderModelReportPage) {
  const { given, dispatch } = props(model);
  return { dispatch, ...renderBlock(<ReportPageNode {...given} />) };
}

describe('the question', () => {
  const ask = fixtureNode(library, 'ask', 2).model as RenderModelReportAsk;

  function open(model: RenderModelReportAsk) {
    const { given, dispatch } = props(model);
    renderBlock(<ReportAskNode {...given} />);
    return dispatch;
  }

  it('is sent by its button and by Enter, not by Shift+Enter or while a word is composed', () => {
    const dispatch = open(ask);
    const input = screen.getByRole('textbox', { name: 'blocks.report.ask.label' });
    expect(input).toHaveAccessibleDescription('blocks.report.ask.sent');
    fireEvent.change(input, { target: { value: 'Open deals' } });
    expect(dispatch).toHaveBeenLastCalledWith('question', { value: 'Open deals' });
    fireEvent.keyDown(input, { key: 'Enter', shiftKey: true });
    fireEvent.keyDown(input, { key: 'Enter', isComposing: true });
    expect(dispatch).toHaveBeenCalledTimes(1);
    fireEvent.keyDown(input, { key: 'Enter' });
    fireEvent.click(screen.getByTestId('kn-report-ask-submit'));
    expect(dispatch.mock.calls.slice(1)).toEqual([['ask'], ['ask']]);
  });

  it('says what is wrong at the input', () => {
    open(fixtureNode(library, 'ask').model as RenderModelReportAsk);
    expect(screen.getByRole('textbox')).toBeInvalid();
    expect(screen.getByText('blocks.report.ask.needed')).toBeTruthy();
  });

  it('is one line where it is not set up, and nothing for anyone else', () => {
    open({ ask: null, setup: 'Set reports.ai.model.', create: null });
    expect(screen.getByTestId('kn-report-ask-setup').textContent).toBe('Set reports.ai.model.');
    expect(screen.queryByRole('textbox')).toBeNull();
  });

  it('has the way to the builder beside it, also where nobody may ask (kn-dev spec p11/04 R1)', () => {
    open({
      ask: null,
      setup: null,
      create: { label: 'New report', link: { route: 'core.app.report-new', params: {} } },
    } as never);
    expect(screen.getByTestId('kn-report-create')).toHaveAccessibleName('New report');
    expect(screen.getByTestId('kn-report-create')).toHaveAttribute('href');
  });

  it('draws nothing when it is off', () => {
    open({ ask: null, setup: null, create: null });
    expect(screen.queryByTestId('kn-report-ask-block')).toBeNull();
  });
});

describe('a draft', () => {
  it('says what it does and can be stopped, with no report yet', () => {
    const { dispatch } = draw(page(draft, 2));
    expect(screen.getByTestId('kn-report-draft-progress').textContent).toBe('blocks.report.draft.step.drafting');
    expect(screen.getByTestId('kn-report-draft-empty')).toBeTruthy();
    expect(screen.queryByText('body')).toBeNull();
    expect(screen.getByTestId('kn-report-ask-submit')).toBeDisabled();
    fireEvent.click(screen.getByTestId('kn-report-draft-stop'));
    expect(dispatch).toHaveBeenCalledWith('stop');
  });

  it('opens its report beside the conversation, and Change moves into the input', () => {
    const { dispatch } = draw(page(draft, 5));
    expect(screen.getByText('body')).toBeTruthy();
    expect(screen.getAllByTestId('kn-report-action').map((each) => each.dataset.key)).toEqual(['save', 'refresh']);
    const change = screen.getAllByTestId('kn-report-change')[1] as HTMLElement;
    expect(change.getAttribute('aria-label')).toContain('this month');
    fireEvent.click(change);
    expect(dispatch).toHaveBeenLastCalledWith('change', { dataset: 0, row: 1 });
    expect(document.activeElement).toBe(screen.getByTestId('kn-report-ask-input'));
    fireEvent.click(screen.getByTestId('kn-report-suggestion'));
    expect(dispatch).toHaveBeenLastCalledWith('suggest', { index: 0 });
  });

  it('asks for a title before it saves', () => {
    draw(page(draft));
    expect(screen.getByTestId('kn-report-dialog-input')).toHaveValue('Sales by region');
  });

  it('offers the answers as buttons', () => {
    const { dispatch } = draw(page(questions));
    const [first, second] = screen.getAllByRole('group');
    const answers = within(first as HTMLElement).getAllByRole('button');
    expect(answers.map((each) => each.getAttribute('aria-pressed'))).toEqual(['false', 'true']);
    fireEvent.click(within(second as HTMLElement).getAllByRole('button')[0] as HTMLElement);
    expect(dispatch).toHaveBeenLastCalledWith('answer', { question: 1, answer: 0 });
  });
});

describe('the summary', () => {
  it('is a labelled section whose label is always there', () => {
    draw(page(summary, 8));
    const section = screen.getByRole('region', { name: 'blocks.report.summary.title' });
    expect(within(section).getByTestId('kn-report-summary-text').getAttribute('lang')).toBe('en');
    expect(within(section).getByTestId('kn-report-summary-label').textContent).toBe(
      'blocks.report.summary.label blocks.report.summary.partial',
    );
  });

  it('leaves the report readable while it is written', () => {
    draw(page(summary, 5));
    expect(screen.getByTestId('kn-report-summary').getAttribute('data-status')).toBe('writing');
    expect(screen.queryByTestId('kn-report-summary-text')).toBeNull();
    expect(screen.getByText('body')).toBeTruthy();
  });

  it('is offered for the figures of a changed parameter', () => {
    const { dispatch } = draw(page(summary, 11));
    fireEvent.click(screen.getByTestId('kn-report-summarize'));
    expect(dispatch).toHaveBeenCalledWith('summarize');
  });
});

describe('what changed', () => {
  it('is asked for from a figure’s drawer', () => {
    const { dispatch } = draw(page(summary, 13));
    fireEvent.click(screen.getByTestId('kn-report-changed-ask'));
    expect(dispatch).toHaveBeenCalledWith('explain');
  });

  it('is bars and the same figures as a table', () => {
    const { dispatch } = draw(page(summary));
    const section = screen.getByTestId('kn-report-changed');
    expect(within(section).getAllByTestId('kn-report-changed-bar')).toHaveLength(2);
    expect(
      within(section)
        .getAllByRole('rowheader')
        .map((each) => each.textContent),
    ).toEqual(['South', 'North']);
    fireEvent.change(screen.getByTestId('kn-report-changed-by'), { target: { value: 'stage' } });
    expect(dispatch).toHaveBeenLastCalledWith('explainBy', { value: 'stage' });
  });
});
