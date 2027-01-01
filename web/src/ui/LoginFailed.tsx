import { useEffect } from 'react';
import { errorText } from '../view/words';
import { LOGIN_PATH } from './Nav';

export function LoginFailed() {
  const why = new URLSearchParams(window.location.search).get('why');
  useEffect(() => {
    document.title = 'Openbell · not logged in';
  }, []);
  return (
    <div className="message">
      <h1>You are not logged in.</h1>
      <p role="status">{errorText(why ?? 'login_failed')}</p>
      <p className="muted">
        If you run Openbell yourself, the window running market.sh says what went wrong.
      </p>
      <a className="button fill" href={LOGIN_PATH}>
        Log in with GitHub
      </a>
    </div>
  );
}
