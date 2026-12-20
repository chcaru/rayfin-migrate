const DECIMAL = /^(-?)([0-9]+)(?:\.([0-9]+))?(?:[eE]([+-]?[0-9]+))?$/;
const MAX_DIGITS = 38;
const CONSTRUCT = Symbol('ExactNumber');

function withoutFractionZeros(decimal: string): string {
  return decimal.includes('.') ? decimal.replace(/0+$/, '').replace(/\.$/, '') : decimal;
}

/**
 * A decimal value with its original scale, without a conversion to binary floating point.
 * The 38-digit precision limit counts canonical digits from the first nonzero digit, including any padding zeros.
 * Explicit `parseFloat` and `sort()` calls use string conversion and are the caller's choice.
 */
export class ExactNumber {
  readonly decimal: string;
  readonly scale: number;

  private constructor(decimal: string, scale: number, token: typeof CONSTRUCT) {
    if (token !== CONSTRUCT) throw new TypeError('ExactNumber: use parse or fromJSON');
    this.decimal = decimal;
    this.scale = scale;
    Object.freeze(this);
  }

  static parse(text: string): ExactNumber {
    const match = typeof text === 'string' ? DECIMAL.exec(text) : null;
    const integer = match?.[2];
    if (match === null || integer === undefined || match[0] !== text) {
      throw new RangeError('ExactNumber: invalid decimal');
    }
    const fraction = match[3] ?? '';
    const exponent = Number(match[4] ?? '0');
    const fractionalDigits = fraction.length - exponent;
    const scale = Math.max(0, fractionalDigits);
    if (scale > MAX_DIGITS) throw new RangeError('ExactNumber: scale exceeds 38');

    const digits = (integer + fraction).replace(/^0+/, '');
    const padding = Math.max(0, -fractionalDigits);
    if (digits.length !== 0 && digits.length + padding > MAX_DIGITS) {
      throw new RangeError('ExactNumber: precision exceeds 38');
    }
    const magnitude = (digits.length === 0 ? '0' : digits + '0'.repeat(padding)).padStart(scale + 1, '0');
    const decimal = scale === 0 ? magnitude : `${magnitude.slice(0, -scale)}.${magnitude.slice(-scale)}`;
    return new ExactNumber(match[1] === '-' && digits.length > 0 ? `-${decimal}` : decimal, scale, CONSTRUCT);
  }

  static fromJSON(v: { decimal: string; scale: number }): ExactNumber {
    if (v === null || typeof v !== 'object') throw new RangeError('ExactNumber: invalid JSON value');
    const { decimal, scale } = v;
    const value = ExactNumber.parse(decimal);
    if (value.decimal !== decimal || value.scale !== scale) throw new RangeError('ExactNumber: noncanonical JSON value');
    return value;
  }

  equals(other: ExactNumber): boolean {
    return withoutFractionZeros(this.decimal) === withoutFractionZeros(other.decimal);
  }

  toString(): string {
    return this.decimal;
  }

  toJSON(): { decimal: string; scale: number } {
    return { decimal: this.decimal, scale: this.scale };
  }

  [Symbol.toPrimitive](hint: string): string {
    if (hint === 'string') return this.decimal;
    throw new TypeError('ExactNumber: no arithmetic');
  }
}
