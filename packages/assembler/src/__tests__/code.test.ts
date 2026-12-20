import { describe, expect, it } from 'vitest';

import { attr, doc, jsxText, str, templateText } from '../code.js';

describe('literals', () => {
  it('write whitespace that is invisible in source as an escape, and keep the text', () => {
    const text = 'a\u00a0b\u2009c\ufeff';
    expect(str(text)).toBe("'a\\u00a0b\\u2009c\\ufeff'");
    expect(templateText(text)).toBe('a\\u00a0b\\u2009c\\ufeff');
    expect(attr('label', text)).toBe(" label={'a\\u00a0b\\u2009c\\ufeff'}");
    expect(jsxText(text)).toBe("{'a\\u00a0b\\u2009c\\ufeff'}");
    expect(doc(text)).toBe('/** a b c  */');
    expect(eval(str(text))).toBe(text);
  });

  it('leave ordinary text as it is', () => {
    expect(attr('label', 'Æ x')).toBe(' label="Æ x"');
    expect(jsxText('Æ x')).toBe('Æ x');
  });
});
