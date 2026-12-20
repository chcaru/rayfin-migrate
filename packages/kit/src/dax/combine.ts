/**
 * Several statements in one request's text: the planner's rule (`combine` in
 * `crates/plan/src/requests.rs`), byte for byte, so that the text the app sends for a request is
 * the text the planner proved (`docs/spikes/fusion.md`, "Requests"). One statement is its own
 * text. Several share one `DEFINE` of their measures (each measure once, in the order first
 * defined), and each is `EVALUATE`, then its own variables and `RETURN` when it has variables,
 * then its table expression and its `ORDER BY`.
 */

/** Why statements do not combine. */
export class CombineError extends Error {
  override readonly name = 'CombineError';
}

/** A request's text, and the line (from 1) of each statement's `EVALUATE`. */
export interface CombinedText {
  readonly text: string;
  readonly firstLines: readonly number[];
}

interface Item {
  /** Its definition up to its `=`: `    MEASURE 'T'[name]`. */
  readonly key: string;
  readonly text: string;
}

interface Parts {
  readonly measures: readonly Item[];
  readonly vars: readonly string[];
  readonly evaluate: number;
  readonly body: string;
  readonly order: string;
}

type Line = 'define' | 'measure' | 'var' | 'evaluate' | 'order' | 'other';

/** Rust's `char::is_alphanumeric`. */
const ALPHANUMERIC = /^[\p{Alphabetic}\p{Nd}\p{Nl}\p{No}]$/u;
const isAlphanumeric = (c: string): boolean => ALPHANUMERIC.test(c);

/** The first line of `rest` without the marks of a flattened template's optional groups. */
function unmarked(rest: string): string {
  const end = rest.indexOf('\n');
  const line = end < 0 ? rest : rest.slice(0, end);
  let out = '';
  let inMark = false;
  for (const c of line) {
    if (c === '\u{E001}') inMark = true;
    else if (c === '\u{E003}') inMark = false;
    else if (c === '\u{E004}') continue;
    else if (!inMark) out += c;
  }
  return out;
}

function lineKind(rest: string): Line {
  const line = unmarked(rest);
  const keyword = (k: string): boolean => {
    if (!line.startsWith(k)) return false;
    const r = line.slice(k.length);
    return r === '' || r.startsWith('\n') || r.startsWith(' ') || r.startsWith('\r');
  };
  if (keyword('DEFINE')) return 'define';
  if (line.startsWith('    MEASURE ')) return 'measure';
  if (line.startsWith('    VAR ')) return 'var';
  if (keyword('EVALUATE')) return 'evaluate';
  if (line.startsWith('ORDER BY ')) return 'order';
  return 'other';
}

/** Each offset of `text` outside a literal (`"…"`, `'…'`, `[…]`, the closing mark doubled inside), with its character. */
function outside(text: string): [number, string][] {
  const out: [number, string][] = [];
  let close: string | undefined;
  let i = 0;
  while (i < text.length) {
    const c = String.fromCodePoint(text.codePointAt(i) ?? 0);
    const next = i + c.length;
    if (close !== undefined) {
      if (c === close) {
        if (text.startsWith(close, next)) {
          i = next + close.length;
          continue;
        }
        close = undefined;
      }
    } else {
      out.push([i, c]);
      close = c === '"' ? '"' : c === "'" ? "'" : c === '[' ? ']' : undefined;
    }
    i = next;
  }
  return out;
}

function lineStarts(text: string): number[] {
  const out = [0];
  for (const [i, c] of outside(text)) if (c === '\n' && i + 1 < text.length) out.push(i + 1);
  return out;
}

/** Rust's `str::trim` and `str::trim_start`: Unicode whitespace. */
const trim = (s: string): string => s.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '');
const trimStart = (s: string): string => s.replace(/^\p{White_Space}+/u, '');

function varName(line: string): string | undefined {
  const trimmed = trimStart(line);
  if (!trimmed.startsWith('VAR ')) return undefined;
  const rest = trimStart(trimmed.slice(4));
  let name = '';
  for (const c of rest) {
    if (!(isAlphanumeric(c) || c === '_')) break;
    name += c;
  }
  return name === '' ? undefined : name;
}

