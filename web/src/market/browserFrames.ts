import type { FrameScheduler } from './simulatedSource';

export const browserFrames: FrameScheduler = (frame) => {
  let id = requestAnimationFrame(function run(now) {
    id = requestAnimationFrame(run);
    frame(now);
  });
  return () => {
    cancelAnimationFrame(id);
  };
};
