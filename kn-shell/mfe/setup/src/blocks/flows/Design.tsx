// The designer's Design tab (kn-dev spec p3/13 C6–C9, C11, C20): the palette, the outline and the
// breadcrumb of the machine shown, its canvas, the selected state's inspector and the problems.
import { Button, useT } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import {
  type Handle,
  type JsonObject,
  type Machine,
  type MachinePath,
  type Positions,
  STATE_TYPES,
  statePointer,
  transitions,
  typeOfState,
} from './document.ts';
import { exitLabel, FlowCanvas } from './FlowCanvas.tsx';
import { Inspector } from './Inspector.tsx';
import type { FlowSummary, Tool } from './parameters.ts';
import type { Problem } from './problems.ts';

const PALETTE_STATES = STATE_TYPES.filter((type) => type !== 'task');

/** The machines from the definition down to `path`, for the breadcrumb (C7). */
export function crumbs(
  path: MachinePath,
): readonly { readonly path: MachinePath; readonly state: string; readonly branch: number | null }[] {
  const out: { path: MachinePath; state: string; branch: number | null }[] = [];
  let index = 0;
  while (index < path.length) {
    const state = path[index + 1] as string;
    if (path[index + 2] === 'branches') {
      out.push({ path: path.slice(0, index + 4), state, branch: Number(path[index + 3]) });
      index += 4;
    } else {
      out.push({ path: path.slice(0, index + 3), state, branch: null });
      index += 3;
    }
  }
  return out;
}

export interface DesignProps {
  readonly definition: JsonObject;
  readonly positions: Positions;
  readonly path: MachinePath;
  readonly machine: Machine;
  readonly selected: string | null;
  readonly tools: readonly Tool[];
  readonly flows: readonly FlowSummary[];
  readonly suggestions: readonly string[];
  readonly problems: readonly Problem[];
  readonly problemPointers: ReadonlySet<string>;
  readonly onPath: (path: MachinePath) => void;
  readonly onSelect: (name: string | null) => void;
  readonly onAdd: (type: string, tool?: string, exit?: Handle) => void;
  readonly onDefinition: (definition: JsonObject, typing?: string) => void;
  readonly onMove: (name: string, position: { x: number; y: number }) => void;
  readonly onConnect: (from: string, handle: Handle, to: string) => void;
  readonly onRename: (from: string, to: string) => void;
  readonly onSetStart: (name: string) => void;
  readonly onDelete: (name: string) => void;
  readonly onProblem: (problem: Problem) => void;
}