function reads(text: string, name: string): boolean {
  const word = (c: string | undefined): boolean => c !== undefined && (isAlphanumeric(c) || c === '_' || c === '.');
  return outside(text).some(([i]) => {
    if (!text.startsWith(name, i)) return false;
    const before = Array.from(text.slice(0, i)).at(-1);
    const after = text.slice(i + name.length).codePointAt(0);
    return !word(before) && !word(after === undefined ? undefined : String.fromCodePoint(after));
  });
}


function parse(text: string): Parts {
  const kinds = lineStarts(text)
    .map((at) => [at, lineKind(text.slice(at))] as const)
    .filter(([, kind]) => kind !== 'other');
  const measures: Item[] = [];
  const vars: string[] = [];
  let evaluate: number | undefined;
  let order: number | undefined;
  const first = kinds[0];
  if (first === undefined || first[0] !== 0 || (first[1] !== 'define' && first[1] !== 'evaluate')) {
    throw new CombineError('it does not start with DEFINE or EVALUATE');
  }
  kinds.forEach(([at, kind], n) => {
    const end = kinds[n + 1]?.[0] ?? text.length;
    const item = text.slice(at, end);
    if (evaluate === undefined && kind === 'define' && n === 0) {
      if (trim(item) !== 'DEFINE') throw new CombineError('DEFINE is not on a line of its own');
    } else if (evaluate === undefined && kind === 'measure') {
      if (vars.length > 0) throw new CombineError('a measure follows a variable');
      const equals = outside(item).find(([, c]) => c === '=');
      if (equals === undefined) throw new CombineError('a measure has no =');
      measures.push({ key: item.slice(0, equals[0]), text: item });
    } else if (evaluate === undefined && kind === 'var') {
      vars.push(item);
    } else if (evaluate === undefined && kind === 'evaluate') {
      evaluate = at;
    } else if (evaluate !== undefined && kind === 'order' && order === undefined) {
      order = at;
    } else {
      throw new CombineError(`unexpected ${kind} at offset ${at}`);
    }
  });
  if (evaluate === undefined) throw new CombineError('it has no EVALUATE');
  for (const v of vars) {
    const name = varName(unmarked(v));
    if (name === undefined) continue;
    const m = measures.find((m) => reads(m.text, name));
    if (m !== undefined) throw new CombineError(`the measure ${trim(m.key)} reads the variable ${name}`);
  }
  return {
    measures,
    vars,
    evaluate,
    body: text.slice(evaluate + 'EVALUATE'.length, order ?? text.length),
    order: order === undefined ? '' : text.slice(order),
  };
}


const newlines = (text: string): number => text.split('\n').length - 1;

/**
 * One request's text for `statements`, each a query as the planner writes it.
 * @throws {CombineError} when there is no statement, a statement is not one query as the planner
 * writes it (one optional `DEFINE` of measures and then variables, one `EVALUATE`, an optional
 * `ORDER BY`), or two statements define a measure differently.
 */
export function combine(statements: readonly string[]): CombinedText {
  const parsed = statements.map((text, i) => {
    try {
      return parse(text);
    } catch (error) {
      if (!(error instanceof CombineError)) throw error;
      throw new CombineError(`statement ${i + 1} is not a query as the planner writes it: ${error.message}`);
    }
  });
  const [only] = parsed;
  if (only === undefined) throw new CombineError('a request has no statement');
  if (parsed.length === 1) {
    const text = statements[0] ?? '';
    return { text, firstLines: [1 + newlines(text.slice(0, only.evaluate))] };
  }
  const measures: Item[] = [];
  for (const parts of parsed) {
    for (const m of parts.measures) {
      const pooled = measures.find((p) => p.key === m.key);
      if (pooled === undefined) measures.push(m);
      else if (pooled.text !== m.text) throw new CombineError(`two statements define the measure ${trim(m.key)} differently`);
    }
  }
  const out: string[] = [];
  let lines = 0;
  const push = (text: string): void => {
    out.push(text);
    lines += newlines(text);
  };
  const line = (text: string): void => push(text.endsWith('\n') ? text : `${text}\n`);
  if (measures.length > 0) {
    push('DEFINE\n');
    for (const m of measures) line(m.text);
  }
  const firstLines: number[] = [];
  for (const parts of parsed) {
    firstLines.push(1 + lines);
    push('EVALUATE');
    if (parts.vars.length > 0) {
      push('\n');
      for (const v of parts.vars) line(v);
      push('    RETURN');
    }
    line(parts.body);
    if (parts.order !== '') line(parts.order);
  }
  return { text: out.join(''), firstLines };
}
