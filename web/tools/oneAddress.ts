import type { IncomingMessage, ServerResponse } from 'node:http';

export function oneAddress(
  request: Pick<IncomingMessage, 'headers' | 'url'>,
  response: Pick<ServerResponse, 'writeHead' | 'end'>,
  next: () => void,
): void {
  const [name, port] = (request.headers.host ?? '').split(':');
  if (name !== 'localhost') {
    next();
    return;
  }
  const host = port === undefined ? '127.0.0.1' : `127.0.0.1:${port}`;
  response.writeHead(307, { location: `http://${host}${request.url ?? '/'}` });
  response.end();
}
