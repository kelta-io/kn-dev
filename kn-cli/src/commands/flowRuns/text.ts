/** A run as text: `key\tvalue` lines of the attributes the server sent. */
import { cell } from '../shared/lists.ts';
import type { Resource } from '../shared/request.ts';

export function runText(run: Resource): string {
  const lines = [`id\t${run.id}`];
  for (const [name, value] of Object.entries(run.attributes ?? {})) lines.push(`${name}\t${cell(value)}`);
  return lines.join('\n');
}
