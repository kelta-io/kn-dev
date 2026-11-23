// One machine on a canvas (kn-dev spec p3/13 C5–C7, C16, C20, D1, D2): `@xyflow/react` draws the
// states and transitions, dagre places the states without a position. Every action has a path
// without dragging (C20): a node is a focusable button named by its state and type; Enter selects
// it, Delete deletes it, the arrow keys move it. The run screen draws it read-only with each state's
// latest step status.
import { useT } from '@kn/ui';
import {
  Background,
  BaseEdge,
  type Connection,
  Controls,
  type Edge,
  EdgeLabelRenderer,
  type EdgeProps,
  getSmoothStepPath,
  Handle,
  MarkerType,
  type Node,
  type NodeProps,
  type NodeTypes,
  Panel,
  Position,
  ReactFlow,
  ReactFlowProvider,
  useReactFlow,
  useViewport,
} from '@xyflow/react';
import { type KeyboardEvent, memo, type ReactNode, useEffect, useMemo, useRef } from 'react';
import {
  type Handle as Exit,
  handlesOf,
  type Machine,
  type MachinePath,
  type Positions,
  statePointer,
  transitions,
  typeOfState,
} from './document.ts';
import { NODE_HEIGHT, NODE_WIDTH, placeMachine } from './layout.ts';

const STEP = 10;

interface StateData extends Record<string, unknown> {
  readonly name: string;
  readonly type: string;
  readonly label: string;
  readonly start: boolean;
  readonly problem: boolean;
  readonly selected: boolean;
  readonly status: string | null;
  readonly dimmed: boolean;
  readonly exits: readonly { readonly id: Exit; readonly label: string }[];
  readonly readOnly: boolean;
  readonly onKey: (name: string, event: KeyboardEvent<HTMLDivElement>) => void;
  readonly onPick: (name: string) => void;
}

type StateNode = Node<StateData, 'state'>;

const TONE: Readonly<Record<string, string>> = {
  SUCCEEDED: 'border-success',
  FAILED: 'border-danger',
  CAUGHT: 'border-warning',
  RETRYING: 'border-warning',
  RUNNING: 'border-primary',
};

const StateBox = memo(function StateBox({ data }: NodeProps<StateNode>): ReactNode {
  const t = useT();
  const detail =
    data.status === null ? data.label : t('core.flows.nodeStatus', { type: data.label, status: data.status });
  return (
    // biome-ignore lint/a11y/useSemanticElements: the node holds xyflow's handles, which are divs and cannot sit in a button.
    <div
      role="button"
      tabIndex={0}
      aria-label={t('core.flows.nodeLabel', { name: data.name, type: detail })}
      aria-pressed={data.selected}
      data-testid={`flow-node-${data.name}`}
      data-kind={data.type}
      data-start={data.start ? 'true' : undefined}
      data-problem={data.problem ? 'true' : undefined}
      data-status={data.status ?? undefined}
      onKeyDown={(event) => data.onKey(data.name, event)}
      onClick={() => data.onPick(data.name)}
      className={[
        'flex flex-col justify-center rounded-md border-2 bg-surface px-3 text-fg text-sm shadow-xs outline-none focus-visible:ring-2 focus-visible:ring-ring',
        data.problem
          ? 'border-danger'
          : data.status === null
            ? 'border-border'
            : (TONE[data.status] ?? 'border-border'),
        data.selected ? 'ring-2 ring-primary' : '',
        data.dimmed ? 'opacity-50' : '',
      ].join(' ')}
      style={{ width: NODE_WIDTH, height: NODE_HEIGHT }}
    >
      <Handle type="target" position={Position.Top} isConnectable={!data.readOnly} />
      <span className="flow-node-icon" aria-hidden="true">
        {{ choice: '◇', task: '▤', wait: '◷', succeed: '✓', fail: '×', parallel: '⑂', map: '⊞', pass: '→' }[data.type]}
      </span>
      <span className="truncate font-medium">
        {data.start ? <span aria-hidden="true">{'▸ '}</span> : null}
        {data.name}
      </span>
      {/* A space between the lines, so the visible text reads as the label does (WCAG 2.5.3). */}{' '}
      <span className="truncate text-muted-fg text-xs">{detail}</span>
      {data.exits.map((exit, index) => (
        <Handle
          key={exit.id}
          id={exit.id}
          type="source"
          position={Position.Bottom}
          isConnectable={!data.readOnly}
          title={exit.label}
          style={{ left: `${((index + 1) * 100) / (data.exits.length + 1)}%` }}
        />
      ))}
    </div>
  );
});

const NODE_TYPES: NodeTypes = { state: StateBox };

