import type { FieldValue } from '../records.js';

export const unsupportedRichText = 'unsupportedRichText';
export const unavailableRichText = 'Value unavailable';

type Block = 'div' | 'li' | 'ol' | 'ul';
type Element = Block | 'font' | 'strong' | 'em' | 'u';
interface Line {
  readonly block: Block | 'root';
  readonly start: number;
  text: string;
  content: boolean;
  previous?: Block | 'br';
}

const PADDING = /^[\t\n\r ]*$/;
const END_OF_LINE = '\r\n';
const REFERENCES = new Map([
  ['amp', '&'], ['AMP', '&'], ['lt', '<'], ['LT', '<'], ['gt', '>'], ['quot', '"'],
  ['apos', "'"], ['nbsp', ' '], ['copy', '©'], ['reg', '®'], ['euro', '€'], ['hellip', '…'],
]);
const LITERAL_REFERENCES = new Set(['NBSP', 'bex']);
const WITHOUT_SEMICOLON = new Set(['amp', 'lt', '#65']);

function block(tag: string): tag is Block {
  return tag === 'div' || tag === 'li' || tag === 'ol' || tag === 'ul';
}

function list(tag: string): boolean {
  return tag === 'ol' || tag === 'ul';
}

function fontAttributes(tail: string): boolean {
  const attribute = /[\t\n\r ]+(face|size|color)[\t\n\r ]*=[\t\n\r ]*(?:"[^"]*"|'[^']*'|[^\s"'`=<>]+)(?=[\t\n\r ]|$)/iy;
  const seen = new Set<string>();
  let at = 0;
  while (!PADDING.test(tail.slice(at))) {
    const match = attribute.exec(tail);
    if (!match) return false;
    const name = match[1]!.toLowerCase();
    if (seen.has(name)) return false;
    seen.add(name);
    at = attribute.lastIndex;
  }
  return true;
}

function decode(text: string): string | null {
  let unsupported = false;
  const decoded = text.replace(/\r\n|[\t\n\r\u00a0]/g, ' ').replace(
    /&(#[a-zA-Z\d]*|[a-zA-Z][a-zA-Z\d]*)(;?)/g,
    (reference: string, name: string, end: string, at: number, original: string) => {
      const next = original[at + reference.length];
      if (!end && (!WITHOUT_SEMICOLON.has(name) || (next !== undefined && !/\s/.test(next)))) {
        unsupported = true;
        return '';
      }
      if (name[0] !== '#') {
        if (LITERAL_REFERENCES.has(name)) return reference;
        const value = REFERENCES.get(name);
        if (value === undefined) unsupported = true;
        return value ?? reference;
      }
      if (!/^#(?:[xX][\da-fA-F]+|\d+)$/.test(name)) {
        unsupported = true;
        return '';
      }
      const hex = name[1]?.toLowerCase() === 'x';
      const code = Number.parseInt(name.slice(hex ? 2 : 1), hex ? 16 : 10);
      if (code === 9 || code === 160) return ' ';
      if (code === 10 || code === 13) return String.fromCharCode(code);
      if (code < 32 || code > 0x10ffff || (code >= 127 && code <= 159)
        || (code >= 0xd800 && code <= 0xdfff)) {
        unsupported = true;
        return '';
      }
      return String.fromCodePoint(code);
    },
  );
  return unsupported || /[\r\n]/.test(decoded.replaceAll(END_OF_LINE, '')) ? null : decoded;
}

/** Plain text from the measured Access text-box shapes, or null when the value cannot be shown. */
export function richTextPlain(value: FieldValue): string | null {
  if (value === null) return '';
  if (typeof value !== 'string') return null;
  const rows: string[] = [];
  const lines: Line[] = [{ block: 'root', start: 0, text: '', content: false }];
  const elements: Element[] = [];
  const tag = /<(\/?)([a-zA-Z]+)([^<>]*)>/y;

  function line(): Line {
    return lines[lines.length - 1]!;
  }
  function clear(current: Line): void {
    current.text = '';
    current.content = false;
  }
  function emit(current: Line): void {
    rows.push(current.block === 'li' ? current.text.replace(/ +$/, '') : current.text);
    clear(current);
  }
  function lineBreak(): boolean {
    const current = line();
    if (list(current.block)) return false;
    emit(current);
    current.previous = 'br';
    return true;
  }
  function close(tag: Block): void {
    const current = lines.pop()!;
    const previous = current.previous;
    if (current.content || (tag !== 'ul' && tag !== 'ol' && previous === undefined)) {
      emit(current);
    } else if (previous === 'br' || tag === 'div' || (tag === 'li' && previous && list(previous))) {
      if (previous === 'div' && rows.length > current.start) rows[rows.length - 1] += current.text;
      rows.push('');
    }
    line().previous = tag;
  }

  for (let at = 0; at < value.length;) {
    if (value[at] !== '<') {
      const next = value.indexOf('<', at);
      const raw = value.slice(at, next < 0 ? value.length : next);
      const text = decode(raw);
      if (text === null) return null;
      const padding = PADDING.test(raw);
      if (list(line().block) && !padding) return null;
      for (const [index, part] of text.split(END_OF_LINE).entries()) {
        if (index > 0 && !lineBreak()) return null;
        line().text += part;
        if (part && !padding) line().content = true;
      }
      at += raw.length;
      continue;
    }

    tag.lastIndex = at;
    const match = tag.exec(value);
    if (!match) return null;
    at = tag.lastIndex;
    const [, closing, name, tail] = match;
    const kind = name!.toLowerCase();
    if (kind === 'br') {
      if (closing || !/^[\t\n\r ]*\/?[\t\n\r ]*$/.test(tail!) || !lineBreak()) return null;
      continue;
    }
    if (!block(kind) && kind !== 'font' && kind !== 'strong' && kind !== 'em' && kind !== 'u') return null;
    if (closing) {
      if (!PADDING.test(tail!) || elements.pop() !== kind) return null;
      if (block(kind)) close(kind);
    } else {
      if (kind === 'font' ? !fontAttributes(tail!) : !PADDING.test(tail!)) return null;
      const current = line();
      if (block(kind)) {
        const parent = elements.at(-1);
        if ((parent !== undefined && !block(parent)) || (kind === 'li' && !list(current.block))
          || (list(current.block) && kind !== 'li' && !list(kind))) return null;
        if (current.content) emit(current); else clear(current);
        lines.push({ block: kind, start: rows.length, text: '', content: false });
      } else if (list(current.block)) return null;
      elements.push(kind);
    }
  }

  if (elements.length) return null;
  const root = line();
  if (root.content) emit(root);
  else if (root.previous === 'br') rows.push('');
  // A focused Access text box gives empty display lines one space, except for an empty value.
  return rows.length < 2 ? rows[0] ?? '' : rows.map((row) => row || ' ').join(END_OF_LINE);
}
