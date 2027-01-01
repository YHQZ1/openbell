import type { Connect, Delay } from './serviceSource';

export function browserSocket(url: string): Connect {
  return (events) => {
    const socket = new WebSocket(url);
    socket.onmessage = (event: MessageEvent<unknown>) => {
      events.message(event.data);
    };
    socket.onclose = () => {
      events.closed();
    };
    return {
      send(text) {
        if (socket.readyState === WebSocket.OPEN) socket.send(text);
      },
      close() {
        socket.close();
      },
    };
  };
}

export const browserDelay: Delay = (ms, run) => {
  setTimeout(run, ms);
};