type EditableEdge = Edge<{ insert?: () => void; caption: string }, 'transition'>;
function TransitionEdge(props: EdgeProps<EditableEdge>) {
  const [path, x, y] = getSmoothStepPath(props);
  return (
    <>
      <BaseEdge path={path} {...(props.markerEnd ? { markerEnd: props.markerEnd } : {})} style={props.style} />
      <EdgeLabelRenderer>
        <div
          className="flow-edge-label nodrag nopan"
          style={{ transform: `translate(-50%,-50%) translate(${x}px,${y}px)` }}
        >
          {props.label && <span title={String(props.label)}>{props.label}</span>}
          {props.data?.insert && (
            <button type="button" aria-label={props.data.caption} onClick={props.data.insert}>
              {'+'}
            </button>
          )}
        </div>
      </EdgeLabelRenderer>
    </>
  );
}
const EDGE_TYPES = { transition: TransitionEdge };

export interface FlowCanvasProps {
  readonly machine: Machine;
  readonly path: MachinePath;
  readonly positions: Positions;
  readonly testId: string;
  readonly focus?: { name: string } | undefined;
  readonly onInsert?: (name: string, handle: Exit) => void;
  readonly selected?: string | null;
  readonly problems?: ReadonlySet<string>;
  /** Run screen: each state's latest step status; a state without one is dimmed. */
  readonly statuses?: ReadonlyMap<string, string>;
  readonly readOnly?: boolean;
  readonly onSelect?: (name: string) => void;
  readonly onMove?: (name: string, position: { x: number; y: number }) => void;
  readonly onConnect?: (from: string, handle: Exit, to: string) => void;
  readonly onDelete?: (name: string) => void;
}

export function exitLabel(t: ReturnType<typeof useT>, state: Readonly<Record<string, unknown>>, exit: Exit): string {
  if (exit === 'next') return t('core.flows.exitNext');
  if (exit === 'default') return t('core.flows.exitDefault');
  const [kind, index] = exit.split(':') as [string, string];
  if (kind === 'choice') {
    const rule = Array.isArray(state.choices) ? state.choices[Number(index)] : null;
    if (rule && typeof rule.variable === 'string' && typeof rule.operator === 'string') {
      const field = rule.variable.replace(/^\$\./, '');
      if (rule.operator === 'isPresent')
        return t(rule.value === false ? 'core.flows.absent' : 'core.flows.present', { field });
      const comparison: Record<string, string> = { eq: '=', ne: '≠', gt: '>', gte: '≥', lt: '<', lte: '≤' };
      if (comparison[rule.operator] && ['string', 'number', 'boolean'].includes(typeof rule.value))
        return `${field} ${comparison[rule.operator]} ${rule.value}`;
    }
    return t('core.flows.exitRule', { n: Number(index) + 1 });
  }
  const catcher = (state.catch as readonly Readonly<Record<string, unknown>>[] | undefined)?.[Number(index)];
  const errors = Array.isArray(catcher?.errors) ? (catcher.errors as readonly string[]).join(', ') : '';
  return t('core.flows.exitCatch', { errors });
}

