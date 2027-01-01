import { LOGO_PATHS, LOGO_STROKE, LOGO_VIEW_BOX } from '../view/logo';

export function Logo() {
  return (
    <svg
      width="26"
      height="26"
      viewBox={LOGO_VIEW_BOX}
      fill="none"
      stroke="currentColor"
      strokeWidth={LOGO_STROKE}
      aria-hidden="true"
    >
      {LOGO_PATHS.map((path) => (
        <path key={path} d={path} />
      ))}
    </svg>
  );
}