export function Design({
  definition,
  positions,
  path,
  machine,
  selected,
  tools,
  flows,
  suggestions,
  problems,
  problemPointers,
  onPath,
  onSelect,
  onAdd,
  onDefinition,
  onMove,
  onConnect,
  onRename,
  onSetStart,
  onDelete,
  onProblem,
}: DesignProps): ReactNode {
  const t = useT();
  const categories = [...new Set(tools.map((tool) => tool.category ?? ''))].sort();
  const stateErrors = Object.fromEntries(
    problems
      .filter(
        (problem) =>
          problem.state !== null && selected !== null && problem.state.pointer === statePointer(path, selected),
      )
      .map((problem) => [problem.member, problem.message]),
  );
  const [panel, setPanel] = useState<'outline' | 'palette' | null>(null);
  const [search, setSearch] = useState('');
  const [exit, setExit] = useState<Handle>();
  const [focus, setFocus] = useState<{ name: string }>();
  const matches = (label: string) => label.toLocaleLowerCase().includes(search.trim().toLocaleLowerCase());
  const outgoing = transitions(machine).filter((edge) => edge.from === selected);
  const needsExit =
    selected !== null && typeOfState(machine.states[selected] ?? {}) === 'choice' && outgoing.length > 0;
  function toggle(next: 'outline' | 'palette') {
    setSearch('');
    setExit(undefined);
    setPanel(panel === next ? null : next);
  }
  function insert(type: string, tool?: string) {
    onAdd(type, tool, exit);
    setPanel(null);
  }
  return (
    <div className="grid gap-2">
      <div className="flow-workspace">
        <div className="flow-tools">
          <Button
            type="button"
            size="sm"
            variant="secondary"
            aria-expanded={panel === 'outline'}
            onClick={() => toggle('outline')}
          >
            {t('core.flows.outlineToggle')}
          </Button>
          <Button
            type="button"
            size="sm"
            variant="secondary"
            aria-expanded={panel === 'palette'}
            onClick={() => toggle('palette')}
          >
            {'＋ '}
            {t('core.flows.palette')}
          </Button>
        </div>
        {panel && (
          <div className="flow-flyout">
            <input
              type="search"
              className="flow-filter"
              aria-label={t('core.flows.searchSteps')}
              placeholder={t('core.flows.searchSteps')}
              value={search}
              onChange={(e) => setSearch(e.target.value)}
            />
            {panel === 'palette' && (
              <nav aria-label={t('core.flows.palette')} data-testid="flow-palette" className="grid gap-2">
                <h2 className="font-semibold text-sm">{t('core.flows.palette')}</h2>
                {(needsExit || exit) && (
                  <label>
                    {t('core.flows.branchExit')}
                    <select
                      className="flow-filter"
                      value={exit ?? ''}
                      onChange={(e) => setExit((e.target.value as Handle) || undefined)}
                    >
                      <option value="">{t('core.flows.chooseExit')}</option>
                      {outgoing.map((edge) => (
                        <option key={edge.handle} value={edge.handle}>
                          {exitLabel(t, machine.states[edge.from] ?? {}, edge.handle)} → {edge.to}
                        </option>
                      ))}
                    </select>
                  </label>
                )}
                <h3 className="font-medium text-muted-fg text-xs">{t('core.flows.paletteStates')}</h3>
                <ul className="grid gap-1">
                  {PALETTE_STATES.filter((type) => matches(t(`core.flows.type.${type}`))).map((type) => (
                    <li key={type}>
                      <Button
                        type="button"
                        size="sm"
                        variant="secondary"
                        className="w-full justify-start"
                        testId={`flow-palette-state-${type}`}
                        disabled={(needsExit && !exit) || (!!exit && (type === 'fail' || type === 'succeed'))}
                        onClick={() => insert(type)}
                      >
                        {t(`core.flows.type.${type}`)}
                      </Button>
                    </li>
                  ))}
                </ul>
                {categories.map((category) => (
                  <div className="grid gap-1" key={category === '' ? '-' : category}>
                    <h3 className="font-medium text-muted-fg text-xs">
                      {category === '' ? t('core.flows.paletteTools') : category}
                    </h3>
                    <ul className="grid gap-1">
                      {tools
                        .filter((tool) => (tool.category ?? '') === category && matches(tool.displayName))
                        .map((tool) => (
                          <li key={tool.key}>
                            <Button
                              type="button"
                              size="sm"
                              variant="secondary"
                              className="w-full justify-start"
                              title={tool.description ?? undefined}
                              testId={`flow-palette-tool-${tool.key}`}
                              disabled={needsExit && !exit}
                              onClick={() => insert('task', tool.key)}
                            >
                              {tool.displayName}
                            </Button>
                          </li>
                        ))}
                    </ul>
                  </div>
                ))}
              </nav>
            )}
            {panel === 'outline' && (
              <nav aria-label={t('core.flows.outlineToggle')} data-testid="flow-outline" className="grid gap-1">
                <h2 className="font-semibold text-sm">{t('core.flows.outlineToggle')}</h2>
                <ul className="grid gap-1">
                  {Object.entries(machine.states)
                    .filter(([name]) => matches(name))
                    .map(([name, state]) => {
                      const problem = problemPointers.has(statePointer(path, name));
                      return (
                        <li key={name}>
                          <Button
                            type="button"
                            size="sm"
                            variant={selected === name ? 'primary' : 'ghost'}
                            aria-current={selected === name ? 'true' : undefined}
                            className="w-full justify-start"
                            testId={`flow-outline-${name}`}
                            data-problem={problem ? 'true' : undefined}
                            onClick={() => {
                              onSelect(name);
                              setFocus({ name });
                              setPanel(null);
                            }}
                          >
                            {t(machine.startAt === name ? 'core.flows.outlineStart' : 'core.flows.outlineItem', {
                              name,
                              type: t(`core.flows.type.${typeOfState(state)}`),
                            })}
                            {problem ? <span className="sr-only">{t('core.flows.hasProblem')}</span> : null}
                          </Button>
                        </li>
                      );
                    })}
                </ul>
              </nav>
            )}
          </div>
        )}
        <div>
          <nav hidden={path.length === 0} aria-label={t('core.flows.breadcrumb')} data-testid="flow-breadcrumb">
            <ol className="flex flex-wrap items-center gap-1 text-sm">
              <li>
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  aria-current={path.length === 0 ? 'page' : undefined}
                  onClick={() => onPath([])}
                >
                  {t('core.flows.rootMachine')}
                </Button>
              </li>
              {crumbs(path).map((crumb) => (
                <li key={crumb.path.join('/')} className="flex items-center gap-1">
                  <span aria-hidden="true">{'/'}</span>
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    aria-current={crumb.path.length === path.length ? 'page' : undefined}
                    onClick={() => onPath(crumb.path)}
                  >
                    {crumb.branch === null
                      ? t('core.flows.iteratorCrumb', { state: crumb.state })
                      : t('core.flows.branchCrumb', { state: crumb.state, n: crumb.branch + 1 })}
                  </Button>
                </li>
              ))}
            </ol>
          </nav>
          <FlowCanvas
            machine={machine}
            path={path}
            positions={positions}
            selected={selected}
            problems={problemPointers}
            testId="flow-canvas"
            focus={focus}
            onInsert={(name, handle) => {
              onSelect(name);
              setExit(handle);
              setSearch('');
              setPanel('palette');
            }}
            onSelect={(name) => {
              setPanel(null);
              setExit(undefined);
              onSelect(name);
            }}
            onMove={onMove}
            onConnect={onConnect}
            onDelete={onDelete}
          />
        </div>
        {selected !== null && machine.states[selected] && panel !== 'palette' && (
          <aside className="flow-inspector">
            <div className="flow-inspector-head">
              <strong>{selected}</strong>
              <Button
                type="button"
                size="sm"
                variant="ghost"
                aria-label={t('core.flows.closePanel')}
                onClick={() => onSelect(null)}
              >
                {'×'}
              </Button>
            </div>
            <Inspector
              key={statePointer(path, selected)}
              definition={definition}
              path={path}
              machine={machine}
              name={selected}
              tools={tools}
              flows={flows}
              suggestions={suggestions}
              errors={stateErrors}
              onDefinition={onDefinition}
              onRename={(to) => onRename(selected, to)}
              onSetStart={() => onSetStart(selected)}
              onDelete={() => onDelete(selected)}
              onOpen={onPath}
            />
          </aside>
        )}
      </div>
      {problems.length === 0 ? null : (
        <section aria-label={t('core.flows.problems')} data-testid="flow-problems" className="grid gap-1">
          <h2 className="font-semibold text-sm">{t('core.flows.problems')}</h2>
          <ul className="grid gap-1">
            {problems.map((problem, index) => (
              <li key={`${problem.code}-${problem.attribute ?? ''}-${problem.member}-${index}`}>
                <button
                  type="button"
                  className="w-full rounded-md border border-danger px-3 py-1 text-left text-sm"
                  data-testid="flow-problem"
                  data-code={problem.code}
                  data-state={problem.state?.name ?? undefined}
                  onClick={() => onProblem(problem)}
                >
                  {problem.state === null
                    ? t('core.flows.problemAttribute', { attribute: problem.attribute ?? '', message: problem.message })
                    : t('core.flows.problemState', { state: problem.state.name, message: problem.message })}
                </button>
              </li>
            ))}
          </ul>
        </section>
      )}
    </div>
  );
}
