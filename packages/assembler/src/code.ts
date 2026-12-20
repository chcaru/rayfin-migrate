// Small helpers for writing TypeScript source: literals, JSX attributes and import lists. Emitters
// write code roughly formatted; prettier gives it its final shape.

const IDENTIFIER = /^[A-Za-z_$][A-Za-z0-9_$]*$/;

// Whitespace other than space, tab and newline (ESLint's no-irregular-whitespace set): written as an
// escape in literals, since it is invisible in source.
const IRREGULAR = /[\v\f\u0085\u00a0\u1680\u180e\u2000-\u200b\u2028\u2029\u202f\u205f\u3000\ufeff]/;

function escaped(code: number): string {
  return `\\u${code.toString(16).padStart(4, '0')}`;
}

/** A single-quoted string literal. */
export function str(value: string): string {
  let out = "'";
  for (const ch of value) {
    const code = ch.codePointAt(0) ?? 0;
    if (ch === '\\') out += '\\\\';
    else if (ch === "'") out += "\\'";
    else if (ch === '\n') out += '\\n';
    else if (ch === '\r') out += '\\r';
    else if (ch === '\t') out += '\\t';
    else if (code < 0x20 || IRREGULAR.test(ch)) out += escaped(code);
    else out += ch;
  }
  return `${out}'`;
}

/** Literal text inside a template literal: backticks, `${`, control characters and irregular whitespace escaped. */
export function templateText(value: string): string {
  let out = '';
  for (const [i, ch] of [...value].entries()) {
    const code = ch.codePointAt(0) ?? 0;
    if (ch === '\\' || ch === '`') out += `\\${ch}`;
    else if (ch === '$' && value[i + 1] === '{') out += '\\$';
    else if (ch === '\n') out += '\\n';
    else if (ch === '\r') out += '\\r';
    else if (ch === '\t') out += '\\t';
    else if (code < 0x20 || IRREGULAR.test(ch)) out += escaped(code);
    else out += ch;
  }
  return out;
}

/** A property key: bare when it is an identifier, quoted otherwise. */
export function key(name: string): string {
  return IDENTIFIER.test(name) ? name : str(name);
}

/** A JSON value as a TypeScript literal. */
export function literal(value: unknown): string {
  if (value === null || value === undefined) return 'null';
  if (typeof value === 'string') return str(value);
  if (typeof value === 'number') return num(value);
  if (typeof value === 'boolean') return String(value);
  if (Array.isArray(value)) return `[${value.map(literal).join(', ')}]`;
  if (typeof value === 'object') {
    const entries = Object.entries(value as Record<string, unknown>).filter(([, v]) => v !== undefined);
    if (entries.length === 0) return '{}';
    return `{ ${entries.map(([k, v]) => `${key(k)}: ${literal(v)}`).join(', ')} }`;
  }
  throw new Error(`no literal for ${typeof value}`);
}

/** A number literal. */
export function num(value: number): string {
  if (!Number.isFinite(value)) throw new Error(`not a finite number: ${value}`);
  return Object.is(value, -0) ? '0' : String(value);
}

/** A JSX attribute (`name="text"` or `name={expression}`); `undefined` leaves it out. */
export function attr(name: string, value: string | number | boolean | undefined, expression = false): string {
  if (value === undefined) return '';
  if (value === true && !expression) return ` ${name}`;
  if (typeof value === 'string' && !expression && /^[^"{}<>&\\\n]*$/.test(value) && !IRREGULAR.test(value)) return ` ${name}="${value}"`;
  if (typeof value === 'string' && !expression) return ` ${name}={${str(value)}}`;
  return ` ${name}={${typeof value === 'number' ? num(value) : String(value)}}`;
}

/** A JSDoc comment of one paragraph; `*\/` in the text is broken up and irregular whitespace made a space. */
export function doc(text: string): string {
  return `/** ${text.replaceAll('*/', '*\\/').replace(new RegExp(IRREGULAR.source, 'g'), ' ')} */`;
}

/** Text as JSX children: quoted when it holds braces, angle brackets, ampersands or irregular whitespace. */
export function jsxText(text: string): string {
  return /[{}<>&]/.test(text) || IRREGULAR.test(text) ? `{${str(text)}}` : text;
}

/** The import path from one module to another, both relative to the same root, without extension. */
export function relative(from: string, to: string): string {
  const fromDir = from.split('/').slice(0, -1);
  const target = to.split('/');
  let common = 0;
  while (common < fromDir.length && common < target.length - 1 && fromDir[common] === target[common]) common += 1;
  const up = fromDir.length - common;
  const rest = target.slice(common).join('/');
  return up === 0 ? `./${rest}` : `${'../'.repeat(up)}${rest}`;
}

const compare = (a: string, b: string): number => {
  const x = a.toLowerCase();
  const y = b.toLowerCase();
  return x < y ? -1 : x > y ? 1 : a < b ? -1 : a > b ? 1 : 0;
};

/**
 * The imports of one module: packages first, then relative modules, then side-effect imports, each
 * group sorted by path; names sorted with values before types.
 */
export class Imports {
  private readonly named = new Map<string, Map<string, boolean>>();
  private readonly defaults = new Map<string, string>();
  private readonly effects = new Set<string>();

  /** Imports a value. */
  value(from: string, ...names: string[]): this {
    for (const name of names) this.add(from, name, false);
    return this;
  }

  /** Imports a type. */
  type(from: string, ...names: string[]): this {
    for (const name of names) this.add(from, name, true);
    return this;
  }

  /** Imports a module's default export. */
  default(from: string, name: string): this {
    this.defaults.set(from, name);
    return this;
  }

  /** Imports a module for its side effects. */
  effect(from: string): this {
    this.effects.add(from);
    return this;
  }

  /** Every name imported. */
  names(): Set<string> {
    const out = new Set<string>(this.defaults.values());
    for (const names of this.named.values()) for (const name of names.keys()) out.add(name);
    return out;
  }

  toString(): string {
    const lines = new Map<string, string>();
    for (const [from, name] of this.defaults) lines.set(from, `import ${name} from ${str(from)};`);
    for (const [from, names] of this.named) {
      const all = [...names.entries()];
      const values = all.filter(([, isType]) => !isType).map(([n]) => n).sort(compare);
      const types = all.filter(([, isType]) => isType).map(([n]) => n).sort(compare);
      const fallback = this.defaults.get(from);
      const line =
        values.length === 0 && fallback === undefined
          ? `import type { ${types.join(', ')} } from ${str(from)};`
          : `import ${fallback === undefined ? '' : `${fallback}, `}{ ${[...values, ...types.map((t) => `type ${t}`)].join(', ')} } from ${str(from)};`;
      lines.set(from, line);
    }
    const paths = [...lines.keys()];
    const packages = paths.filter((p) => !p.startsWith('.')).sort(compare);
    const local = paths.filter((p) => p.startsWith('.')).sort(compare);
    const groups = [packages.map((p) => lines.get(p)), local.map((p) => lines.get(p)), [...this.effects].sort().map((p) => `import ${str(p)};`)];
    return groups
      .filter((g) => g.length > 0)
      .map((g) => g.join('\n'))
      .join('\n\n');
  }

  private add(from: string, name: string, isType: boolean): void {
    let names = this.named.get(from);
    if (names === undefined) {
      names = new Map();
      this.named.set(from, names);
    }
    names.set(name, (names.get(name) ?? true) && isType);
  }
}
