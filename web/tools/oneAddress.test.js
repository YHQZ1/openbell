import { describe, expect, it, vi } from 'vitest';
import { oneAddress } from './oneAddress.ts';

function ask(host, url = '/market?a=1') {
  const response = { writeHead: vi.fn(), end: vi.fn() };
  const next = vi.fn();
  oneAddress({ headers: { host }, url }, response, next);
  return { response, next };
}

describe('the address of the pages', () => {
  it('sends localhost to the address logins work at', () => {
    const { response, next } = ask('localhost:5173');
    expect(response.writeHead).toHaveBeenCalledWith(307, {
      location: 'http://127.0.0.1:5173/market?a=1',
    });
    expect(response.end).toHaveBeenCalledOnce();
    expect(next).not.toHaveBeenCalled();
    expect(ask('localhost').response.writeHead).toHaveBeenCalledWith(307, {
      location: 'http://127.0.0.1/market?a=1',
    });
  });

  it.each(['127.0.0.1:5173', 'localhost.example:5173', undefined])('leaves %s alone', (host) => {
    const { response, next } = ask(host);
    expect(next).toHaveBeenCalledOnce();
    expect(response.writeHead).not.toHaveBeenCalled();
  });
});
