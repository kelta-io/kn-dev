// The editors a tool's `configEditor` names (kn-dev spec p8/42 R25, C4): a literal table, loaded
// with the designer. A key that is not here gets the generated form alone.
import type { ComponentType } from 'react';
import type { JsonObject } from './document.ts';
import type { Tool } from './parameters.ts';
import { ScriptField, scriptStep } from './script.tsx';

/** What a parameter's own editor gets, in place of its generated control. */
export interface ParameterEditorProps {
  readonly label: string;
  readonly value: unknown;
  /** The task's parameters as they stand. */
  readonly parameters: JsonObject;
  /** The problem of the last refused save at this parameter. */
  readonly error?: string | undefined;
  readonly onChange: (value: unknown) => void;
}

export interface StepEditor {
  /** The parameters it edits itself, by their pointer from the parameters' root. */
  readonly fields: Readonly<Record<string, ComponentType<ParameterEditorProps>>>;
  /** The members a new step named `name` starts with. */
  readonly start: (name: string) => JsonObject;
}

const EDITORS: Readonly<Record<string, StepEditor>> = {
  'core.flows.script': { fields: { '/source': ScriptField }, start: scriptStep },
};

/** The editor of `tool`'s steps, or undefined: the generated form. */
export function editorOf(tool: Tool | undefined): StepEditor | undefined {
  const key = tool?.configEditor;
  return typeof key === 'string' && Object.hasOwn(EDITORS, key) ? EDITORS[key] : undefined;
}
