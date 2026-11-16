// The designer's Design tab (kn-dev spec p3/13 C6–C9, C11, C20): the palette, the outline and the
// breadcrumb of the machine shown, its canvas, the selected state's inspector and the problems.
import { Button, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import {
  type Handle,
  type JsonObject,
  type Machine,
  type MachinePath,
  type Positions,
  STATE_TYPES,
  statePointer,
  typeOfState,
} from './document.ts';
import { FlowCanvas } from './FlowCanvas.tsx';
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
  readonly onAdd: (type: string, tool?: string) => void;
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
  return (
    <div className="grid gap-4">
      <div className="grid gap-4 lg:grid-cols-[14rem_minmax(0,1fr)_22rem]">
        <div className="grid content-start gap-4">
          <nav aria-label={t('core.flows.palette')} data-testid="flow-palette" className="grid gap-2">
            <h2 className="font-semibold text-sm">{t('core.flows.palette')}</h2>
            <p className="text-muted-fg text-xs">{t('core.flows.paletteHint')}</p>
            <h3 className="font-medium text-muted-fg text-xs">{t('core.flows.paletteStates')}</h3>
            <ul className="grid gap-1">
              {PALETTE_STATES.map((type) => (
                <li key={type}>
                  <Button
                    type="button"
                    size="sm"
                    variant="secondary"
                    className="w-full justify-start"
                    testId={`flow-palette-state-${type}`}
                    onClick={() => onAdd(type)}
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
                    .filter((tool) => (tool.category ?? '') === category)
                    .map((tool) => (
                      <li key={tool.key}>
                        <Button
                          type="button"
                          size="sm"
                          variant="secondary"
                          className="w-full justify-start"
                          title={tool.description ?? undefined}
                          testId={`flow-palette-tool-${tool.key}`}
                          onClick={() => onAdd('task', tool.key)}
                        >
                          {tool.displayName}
                        </Button>
                      </li>
                    ))}
                </ul>
              </div>
            ))}
          </nav>
          <nav aria-label={t('core.flows.outline')} data-testid="flow-outline" className="grid gap-1">
            <h2 className="font-semibold text-sm">{t('core.flows.outline')}</h2>
            <ul className="grid gap-1">
              {Object.entries(machine.states).map(([name, state]) => {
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
                      onClick={() => onSelect(name)}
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
        </div>
        <div className="grid content-start gap-2">
          <nav aria-label={t('core.flows.breadcrumb')} data-testid="flow-breadcrumb">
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
            onSelect={onSelect}
            onMove={onMove}
            onConnect={onConnect}
            onDelete={onDelete}
          />
        </div>
        <div className="grid content-start gap-2">
          {selected === null || machine.states[selected] === undefined ? (
            <p className="text-muted-fg text-sm">{t('core.flows.selectHint')}</p>
          ) : (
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
          )}
        </div>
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
