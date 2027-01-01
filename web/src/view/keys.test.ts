import { describe, expect, it } from 'vitest';
import { shortcut } from './keys';

const press = (key: string, extra = {}) => ({ key, repeat: false, modified: false, ...extra });
const page = { typing: false, keyboardFocusedButton: false };

describe('shortcuts', () => {
  it('opens the picker with slash and pauses with space', () => {
    expect(shortcut(press('/'), page)).toBe('open-picker');
    expect(shortcut(press(' '), page)).toBe('toggle-pause');
  });

  it('leaves space to a button reached by keyboard', () => {
    const focus = { typing: false, keyboardFocusedButton: true };
    expect(shortcut(press(' '), focus)).toBeUndefined();
    expect(shortcut(press('/'), focus)).toBe('open-picker');
  });

  it('stays out of the way while typing, with modifiers and on held keys', () => {
    expect(shortcut(press('/'), { ...page, typing: true })).toBeUndefined();
    expect(shortcut(press('/', { modified: true }), page)).toBeUndefined();
    expect(shortcut(press(' ', { repeat: true }), page)).toBeUndefined();
  });
});