function Canvas({
  machine,
  path,
  positions,
  testId,
  selected = null,
  problems,
  statuses,
  readOnly = false,
  onSelect,
  onMove,
  onConnect,
  onDelete,
  focus,
  onInsert,
}: FlowCanvasProps): ReactNode {
  const t = useT();
  const placed = useMemo(() => placeMachine(machine, path, positions), [machine, path, positions]);
  const container = useRef<HTMLDivElement>(null);
  const flow = useReactFlow();
  const { zoom } = useViewport();
  const centered = useRef<typeof focus>(undefined);
  useEffect(() => {
    if (!focus || centered.current === focus) return;
    const at = placed[focus.name];
    if (!at) return;
    centered.current = focus;
    const width = container.current?.clientWidth ?? 800;
    void flow.setViewport({ x: width * (width > 760 ? 0.35 : 0.5) - (at.x + NODE_WIDTH / 2), y: 100 - at.y, zoom: 1 });
  }, [focus, placed, flow]);
  const nodes = useMemo<StateNode[]>(() => {
    const onKey = (name: string, event: KeyboardEvent<HTMLDivElement>) => {
      const at = placed[name] ?? { x: 0, y: 0 };
      const step = event.shiftKey ? STEP * 5 : STEP;
      const moves: Readonly<Record<string, readonly [number, number]>> = {
        ArrowUp: [0, -step],
        ArrowDown: [0, step],
        ArrowLeft: [-step, 0],
        ArrowRight: [step, 0],
      };
      const move = moves[event.key];
      if (event.key === 'Enter' || event.key === ' ') {
        event.preventDefault();
        onSelect?.(name);
      } else if ((event.key === 'Delete' || event.key === 'Backspace') && !readOnly) {
        event.preventDefault();
        event.stopPropagation();
        onDelete?.(name);
      } else if (move !== undefined && !readOnly) {
        event.preventDefault();
        onMove?.(name, { x: at.x + move[0], y: at.y + move[1] });
      }
    };
    return Object.entries(machine.states).map(([name, state]) => {
      const type = typeOfState(state);
      const status = statuses?.get(name) ?? null;
      return {
        id: name,
        type: 'state',
        position: placed[name] ?? { x: 0, y: 0 },
        draggable: !readOnly,
        selectable: false,
        focusable: false,
        data: {
          name,
          type,
          label: t(`core.flows.type.${type}`),
          start: machine.startAt === name,
          problem: problems?.has(statePointer(path, name)) ?? false,
          selected: selected === name,
          status,
          dimmed: statuses !== undefined && status === null,
          exits: handlesOf(state).map((id) => ({ id, label: exitLabel(t, state, id) })),
          readOnly,
          onKey,
          onPick: (picked: string) => onSelect?.(picked),
        },
      };
    });
  }, [machine, path, placed, problems, statuses, selected, readOnly, onSelect, onMove, onDelete, t]);
  const edges = useMemo<Edge[]>(
    () =>
      transitions(machine)
        .filter((transition) => Object.hasOwn(machine.states, transition.to))
        .map((transition) => {
          const state = machine.states[transition.from] ?? {};
          const caught = transition.handle.startsWith('catch:');
          return {
            id: `${transition.from}:${transition.handle}`,
            type: readOnly ? 'smoothstep' : 'transition',
            data: {
              caption: t('core.flows.insert', { from: transition.from, to: transition.to }),
              insert: onInsert ? () => onInsert(transition.from, transition.handle) : undefined,
            },
            source: transition.from,
            sourceHandle: transition.handle,
            target: transition.to,
            label: transition.handle === 'next' ? undefined : exitLabel(t, state, transition.handle),
            markerEnd: { type: MarkerType.ArrowClosed },
            focusable: false,
            selectable: false,
            ...(caught ? { style: { strokeDasharray: '6 4' } } : {}),
          };
        }),
    [machine, t, readOnly, onInsert],
  );
  return (
    <div
      ref={container}
      className={readOnly ? 'h-[28rem] w-full rounded-md border border-border bg-muted' : 'flow-graph'}
      data-testid={testId}
    >
      <ReactFlow
        nodes={nodes}
        edges={edges}
        nodeTypes={NODE_TYPES}
        edgeTypes={EDGE_TYPES}
        fitView={readOnly}
        onInit={(instance) => {
          if (readOnly) return;
          const at = placed[machine.startAt ?? ''] ?? Object.values(placed)[0];
          if (at)
            void instance.setViewport({
              x: (container.current?.clientWidth ?? 800) / 2 - at.x - NODE_WIDTH / 2,
              y: 82 - at.y,
              zoom: 1,
            });
        }}
        minZoom={0.2}
        nodesDraggable={!readOnly}
        nodesConnectable={!readOnly}
        nodesFocusable={false}
        edgesFocusable={false}
        elementsSelectable={false}
        deleteKeyCode={null}
        disableKeyboardA11y
        proOptions={{ hideAttribution: true }}
        onNodeDragStop={(_, node) =>
          onMove?.(node.id, { x: Math.round(node.position.x), y: Math.round(node.position.y) })
        }
        onConnect={(connection: Connection) => {
          if (connection.sourceHandle !== null && connection.sourceHandle !== undefined) {
            onConnect?.(connection.source, connection.sourceHandle as Exit, connection.target);
          }
        }}
      >
        <Background />
        {readOnly ? (
          <Controls showInteractive={false} />
        ) : (
          <Panel position="bottom-right" className="flow-zoom">
            <button type="button" aria-label={t('core.flows.zoomOut')} onClick={() => void flow.zoomOut()}>
              {'−'}
            </button>
            <span>
              {Math.round(zoom * 100)}
              {'%'}
            </span>
            <button type="button" aria-label={t('core.flows.zoomIn')} onClick={() => void flow.zoomIn()}>
              {'+'}
            </button>
            <button type="button" onClick={() => void flow.fitView({ padding: 0.12 })}>
              {t('core.flows.fit')}
            </button>
          </Panel>
        )}
      </ReactFlow>
    </div>
  );
}

/** The canvas with its own xyflow store, so two canvases on one page never share state. */
export function FlowCanvas(props: FlowCanvasProps): ReactNode {
  return (
    <ReactFlowProvider key={JSON.stringify(props.path)}>
      <Canvas {...props} />
    </ReactFlowProvider>
  );
}
