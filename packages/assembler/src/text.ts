// Formatted text as literals: the paragraphs of text zones and chart titles. A run that shows a
// parameter's value or a filter's state reads it from the component's `<key>Label`, which
// `labelHooks` declares.

import { type Imports, num, relative, str } from './code.js';
import type { AppParameter, Paragraph, Run } from './input.js';
import { filterInputs, literalCode, parameterInputs, valueCode } from './module.js';

const KIT = '@rayfin-migrate/kit';

/**
 * Paragraphs as a literal. A run showing a query field's value is `field(key)`'s code; only a
 * chart's title has such runs.
 */
export function paragraphs(value: readonly Paragraph[], field?: (fieldKey: string) => string): string {
  const items = value.map((p) => {
    const parts: string[] = [];
    if (p.align !== undefined && p.align !== 'left') parts.push(`align: ${str(p.align)}`);
    parts.push(`runs: [${(p.runs ?? []).map((r) => run(r, field)).join(', ')}]`);
    return `{ ${parts.join(', ')} }`;
  });
  return `[${items.join(', ')}]`;
}

/** The text of paragraphs that are one left-aligned, unstyled line, else undefined. */
export function plainText(value: readonly Paragraph[]): string | undefined {
  const [only, ...rest] = value;
  if (only === undefined || rest.length > 0 || (only.align ?? 'left') !== 'left') return undefined;
  const runs = only.runs ?? [];
  return runs.every((r) => r.input === undefined && r.field === undefined && runStyle(r).length === 0) ? runs.map((r) => r.text).join('') : undefined;
}

function run(value: Run, field?: (fieldKey: string) => string): string {
  let text: string;
  if (value.input !== undefined) text = labelName(value.input);
  else if (value.field !== undefined) {
    if (field === undefined) throw new Error(`a run shows the value of field ${value.field} outside a chart's title`);
    text = field(value.field);
  } else text = str(value.text);
  return `{ ${[`text: ${text}`, ...runStyle(value)].join(', ')} }`;
}

/** The local name of a parameter's value or a filter's state as text shows it. */
export function labelName(input: string): string {
  return `${input}Label`;
}

/** The names of the inputs' values the paragraphs show, in order of first use. */
export function labelNames(texts: readonly (readonly Paragraph[])[]): string[] {
  return [...new Set(inputRuns(texts).map((r) => labelName(r.input)))];
}

/**
 * The lines of a component's body declaring the inputs' values its paragraphs show, each with
 * `useParameterLabel` or `useFilterLabel`, so that the text follows them; empty when they show none.
 */
export function labelHooks(inputs: readonly AppParameter[], texts: readonly (readonly Paragraph[])[], from: string, imports: Imports): string {
  const first = new Map<string, Run & { input: string }>();
  for (const r of inputRuns(texts)) if (!first.has(r.input)) first.set(r.input, r);
  const lines = [...first.values()].map((r) => {
    const [hook, state] = isFilter(inputs, r.input) ? ['useFilterLabel', 'filters'] : ['useParameterLabel', 'parameters'];
    imports.value(KIT, hook);
    imports.value(relative(from, `state/${state}`), state);
    return `  const ${labelName(r.input)} = ${hook}(${labelArgs(inputs, r)});\n`;
  });
  return lines.join('');
}

function isFilter(inputs: readonly AppParameter[], key: string): boolean {
  return filterInputs(inputs).some((f) => f.key === key);
}

/** The arguments that label the input a run shows: the input, and the run's aliases when it has any. */
export function labelArgs(inputs: readonly AppParameter[], r: Run & { input: string }): string {
  const filter = isFilter(inputs, r.input);
  const parameter = parameterInputs(inputs).find((p) => p.key === r.input);
  if (parameter === undefined && !filter) throw new Error(`a run shows the value of ${r.input}, which is no parameter and no filter`);
  const aliases = (r.aliases ?? []).map((a) => `[${parameter === undefined ? literalCode(a.value) : valueCode(parameter.input.valueType, a.value)}, ${str(a.label)}]`);
  return [`${filter ? 'filters' : 'parameters'}.${r.input}`, ...(aliases.length > 0 ? [`[${aliases.join(', ')}]`] : [])].join(', ');
}

function inputRuns(texts: readonly (readonly Paragraph[])[]): (Run & { input: string })[] {
  return texts.flatMap((t) => t.flatMap((p) => (p.runs ?? []).filter((r): r is Run & { input: string } => r.input !== undefined)));
}

/**
 * A run's style properties: what the workbook sets. What it leaves unset takes the library's
 * default for the kind of text, which differs by kind as Tableau's does.
 */
export function runStyle(value: Run): string[] {
  const parts: string[] = [];
  if (value.bold === true) parts.push('bold: true');
  if (value.italic === true) parts.push('italic: true');
  if (value.underline === true) parts.push('underline: true');
  if (value.fontFamily !== undefined) parts.push(`fontFamily: ${str(value.fontFamily)}`);
  if (value.fontSize !== undefined) parts.push(`fontSize: ${num(value.fontSize)}`);
  if (value.color !== undefined) parts.push(`color: ${str(value.color)}`);
  return parts;
}