import type { Ladder, Level } from './types';

const LARGEST = 0xffff_ffff;

export function ladder(levels: readonly Level[]): Ladder {
  const packed = new Uint32Array(levels.length * 2);
  levels.forEach((level, index) => {
    packed[index * 2] = level.price;
    packed[index * 2 + 1] = Math.min(level.shares, LARGEST);
  });
  return packed;
}

export function levelsOf(packed: Ladder): Level[] {
  return Array.from({ length: packed.length / 2 }, (_, index) => ({
    price: packed[index * 2] ?? 0,
    shares: packed[index * 2 + 1] ?? 0,
  }));
}
