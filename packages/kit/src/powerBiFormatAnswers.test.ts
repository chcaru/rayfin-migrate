import { expect, it } from 'vitest';

import answers from './__fixtures__/power-bi-format-answers.json' with { type: 'json' };
import { tableauFormat } from './format.js';

type Input = ['double' | 'fixed' | 'whole', string, string];

interface Answers {
  inputs: Input[];
  patterns: [string, boolean, [number, string][]][];
  precision: {
    inputs: Input[];
    patterns: string[];
    rows: [number, number, string, { kit: string; reason: string }?][];
  };
}

it('matches en-US Power BI FORMAT on synthetic inputs for the producer’s supported masks', () => {
  const { inputs, patterns } = answers as unknown as Answers;
  const supportedPatterns = patterns.filter(([, supported]) => supported);
  expect(supportedPatterns).toHaveLength(742);
  for (const [pattern, , rows] of supportedPatterns) {
    for (const [index, expected] of rows) {
      const input = inputs[index];
      if (input === undefined) throw new Error(`Unknown FORMAT input ${index}`);
      const [kind, id, value] = input;
      const actual = tableauFormat(pattern, { precision: kind }).format(kind === 'whole' ? BigInt(value) : Number(value));
      const key = `${JSON.stringify(pattern)} at ${kind} ${id} (${value})`;
      expect(actual, key).toBe(expected);
    }
  }
});

it('keeps the typed precision answers and checks the documented differences', () => {
  const { inputs, patterns, rows } = (answers as unknown as Answers).precision;
  expect(rows).toHaveLength(80);
  for (const [inputIndex, patternIndex, expected, difference] of rows) {
    const [kind, id, value] = inputs[inputIndex]!;
    const pattern = patterns[patternIndex]!;
    const actual = tableauFormat(pattern, { precision: kind }).format(kind === 'whole' ? BigInt(value) : Number(value));
    const key = `${JSON.stringify(pattern)} at ${kind} ${id} (${value})`;
    expect(actual, difference ? `${key}: ${difference.reason}` : key).toBe(difference?.kit ?? expected);
  }
});
