import { useCallback, useId, useRef, useState } from 'react';
import { fillsOf, unanswered } from '../account/clicks';
import type { Desk } from '../account/desk';
import { buyLimit, parsePrice, parseShares, sellLimit } from '../account/money';
import type { OrderType } from '../account/types';
import type { MarketSource, MarketState, Side } from '../market/types';
import { formatMoney, formatPrice, formatShares } from '../view/format';
import { MISSING } from '../view/status';
import { outcome } from '../view/words';
import { setText } from './dom';
import { LOGIN_PATH } from './Nav';
import { useDesk } from './useDesk';
import { useFrame, useMarket } from './useMarket';

const WAIT = {
  away: 'The exchange is away. You can trade when it is back.',
  catching_up: 'The service is catching up with the exchange. One moment.',
} as const;

interface Props {
  readonly desk: Desk;
  readonly source: MarketSource;
}

export function Ticket({ desk, source }: Props) {
  const session = useDesk(desk, (state) => state.session);

  return (
    <section className="ticket" aria-label="Buy and sell">
      {session.kind === 'in' && <Form desk={desk} source={source} />}
      {session.kind === 'loading' && <p className="muted">Loading…</p>}
      {session.kind === 'unreachable' && (
        <p className="muted" role="status">
          Trading is unavailable: the web service cannot be reached. Watching works as usual.
        </p>
      )}
      {session.kind === 'out' && <LoggedOut desk={desk} expired={session.expired} />}
    </section>
  );
}

function LoggedOut({ desk, expired }: { readonly desk: Desk; readonly expired: boolean }) {
  const last = useDesk(desk, (state) => state.clicks[0]);
  return (
    <>
      <p role="status">
        {expired ? 'Your login has expired. ' : ''}
        {expired && last ? `${outcome(last, []).text} ` : ''}Log in to buy and sell with play money.
      </p>
      <a className="button fill wide" href={LOGIN_PATH}>
        Log in with GitHub
      </a>
    </>
  );
}

function Form({ desk, source }: Props) {
  const [side, setSide] = useState<Side>('buy');
  const [type, setType] = useState<OrderType>('now');
  const [shares, setShares] = useState('');
  const [price, setPrice] = useState('');
  const [error, setError] = useState<string>();
  const symbol = useMarket(source, (state) => state.symbol);
  const exchange = useDesk(desk, (state) => state.exchange);
  const day = useDesk(desk, (state) => state.day);
  const busy = useDesk(desk, (state) => state.cooling || state.clicks.some(unanswered));
  const latest = useDesk(desk, (state) => state.clicks[0]);
  const portfolio = useDesk(desk, (state) => state.portfolio);
  const best = useRef<HTMLSpanElement>(null);
  const amount = useRef<HTMLSpanElement>(null);
  const errorId = useId();
  const count = parseShares(shares);
  const limit = parsePrice(price);
  const many = count.ok ? count.value : undefined;
  const named = type === 'limit' && limit.ok ? limit.value : undefined;

  const draw = useCallback(
    (state: MarketState) => {
      const other = side === 'buy' ? state.book.asks[0] : state.book.bids[0];
      setText(best.current, other ? formatPrice(other.price) : MISSING);
      const each =
        type === 'limit' ? named : other && (side === 'buy' ? buyLimit : sellLimit)(other.price);
      setText(
        amount.current,
        many === undefined || each === undefined ? MISSING : formatMoney(many * each),
      );
    },
    [side, type, many, named],
  );
  useFrame(source, draw);

  const ready = exchange === 'ready' && day !== undefined && symbol !== undefined;
  const verb = side === 'buy' ? 'Buy' : 'Sell';
  const label = [verb, many === undefined ? '' : formatShares(many), symbol ?? '']
    .filter(Boolean)
    .join(' ');

  function submit() {
    const problem = !count.ok ? count.why : type === 'limit' && !limit.ok ? limit.why : undefined;
    setError(problem);
    if (problem !== undefined || !count.ok || symbol === undefined) return;
    desk.place({
      symbol,
      side,
      shares: count.value,
      type,
      ...(named === undefined ? {} : { price: named }),
    });
  }

  function choice<T extends string>(name: string, value: T, current: T, set: (v: T) => void) {
    return (
      <label>
        <input
          type="radio"
          name={name}
          value={value}
          checked={current === value}
          onChange={() => {
            set(value);
            setError(undefined);
          }}
        />
        <span>{value.charAt(0).toUpperCase() + value.slice(1)}</span>
      </label>
    );
  }

  return (
    <form
      noValidate
      onSubmit={(event) => {
        event.preventDefault();
        submit();
      }}
      onKeyDown={(event) => {
        if (event.key === 'Enter' && event.repeat) event.preventDefault();
      }}
    >
      <fieldset className={`sides ${side}`}>
        <legend className="hidden">Buy or sell</legend>
        {choice('side', 'buy', side, setSide)}
        {choice('side', 'sell', side, setSide)}
      </fieldset>
      <fieldset className="types">
        <legend className="hidden">When to trade</legend>
        {choice('type', 'now', type, setType)}
        {choice('type', 'limit', type, setType)}
      </fieldset>
      <label className="field">
        Shares
        <input
          type="text"
          inputMode="numeric"
          autoComplete="off"
          value={shares}
          aria-invalid={error !== undefined && !count.ok}
          aria-describedby={error === undefined ? undefined : errorId}
          onChange={(event) => {
            setShares(event.target.value);
            setError(undefined);
          }}
        />
      </label>
      {type === 'limit' && (
        <label className="field">
          {side === 'buy' ? 'Highest price you pay' : 'Lowest price you take'}
          <input
            type="text"
            inputMode="decimal"
            autoComplete="off"
            value={price}
            aria-invalid={error !== undefined && !limit.ok}
            aria-describedby={error === undefined ? undefined : errorId}
            onChange={(event) => {
              setPrice(event.target.value);
              setError(undefined);
            }}
          />
        </label>
      )}
      {error !== undefined && (
        <p id={errorId} className="error" role="alert">
          {error}
        </p>
      )}
      <dl className="cost">
        <div>
          <dt>Best price</dt>
          <dd ref={best} />
        </div>
        <div>
          <dt>{side === 'buy' ? 'The most this can cost' : 'If all of it sells, at least'}</dt>
          <dd ref={amount} />
        </div>
      </dl>
      {type === 'now' && (
        <p className="muted small">
          Trades at once, up to 5% {side === 'buy' ? 'above' : 'below'} the best price when your
          order arrives. The rest is cancelled.
        </p>
      )}
      <button
        type="submit"
        className={`send ${side}`}
        disabled={!ready || busy}
        onClick={(event) => {
          if (event.detail > 1) event.preventDefault();
        }}
      >
        {label}
      </button>
      {exchange !== undefined && exchange !== 'ready' && <p className="muted">{WAIT[exchange]}</p>}
      <p className={`outcome ${latest ? outcome(latest, []).tone : ''}`} role="status">
        {latest ? outcome(latest, fillsOf(latest, portfolio)).text : ''}
      </p>
    </form>
  );
}
