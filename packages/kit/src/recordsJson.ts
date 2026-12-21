import { ExactNumber } from './exact.js';

const MAX_CODE_UNITS = 16 * 1024 * 1024;
const MAX_DEPTH = 64;

/** Read JSON without first rounding the number tokens in known exact columns. */
export function readRecordsJson(text: string, exact: ReadonlySet<string>): unknown {
  if (text.length > MAX_CODE_UNITS) throw new RangeError('Records JSON size exceeds 16 Mi code units');
  let at = 0;
  const number = /-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?/y;

  function spaces(): void {
    while (text[at] === ' ' || text[at] === '\t' || text[at] === '\n' || text[at] === '\r') at++;
  }

  function invalid(reason: string, key?: string): never {
    const field = key === undefined ? '' : ` for ${JSON.stringify(key)}`;
    throw new SyntaxError(`${reason}${field} at offset ${at}`);
  }

  function string(key?: string): string {
    const start = at++;
    while (at < text.length) {
      const next = text[at++];
      if (next === '\\') {
        at++;
      } else if (next === '"') {
        try {
          return JSON.parse(text.slice(start, at)) as string;
        } catch {
          return invalid('Invalid JSON string', key);
        }
      }
    }
    return invalid('Unterminated JSON string', key);
  }

  function decimal(literal: string, key?: string): ExactNumber {
    try {
      return ExactNumber.parse(literal);
    } catch {
      return invalid('Invalid exact decimal', key);
    }
  }

  function value(depth: number, key?: string): unknown {
    spaces();
    const exactField = key !== undefined && exact.has(key);
    const next = text[at];
    if (next === '"') {
      const literal = string(key);
      return exactField ? decimal(literal, key) : literal;
    }
    if (text.startsWith('null', at)) {
      at += 4;
      return null;
    }
    number.lastIndex = at;
    const match = number.exec(text);
    if (match !== null) {
      at = number.lastIndex;
      return exactField ? decimal(match[0], key) : Number(match[0]);
    }
    if (exactField) return invalid('Expected an exact decimal or null', key);
    if (next === '{' || next === '[') {
      if (depth >= MAX_DEPTH) return invalid('Records JSON depth exceeds 64', key);
      return next === '{' ? object(depth + 1) : array(depth + 1);
    }
    if (text.startsWith('true', at)) {
      at += 4;
      return true;
    }
    if (text.startsWith('false', at)) {
      at += 5;
      return false;
    }
    return invalid('Expected a JSON value', key);
  }

  function object(depth: number): Record<string, unknown> {
    const result: Record<string, unknown> = {};
    at++;
    spaces();
    if (text[at] === '}') {
      at++;
      return result;
    }
    for (;;) {
      if (text[at] !== '"') return invalid('Expected a JSON property name');
      const key = string();
      if (Object.hasOwn(result, key)) return invalid('Duplicate JSON property', key);
      spaces();
      if (text[at++] !== ':') return invalid('Expected a colon', key);
      const field = value(depth, key);
      Object.defineProperty(result, key, { value: field, enumerable: true, configurable: true, writable: true });
      spaces();
      const delimiter = text[at++];
      if (delimiter === '}') return result;
      if (delimiter !== ',') return invalid('Expected a comma or closing brace', key);
      spaces();
    }
  }

  function array(depth: number): unknown[] {
    const result: unknown[] = [];
    at++;
    spaces();
    if (text[at] === ']') {
      at++;
      return result;
    }
    for (;;) {
      result.push(value(depth));
      spaces();
      const delimiter = text[at++];
      if (delimiter === ']') return result;
      if (delimiter !== ',') return invalid('Expected a comma or closing bracket');
    }
  }

  const result = value(0);
  spaces();
  if (at !== text.length) return invalid('Unexpected trailing JSON text');
  return result;
}
