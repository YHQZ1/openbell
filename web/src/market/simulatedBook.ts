import type { Random } from './random';
import { Ring } from './ring';
import {
  DEPTH,
  SAMPLE_MS,
  TICK,
  type Book,
  type Level,
  type Sample,
  type Side,
  type Trade,
} from './types';

const TICKS = 6000;
const CENTRE = TICKS / 2;
const EDGE = 400;
const ACTIVE = 48;
const WALL = 9000;
const HISTORY = 16_384;
const SWEEP = 3;
const TRADES = 60;

export class SimulatedBook {
  readonly samples = new Ring<Sample>(HISTORY);
  readonly trades: Trade[] = [];
  private readonly sizes = new Int32Array(TICKS);
  private readonly base: number;
  private bestBid = CENTRE - 1;
  private bestAsk = CENTRE + 1;
  private last: number;
  private mood = 0;
  private bought = 0;
  private sold = 0;
  private nextTradeId = 1;

  constructor(
    referencePrice: number,
    private readonly random: Random,
  ) {
    this.base = referencePrice - CENTRE * TICK;
    this.last = referencePrice;
    for (let distance = 0; distance < ACTIVE; distance += 1) {
      this.sizes[this.bestBid - distance] = this.lots(12);
      this.sizes[this.bestAsk + distance] = this.lots(12);
    }
  }

  get lastPrice(): number {
    return this.last;
  }

  step(time: number): void {
    this.drift();
    this.cancel();
    this.add();
    this.placeWall();
    this.take(time);
    this.tighten();
    if (time % SAMPLE_MS === 0) this.record(time);
  }

  book(levels: number): Book {
    return { bids: this.side(this.bestBid, -1, levels), asks: this.side(this.bestAsk, 1, levels) };
  }

  private priceAt(index: number): number {
    return this.base + index * TICK;
  }

  private sizeAt(index: number): number {
    return this.sizes[index] ?? 0;
  }

  private side(best: number, direction: 1 | -1, levels: number): Level[] {
    const found: Level[] = [];
    for (let index = best; found.length < levels; index += direction) {
      if (index < 0 || index >= TICKS) break;
      const shares = this.sizeAt(index);
      if (shares > 0) found.push({ price: this.priceAt(index), shares });
    }
    return found;
  }

  private lots(mean: number): number {
    return 100 * (1 + Math.floor(-Math.log(1 - this.random()) * mean));
  }

  private distance(mean: number): number {
    return Math.floor(-Math.log(1 - this.random()) * mean);
  }

  private drift(): void {
    const away = this.bestBid - CENTRE;
    this.mood = this.mood * 0.995 + (this.random() - 0.5) * 0.012 - away * 0.000004;
    this.mood = Math.max(-0.12, Math.min(0.12, this.mood));
  }

  private cancel(): void {
    for (let distance = 0; distance < ACTIVE; distance += 1) {
      this.cancelAt(this.bestBid - distance);
      this.cancelAt(this.bestAsk + distance);
    }
    this.findBest();
  }

  private cancelAt(index: number): void {
    const shares = this.sizeAt(index);
    if (shares === 0) return;
    const chance = shares >= WALL ? 0.004 : 0.05;
    if (this.random() >= chance) return;
    const removed = 100 * Math.ceil((shares * (0.2 + this.random() * 0.5)) / 100);
    this.sizes[index] = Math.max(0, shares - removed);
  }

  private add(): void {
    for (let order = 0; order < 5; order += 1) {
      const buying = this.random() < 0.5 + this.mood * 0.3;
      const distance = this.distance(7);
      const index = buying ? this.bestAsk - 1 - distance : this.bestBid + 1 + distance;
      this.rest(buying ? 'buy' : 'sell', index, this.lots(0.8));
    }
    for (let order = 0; order < 3; order += 1) {
      const distance = Math.floor(this.random() * ACTIVE);
      if (this.random() < 0.5) this.rest('buy', this.bestBid - distance, this.lots(1));
      else this.rest('sell', this.bestAsk + distance, this.lots(1));
    }
  }

  private placeWall(): void {
    if (this.random() >= 0.006) return;
    const buying = this.random() < 0.5;
    const distance = 5 + Math.floor(this.random() * 30);
    const near = buying ? this.bestBid - distance : this.bestAsk + distance;
    const round = Math.round(near / 5) * 5;
    if (this.sizeAt(round) < WALL) this.rest(buying ? 'buy' : 'sell', round, this.lots(60) + WALL);
  }

  private rest(side: Side, index: number, shares: number): void {
    this.sizes[index] = this.sizeAt(index) + shares;
    if (side === 'buy') this.bestBid = Math.max(this.bestBid, index);
    else this.bestAsk = Math.min(this.bestAsk, index);
  }

  private take(time: number): void {
    if (this.random() >= 0.45) return;
    const taker: Side = this.random() < 0.5 + this.mood ? 'buy' : 'sell';
    let wanted = this.random() < 0.02 ? this.lots(40) : this.lots(4);
    const start = taker === 'buy' ? this.bestAsk : this.bestBid;
    while (wanted > 0) {
      const index = taker === 'buy' ? this.bestAsk : this.bestBid;
      if (Math.abs(index - start) > SWEEP) break;
      const shares = Math.min(wanted, this.sizeAt(index));
      this.sizes[index] = this.sizeAt(index) - shares;
      wanted -= shares;
      this.fill(time, index, shares, taker);
      this.findBest();
    }
  }

  private fill(time: number, index: number, shares: number, taker: Side): void {
    this.last = this.priceAt(index);
    if (taker === 'buy') this.bought += shares;
    else this.sold += shares;
    this.trades.unshift({ id: this.nextTradeId, time, price: this.last, shares, taker });
    this.nextTradeId += 1;
    if (this.trades.length > TRADES) this.trades.pop();
  }

  private findBest(): void {
    while (this.bestBid > EDGE && this.sizeAt(this.bestBid) === 0) this.bestBid -= 1;
    while (this.bestAsk < TICKS - EDGE && this.sizeAt(this.bestAsk) === 0) this.bestAsk += 1;
    if (this.sizeAt(this.bestBid) === 0) this.sizes[this.bestBid] = this.lots(12);
    if (this.sizeAt(this.bestAsk) === 0) this.sizes[this.bestAsk] = this.lots(12);
  }

  private tighten(): void {
    if (this.bestAsk - this.bestBid <= 2 || this.random() >= 0.6) return;
    if (this.random() < 0.5 + this.mood) this.rest('buy', this.bestBid + 1, this.lots(2));
    else this.rest('sell', this.bestAsk - 1, this.lots(2));
  }

  private record(time: number): void {
    const bidShares = new Int32Array(DEPTH);
    const askShares = new Int32Array(DEPTH);
    for (let distance = 0; distance < DEPTH; distance += 1) {
      bidShares[distance] = this.sizeAt(this.bestBid - distance);
      askShares[distance] = this.sizeAt(this.bestAsk + distance);
    }
    this.samples.push({
      time,
      bid: this.priceAt(this.bestBid),
      ask: this.priceAt(this.bestAsk),
      last: this.last,
      bought: this.bought,
      sold: this.sold,
      bidShares,
      askShares,
    });
    this.bought = 0;
    this.sold = 0;
  }
}
