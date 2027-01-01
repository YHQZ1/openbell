import { useEffect, useRef, useState } from 'react';
import type { MarketSource } from '../market/types';
import { matching, moveHighlight, searchText } from '../view/picker';
import { useMarket } from './useMarket';

const MOST_SHOWN = 50;
const HINTS = {
  simulated: 'Invented companies.',
  recorded: 'The recording has no company names.',
  live: 'Invented stocks, traded by bots.',
};

interface Props {
  readonly source: MarketSource;
  readonly onClose: () => void;
}

export function Picker({ source, onClose }: Props) {
  const instruments = useMarket(source, (state) => state.instruments);
  const dialog = useRef<HTMLDialogElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const [query, setQuery] = useState('');
  const [highlight, setHighlight] = useState(0);
  const { shown, total } = matching(instruments, query, MOST_SHOWN);
  const highlighted = shown[highlight];

  useEffect(() => {
    if (!dialog.current?.open) dialog.current?.showModal();
  }, []);

  useEffect(() => {
    list.current?.children[highlight]?.scrollIntoView({ block: 'nearest' });
  }, [highlight]);

  function choose(symbol: string) {
    source.select(symbol);
    dialog.current?.close();
  }

  return (
    <dialog ref={dialog} className="picker" onClose={onClose} aria-label="Pick a stock">
      <input
        role="combobox"
        aria-label="Search stocks"
        aria-expanded="true"
        aria-controls="stocks"
        aria-activedescendant={highlighted ? `stock-${highlighted.symbol}` : undefined}
        autoComplete="off"
        spellCheck={false}
        placeholder={source.kind === 'simulated' ? 'Symbol or name' : 'Symbol'}
        value={query}
        onChange={(event) => {
          setQuery(searchText(event.target.value));
          setHighlight(0);
        }}
        onKeyDown={(event) => {
          if (event.key === 'Enter') {
            event.preventDefault();
            if (highlighted) choose(highlighted.symbol);
          } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
            event.preventDefault();
            setHighlight(moveHighlight(highlight, event.key, shown.length));
          }
        }}
      />
      <ul ref={list} id="stocks" role="listbox" aria-label="Stocks">
        {shown.map((instrument, index) => (
          <li
            key={instrument.symbol}
            id={`stock-${instrument.symbol}`}
            role="option"
            aria-selected={index === highlight}
            onPointerMove={() => {
              setHighlight(index);
            }}
            onClick={() => {
              choose(instrument.symbol);
            }}
          >
            <strong>{instrument.symbol}</strong>
            <span>{instrument.name}</span>
          </li>
        ))}
      </ul>
      {total === 0 && <p className="muted">No stock matches.</p>}
      {total > shown.length && (
        <p className="muted">
          {(total - shown.length).toLocaleString('en-US')} more. Type to narrow the list.
        </p>
      )}
      <p className="muted hint">{HINTS[source.kind]} ↑ ↓ to move, Enter to open, Esc to close.</p>
    </dialog>
  );
}
