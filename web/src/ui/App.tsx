import { useEffect, useState } from 'react';
import type { MarketSource } from '../market/types';
import { shortcut } from '../view/keys';
import { Charts } from './Charts';
import { Header } from './Header';
import { OrderBook } from './OrderBook';
import { Picker } from './Picker';
import { Trades } from './Trades';
import { Transport } from './Transport';

export function App({ source }: { readonly source: MarketSource }) {
  const [picking, setPicking] = useState(false);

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
      if (!action) return;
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
      <main>
        <OrderBook source={source} />
        <Charts source={source} />
        <Trades source={source} />
      </main>
      <Transport source={source} />
      {picking && (
        <Picker
          instruments={source.instruments}
          onChoose={source.select}
          onClose={() => {
            setPicking(false);
          }}
        />
      )}
    </div>
  );
}
