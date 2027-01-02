import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const PAGES = 'http://127.0.0.1:5173';

export function webConfig(own, exchange, addresses = {}) {
  if (!exchange.door) {
    throw new Error(
      'the exchange config has no "door". Add one, such as "door": {"username": "web", "password": "..."}',
    );
  }
  for (const name of ['door', 'feed']) {
    if (!own[name]?.address) throw new Error(`the web config needs "${name}.address"`);
  }
  const login = (name) => ({
    address: addresses[name] ?? own[name].address,
    username: exchange[name].username,
    password: exchange[name].password,
  });
  const watched = addresses.status === undefined ? {} : { status: addresses.status };
  return { ...own, ...watched, door: login('door'), feed: login('feed') };
}

export function warnings(own, pages = PAGES) {
  return own.origin === pages
    ? []
    : [`"origin" is ${own.origin}, but the pages are served at ${pages}, so logging in will fail`];
}

function read(path) {
  try {
    return JSON.parse(readFileSync(path, 'utf8'));
  } catch (error) {
    const why = error instanceof SyntaxError ? 'is not valid JSON' : 'cannot be read';
    throw new Error(`${path} ${why}`, { cause: error });
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [ownPath, exchangePath, door, feed, status] = process.argv.slice(2);
  try {
    const own = read(ownPath);
    const merged = webConfig(own, read(exchangePath), { door, feed, status });
    for (const warning of warnings(own)) console.error(`warning: ${warning}`);
    process.stdout.write(`${JSON.stringify(merged, null, 2)}\n`);
  } catch (error) {
    console.error(`cannot prepare the web service's config: ${error.message}`);
    process.exitCode = 1;
  }
}
