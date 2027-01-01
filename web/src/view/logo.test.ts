import { describe, expect, it } from 'vitest';
import { COLORS } from './colors';
import { faviconUrl, LOGO_PATHS } from './logo';

describe('the tab icon', () => {
  it('draws the logo in the page colours on a dark square', () => {
    const svg = decodeURIComponent(faviconUrl().replace('data:image/svg+xml,', ''));
    for (const path of LOGO_PATHS) expect(svg).toContain(path);
    expect(svg).toContain(`fill="${COLORS.panel}"`);
    expect(svg).toContain(`stroke="${COLORS.text}"`);
  });
});
