import { useState } from 'react';
import { api, setToken } from '../api';

export function Login({ onLogin }: { onLogin: () => void }) {
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const { token } = await api.login(username, password);
      setToken(token);
      onLogin();
    } catch (err) {
      setError(
        navigator.onLine ? 'Wrong username or password.' : 'You need a connection to sign in.',
      );
      console.warn(err);
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="login" method="post" action="/api/auth/login" onSubmit={submit}>
      <h1>Memo</h1>
      <label htmlFor="username" className="visually-hidden">
        Username
      </label>
      <input
        id="username"
        name="username"
        type="text"
        placeholder="Username"
        autoCapitalize="off"
        autoCorrect="off"
        spellCheck={false}
        autoComplete="username"
        required
        value={username}
        onChange={(e) => setUsername(e.target.value)}
      />
      <label htmlFor="password" className="visually-hidden">
        Password
      </label>
      <input
        id="password"
        name="password"
        type="password"
        placeholder="Password"
        autoComplete="current-password"
        required
        value={password}
        onChange={(e) => setPassword(e.target.value)}
      />
      {error && <p className="error">{error}</p>}
      <button type="submit" className="primary" disabled={busy}>
        Sign in
      </button>
    </form>
  );
}
