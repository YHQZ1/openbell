import { execFileSync, spawnSync } from 'node:child_process';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { warnings, webConfig } from './webConfig.js';

const script = join(import.meta.dirname, 'webConfig.js');

const own = {
  port: 7910,
  origin: 'http://127.0.0.1:5173',
  database: 'postgres://localhost:5432/openbell',
  github: { client_id: 'mine' },
  door: { address: '127.0.0.1:7902', username: 'old', password: 'stale' },
  feed: { address: '127.0.0.1:7901', username: 'old', password: '' },
};
const exchange = {
  feed: { username: 'feed', password: 'feedpass' },
  door: { username: 'web', password: 'doorpass' },
};

describe("the web service's config", () => {
  it('takes both logins from the exchange and leaves the rest alone', () => {
    expect(webConfig(own, exchange)).toEqual({
      ...own,
      door: { address: '127.0.0.1:7902', username: 'web', password: 'doorpass' },
      feed: { address: '127.0.0.1:7901', username: 'feed', password: 'feedpass' },
    });
  });

  it('takes the addresses it is given in place of its own', () => {
    const addresses = { door: '127.0.0.1:1,127.0.0.1:2', feed: '127.0.0.1:3' };
    const merged = webConfig(own, exchange, addresses);
    expect([merged.door.address, merged.feed.address]).toEqual([addresses.door, addresses.feed]);
  });

  it('watches the machines only when it is told where they are', () => {
    const status = '127.0.0.1:1,127.0.0.1:2,127.0.0.1:3';
    expect(webConfig(own, exchange, { status }).status).toBe(status);
    expect(webConfig(own, exchange)).not.toHaveProperty('status');
    expect(webConfig({ ...own, status }, exchange).status).toBe(status);
  });

  it('refuses an exchange with no door and a config with no address', () => {
    expect(() => webConfig(own, { feed: exchange.feed })).toThrow('no "door"');
    expect(() => webConfig({ ...own, feed: undefined }, exchange)).toThrow('feed.address');
  });

  it('warns when logging in could not work', () => {
    expect(warnings(own)).toEqual([]);
    expect(warnings({ ...own, origin: 'http://127.0.0.1:7910' })[0]).toContain('will fail');
  });

  it('prints the merged config, and names a broken file', () => {
    const folder = mkdtempSync(join(tmpdir(), 'openbell-web-config-'));
    const ownPath = join(folder, 'own.json');
    const exchangePath = join(folder, 'exchange.json');
    writeFileSync(ownPath, JSON.stringify(own));
    writeFileSync(exchangePath, JSON.stringify(exchange));
    const printed = execFileSync('node', [script, ownPath, exchangePath], { encoding: 'utf8' });
    expect(JSON.parse(printed).door.password).toBe('doorpass');
    const three = [script, ownPath, exchangePath, 'a:1', 'a:2', 'a:3'];
    expect(JSON.parse(execFileSync('node', three, { encoding: 'utf8' }))).toMatchObject({
      door: { address: 'a:1' },
      feed: { address: 'a:2' },
      status: 'a:3',
    });

    writeFileSync(ownPath, '{"github": "secret-value",');
    const failed = spawnSync('node', [script, ownPath, exchangePath], { encoding: 'utf8' });
    expect(failed.status).toBe(1);
    expect(failed.stderr).toContain('is not valid JSON');
    expect(failed.stderr).not.toContain('secret-value');
    expect(failed.stdout).toBe('');
  });
});
