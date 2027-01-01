import type { Account, Holding, OrderInfo, PastTrade, Portfolio, Whose } from '../account/types';

export interface Position extends Holding {
  readonly price: number | undefined;
  readonly worth: number | undefined;
}

export interface Summary {
  readonly positions: readonly Position[];
  readonly total: number | undefined;
}

export function summary(account: Account, prices: ReadonlyMap<string, number>): Summary {
  const positions = account.shares.map((holding) => {
    const price = prices.get(holding.symbol);
    return { ...holding, price, worth: price === undefined ? undefined : price * holding.shares };
  });
  const total = positions.reduce<number | undefined>(
    (sum, { worth }) => (sum === undefined || worth === undefined ? undefined : sum + worth),
    account.cash,
  );
  return { positions, total };
}

export const WHO: Record<Whose, string> = { browser: 'You', bot: 'Bot' };

const BOTH: readonly Whose[] = ['browser', 'bot'];

export function waitingOrders(portfolio: Portfolio): (OrderInfo & { readonly whose: Whose })[] {
  return BOTH.flatMap((whose) =>
    (portfolio[whose]?.orders ?? []).map((order) => ({ ...order, whose })),
  );
}

export function pastTrades(portfolio: Portfolio): (PastTrade & { readonly whose: Whose })[] {
  return BOTH.flatMap((whose) =>
    (portfolio[whose]?.trades ?? []).map((trade) => ({ ...trade, whose })),
  ).sort((a, b) => b.time - a.time);
}

export function symbolsHeld(portfolio: Portfolio | undefined): string[] {
  return BOTH.flatMap((whose) => portfolio?.[whose]?.shares.map((held) => held.symbol) ?? []);
}
