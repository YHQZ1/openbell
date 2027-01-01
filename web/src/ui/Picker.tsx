import { useEffect, useRef, useState } from 'react';
import type { Instrument } from '../market/types';
import { matching, moveHighlight } from '../view/picker';

interface Props {
  readonly instruments: readonly Instrument[];
  readonly onChoose: (symbol: string) => void;
  readonly onClose: () => void;
}

export function Picker({ instruments, onChoose, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [query, setQuery] = useState('');
  const [highlight, setHighlight] = useState(0);
  const found = matching(instruments, query);
  const highlighted = found[highlight];

  useEffect(() => {
    if (!dialog.current?.open) dialog.current?.showModal();
  }, []);

  function choose(symbol: string) {
    onChoose(symbol);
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
        placeholder="Symbol or name"
        value={query}
        onChange={(event) => {
          setQuery(event.target.value);
          setHighlight(0);
        }}
        onKeyDown={(event) => {
          if (event.key === 'Enter') {
            event.preventDefault();
            if (highlighted) choose(highlighted.symbol);
          } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
            event.preventDefault();
            setHighlight(moveHighlight(highlight, event.key, found.length));
          }
        }}
      />
      <ul id="stocks" role="listbox" aria-label="Stocks">
        {found.map((instrument, index) => (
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
      {found.length === 0 && <p className="muted">No stock matches.</p>}
      <p className="muted hint">Invented companies. ↑ ↓ to move, Enter to open, Esc to close.</p>
    </dialog>
  );
}
