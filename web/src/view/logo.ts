import { COLORS } from './colors';

export const LOGO_VIEW_BOX = '-4 -4 108 108';
export const LOGO_STROKE = 11;
export const LOGO_PATHS = [
  'M-0.5 50A41 41 0 0 1 81.5 50',
  'M18.5 50A22 22 0 0 1 62.5 50',
  'M18.5 50A41 41 0 0 0 100.5 50',
  'M37.5 50A22 22 0 0 0 81.5 50',
];

export function faviconUrl(): string {
  const paths = LOGO_PATHS.map((path) => `<path d="${path}"/>`).join('');
  const svg =
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="-18 -18 136 136">` +
    `<rect x="-18" y="-18" width="136" height="136" rx="30" fill="${COLORS.panel}"/>` +
    `<g fill="none" stroke="${COLORS.text}" stroke-width="${LOGO_STROKE}">${paths}</g></svg>`;
  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}
