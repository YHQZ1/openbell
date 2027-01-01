import { useEffect } from 'react';
import { Link } from './Link';

export function NotFound() {
  useEffect(() => {
    document.title = 'Openbell · no such page';
  }, []);
  return (
    <div className="message">
      <h1>There is no page here.</h1>
      <p className="muted">The address may be mistyped.</p>
      <Link to="/" className="button">
        Go to the front page
      </Link>
    </div>
  );
}
