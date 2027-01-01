import { useEffect, useState } from 'react';
import type { Desk } from '../account/desk';
import type { MarketSource } from '../market/types';
import { shortcut } from '../view/keys';
import { isStale } from '../view/status';
import { Charts } from './Charts';
import { Header } from './Header';
import { OrderBook } from './OrderBook';
import { Picker } from './Picker';
import { Ticket } from './Ticket';
import { Trades } from './Trades';
import { Transport } from './Transport';
import { useMarket } from './useMarket';

interface Props {
  readonly desk: Desk;
  readonly source: MarketSource;
}

export function Terminal({ desk, source }: Props) {
  const [picking, setPicking] = useState(false);
  const [dismissed, setDismissed] = useState(false);
  const nothingChosen = useMarket(
    source,
    (state) => state.symbol === undefined && state.instruments.length > 0,
  );

  const stale = useMarket(source, isStale);

  useEffect(() => {
    const titles = {
      simulated: 'simulated market',
      recorded: 'Nasdaq replay',
      live: 'live market',
    };
    document.title = `Openbell · ${titles[source.kind]}`;
  }, [source]);

  useEffect(() => {
    let focusedByPointer = false;
    const onPointerDown = () => {
      focusedByPointer = true;
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Tab') focusedByPointer = false;
      const target = event.target;
      const action = shortcut(
        {
          key: event.key,
          repeat: event.repeat,
          modified: event.ctrlKey || event.metaKey || event.altKey,
        },
        {
          typing: target instanceof HTMLInputElement,
          keyboardFocusedButton: target instanceof HTMLButtonElement && !focusedByPointer,
        },
      );
      if (!action || (action === 'toggle-pause' && source.day === undefined)) return;
      event.preventDefault();
      if (action === 'open-picker') setPicking(true);
      else source.setPaused(!source.read().paused);
    };
    window.addEventListener('pointerdown', onPointerDown);
    window.addEventListener('keydown', onKeyDown);
    return () => {
      window.removeEventListener('pointerdown', onPointerDown);
      window.removeEventListener('keydown', onKeyDown);
    };
  }, [source]);

  return (
    <div className="terminal">
      <Header
        source={source}
        onPick={() => {
          setPicking(true);
        }}
      />
      <main className={stale ? 'stale' : undefined}>
        <OrderBook source={source} />
        <Charts source={source} />
        <div className="aside">
          {source.kind === 'live' && <Ticket desk={desk} source={source} />}
          <Trades source={source} />
        </div>
      </main>
      <Transport source={source} />
      {(picking || (nothingChosen && !dismissed)) && (
        <Picker
          source={source}
          onClose={() => {
            setPicking(false);
            setDismissed(true);
          }}
        />
      )}
    </div>
  );
}
