export class Ring<T> {
  private readonly items: T[] = [];
  private count = 0;

  constructor(private readonly capacity: number) {}

  get first(): number {
    return Math.max(0, this.count - this.capacity);
  }

  get end(): number {
    return this.count;
  }

  push(item: T): void {
    this.items[this.count % this.capacity] = item;
    this.count += 1;
  }

  at(index: number): T | undefined {
    if (index < this.first || index >= this.count) return undefined;
    return this.items[index % this.capacity];
  }
}
