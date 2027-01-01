import type { Side } from '../market/types';

export type ExchangeStatus = 'away' | 'catching_up' | 'ready';
export type Whose = 'browser' | 'bot';
export type OrderType = 'now' | 'limit';

export interface Me {
  readonly username: string;
  readonly exchange: ExchangeStatus;
  readonly day: string | undefined;
  readonly browserAccount: number;
  readonly botAccount: number | undefined;
  readonly key: boolean;
}

export interface OrderInfo {
  readonly number: number;
  readonly symbol: string;
  readonly side: Side;
  readonly price: number;
  readonly shares: number;
  readonly open: number;
  readonly filled: number;
  readonly state: 'waiting' | 'done';
}

export interface Holding {
  readonly symbol: string;
  readonly shares: number;
  readonly setAside: number;
}

export interface PastTrade {
  readonly order: number;
  readonly symbol: string;
  readonly side: Side;
  readonly shares: number;
  readonly price: number;
  readonly time: number;
}

export interface Account {
  readonly account: number;
  readonly cash: number;
  readonly cashSetAside: number;
  readonly shares: readonly Holding[];
  readonly orders: readonly OrderInfo[];
  readonly trades: readonly PastTrade[];
}

export interface Portfolio {
  readonly exchange: ExchangeStatus;
  readonly day: string | undefined;
  readonly browser: Account | undefined;
  readonly bot: Account | undefined;
}

export type RejectReason =
  | 'market_closed'
  | 'invalid_quantity'
  | 'unknown_stock'
  | 'invalid_price'
  | 'not_enough_money_or_shares'
  | 'other';

export type CancelReason =
  'market_closed' | 'nothing_left_to_trade' | 'would_trade_with_yourself' | 'asked';

export interface Fill {
  readonly shares: number;
  readonly price: number;
}

interface OrderEventBase {
  readonly type: 'order';
  readonly account: Whose;
  readonly number: number;
  readonly click: string | undefined;
  readonly order: OrderInfo | undefined;
}

export type OrderEvent = OrderEventBase &
  (
    | { readonly what: 'accepted' | 'replaced' }
    | ({ readonly what: 'filled' } & Fill)
    | { readonly what: 'cancelled'; readonly shares: number; readonly reason: CancelReason }
    | { readonly what: 'rejected'; readonly reason: RejectReason }
  );

export type LiveMessage =
  | { readonly type: 'exchange'; readonly status: ExchangeStatus; readonly day: string | undefined }
  | OrderEvent
  | { readonly type: 'not_confirmed'; readonly click: string }
  | { readonly type: 'refresh' };

export interface OrderRequest {
  readonly symbol: string;
  readonly side: Side;
  readonly shares: number;
  readonly type: OrderType;
  readonly price?: number;
}

export interface OrderBody extends OrderRequest {
  readonly click: string;
  readonly day: string;
}
