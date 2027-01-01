export interface KeyPress {
  readonly key: string;
  readonly repeat: boolean;
  readonly modified: boolean;
}

export interface FocusedElement {
  readonly typing: boolean;
  readonly keyboardFocusedButton: boolean;
}

export type Shortcut = 'toggle-pause' | 'open-picker';

export function shortcut(press: KeyPress, focus: FocusedElement): Shortcut | undefined {
  if (press.modified || focus.typing) return undefined;
  if (press.key === '/') return 'open-picker';
  if (press.key === ' ' && !press.repeat && !focus.keyboardFocusedButton) return 'toggle-pause';
  return undefined;
}
