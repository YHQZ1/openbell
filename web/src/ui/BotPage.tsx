import { useEffect, useState } from 'react';
import type { Desk, NewKey } from '../account/desk';
import type { Me } from '../account/types';
import { errorText } from '../view/words';
import { Gate } from './Gate';

export const BOT_PORT = 7900;

export function BotPage({ desk }: { readonly desk: Desk }) {
  useEffect(() => {
    document.title = 'Openbell · your bot';
  }, []);
  return (
    <Gate desk={desk} what="your bot’s key">
      {(me) => <Keys desk={desk} me={me} />}
    </Gate>
  );
}

function Keys({ desk, me }: { readonly desk: Desk; readonly me: Me }) {
  const [made, setMade] = useState<NewKey>();
  const [asking, setAsking] = useState(false);
  const [working, setWorking] = useState(false);
  const [error, setError] = useState<string>();
  const on = me.key || made !== undefined;

  async function make() {
    setAsking(false);
    setWorking(true);
    setError(undefined);
    const answer = await desk.makeKey();
    setWorking(false);
    if ('failed' in answer) setError(errorText(answer.failed ?? 'broken'));
    else setMade(answer);
  }

  async function drop() {
    setWorking(true);
    setError(undefined);
    if (await desk.dropKey()) setMade(undefined);
    setWorking(false);
  }

  return (
    <div className="bot">
      <h1>Your bot</h1>
      <p className="muted">
        A program you wrote can trade on the exchange. It has its own account with $100,000 of play
        money, separate from yours.
      </p>
      <p role="status" className="state">
        {on ? 'A key is on.' : 'No key is on, so no bot can log in.'}
      </p>
      {made && (
        <section className="new-key" aria-label="Your new key">
          <p>
            <strong>Copy the key now.</strong> It is shown this once. The page does not keep it, and
            neither does Openbell, which only stores a fingerprint of it.
          </p>
          <dl>
            <div>
              <dt>Username</dt>
              <dd>{made.username}</dd>
            </div>
            <div>
              <dt>Key</dt>
              <dd className="key">{made.key}</dd>
            </div>
          </dl>
          <button
            type="button"
            onClick={() => {
              setMade(undefined);
            }}
          >
            I have copied it
          </button>
        </section>
      )}
      {asking ? (
        <div className="actions" role="group" aria-label="Make a new key?">
          <p>A bot using the old key is disconnected. Make a new key?</p>
          <button
            type="button"
            className="fill"
            onClick={() => {
              void make();
            }}
          >
            Yes, make a new key
          </button>
          <button
            type="button"
            onClick={() => {
              setAsking(false);
            }}
          >
            Keep the old one
          </button>
        </div>
      ) : (
        <div className="actions">
          <button
            type="button"
            className="fill"
            disabled={working}
            onClick={() => {
              if (on) setAsking(true);
              else void make();
            }}
          >
            {on ? 'Make a new key' : 'Make a key'}
          </button>
          {on && (
            <button
              type="button"
              disabled={working}
              onClick={() => {
                void drop();
              }}
            >
              Switch the key off
            </button>
          )}
        </div>
      )}
      {error !== undefined && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      <section>
        <h2>How a bot connects</h2>
        <ol>
          <li>
            Open a TCP connection to port <strong>{BOT_PORT}</strong> on the machine the exchange
            runs on.
          </li>
          <li>
            Log in with SoupBinTCP 3.00, the framing Nasdaq uses. The username is your bot’s account
            number
            {me.botAccount === undefined ? ', shown when you make a key' : ` (${me.botAccount})`},
            and the password is the key.
          </li>
          <li>
            Send orders as OUCH 5.0 messages. The exchange answers each one, and repeats its answers
            if you log in again and ask from an earlier message number.
          </li>
        </ol>
        <p className="muted">
          In the repository, <code>crates/client</code> does the logging in and{' '}
          <code>crates/protocol</code> writes and reads the messages. Switching the key off
          disconnects the bot, and its waiting orders stay until you cancel them or the day ends.
        </p>
      </section>
    </div>
  );
}
