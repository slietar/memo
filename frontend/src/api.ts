// Typed client for the Memo backend (`/api`).

export type Kind = 'card' | 'note';

export interface Entry {
  id: string;
  path: string;
  kind: Kind;
  title: string;
  tags: string[];
  front_matter: Record<string, unknown>;
  body: string;
  prompt: string | null;
  response: string | null;
  updated_at: string;
  /** Folder the file is in (`geography/capitals`), or null at the repo root. */
  collection: string | null;
}

export interface CardState {
  due: string;
  last_review: string;
  stability: number;
  difficulty: number;
  reps: number;
  lapses: number;
}

/** Interval in days each rating would give. */
export interface Previews {
  again: number;
  hard: number;
  good: number;
  easy: number;
}

export interface QueueItem {
  entry: Entry;
  state: CardState | null;
  previews: Previews | null;
}

export interface Queue {
  generated_at: string;
  horizon: string;
  items: QueueItem[];
}

export type Rating = 1 | 2 | 3 | 4;

export interface ReviewIn {
  id: string;
  entry_id: string;
  rating: Rating;
  reviewed_at: string;
}

export interface ReviewSyncResult {
  applied: { id: string; entry_id: string; due?: string; stale?: boolean }[];
  duplicates: string[];
  rejected: { id: string; reason: string }[];
}

export interface Me {
  id: number;
  username: string;
  /** GitHub account used to sign in. */
  github_login: string | null;
  desired_retention: number;
  /** Backlog reminders: ping once this many cards are due. */
  notify_enabled: boolean;
  notify_threshold: number;
  /** Quiet hours, minutes after local midnight. Equal values: none. */
  quiet_start: number;
  quiet_end: number;
  /** IANA time zone, e.g. "Europe/Paris". */
  timezone: string;
}

export type MePatch = Partial<Omit<Me, 'id' | 'username' | 'github_login'>>;

export interface PushReport {
  sent: number;
  removed: number;
  failed: string[];
}

/** The content repo, on GitHub. */
export interface Repo {
  /** `owner/name` */
  full_name: string;
  /** Null for the repo's default branch. */
  branch: string | null;
  last_commit: string | null;
  last_synced_at: string | null;
  last_error: string | null;
  warnings: { path: string; reason: string }[];
}

/** A repo the user can pick, from their GitHub account. */
export interface GitHubRepo {
  full_name: string;
  private: boolean;
  default_branch: string;
  description: string | null;
  pushed_at: string | null;
}

export interface GitHubRepos {
  repos: GitHubRepo[];
  /** GitHub App only: where to choose which repos Memo can read. */
  install_url: string | null;
}

export interface SyncReport {
  commit: string;
  imported: number;
  removed: number;
  warnings: { path: string; reason: string }[];
}

export interface EntrySummary {
  id: string;
  path: string;
  kind: Kind;
  title: string;
  tags: string[];
  due: string | null;
  /** Folder the file is in (`geography/capitals`), or null at the repo root. */
  collection: string | null;
  /** False when the entry's collection is turned off. */
  enabled: boolean;
}

/** A folder of the repo, at any depth. */
export interface Collection {
  /** Folder path, e.g. `geography/capitals`. */
  name: string;
  /** Whether entries directly in this folder are reviewed. */
  enabled: boolean;
  /** Entries in this folder and every folder below it. */
  entries: number;
  /** Never-reviewed entries below here, in enabled folders only. */
  unseen: number;
  /** Due entries below here, in enabled folders only. */
  due_now: number;
}

export interface Stats {
  total: number;
  unseen: number;
  due_now: number;
  reviews_24h: number;
}

/** From `GET /stats/details`; rates are 0 to 1, null when nothing counted. */
export interface StatsDetails {
  days: number | null;
  target_retention: number;
  today: { reviews: number; new: number; due_tomorrow: number };
  streak: { current: number; best: number };
  period: {
    reviews: number;
    active_days: number;
    days: number;
    /** Again, Hard, Good, Easy. */
    ratings: [number, number, number, number];
  };
  retention: {
    rate: number | null;
    count: number;
    young: number | null;
    mature: number | null;
    predicted: number | null;
  };
  retention_by_month: { month: string; rate: number | null; count: number }[];
  /** Reviews per local day, oldest first, ending today. */
  activity: { date: string; count: number }[];
  /** Cards due each day from today on; today includes overdue cards. */
  forecast: number[];
  cards: {
    total: number;
    unseen: number;
    learning: number;
    young: number;
    mature: number;
    suspended: number;
  };
  by_collection: {
    name: string;
    cards: number;
    mature: number;
    retention: number | null;
    reviews: number;
  }[];
  hardest: {
    id: string;
    title: string;
    collection: string | null;
    lapses: number;
    recall: number | null;
  }[];
}

const TOKEN_KEY = 'memo.token';

export const getToken = () => localStorage.getItem(TOKEN_KEY);
export const setToken = (t: string | null) =>
  t ? localStorage.setItem(TOKEN_KEY, t) : localStorage.removeItem(TOKEN_KEY);

/** Why the last GitHub sign-in failed, as sent back by the server. */
export type AuthError =
  | 'not_allowed'
  | 'cancelled'
  | 'not_configured'
  | 'state_mismatch'
  | 'github_failed'
  | 'server_error'
  | 'invalid_request';

/**
 * After "Sign in with GitHub", the server redirects to `/#token=...` or
 * `/#auth_error=...`. Stores the token, removes the fragment from the URL and
 * history, and returns the error if there was one. Call once, at startup.
 */
export function takeAuthRedirect(): AuthError | null {
  const params = new URLSearchParams(location.hash.slice(1));
  const token = params.get('token');
  const error = params.get('auth_error') as AuthError | null;
  if (!token && !error) return null;
  history.replaceState(null, '', location.pathname + location.search);
  if (token) setToken(token);
  return error;
}

/** Starts the GitHub OAuth flow (a full-page navigation). */
export const GITHUB_SIGN_IN_URL = '/api/auth/github';

export class ApiError extends Error {
  status: number;
  /** `github_reauth`: the GitHub token is gone; signing in again fixes it. */
  code: string | null;
  constructor(status: number, message: string, code: string | null = null) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

/** Fired when the server rejects our token. */
export const UNAUTHORIZED_EVENT = 'memo:unauthorized';

async function request<T>(method: string, path: string, body?: unknown): Promise<T> {
  const headers: Record<string, string> = {};
  const token = getToken();
  if (token) headers.Authorization = `Bearer ${token}`;
  if (body !== undefined) headers['Content-Type'] = 'application/json';

  const res = await fetch(`/api${path}`, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (res.status === 401) {
    window.dispatchEvent(new Event(UNAUTHORIZED_EVENT));
  }
  if (!res.ok) {
    let message = res.statusText;
    let code: string | null = null;
    try {
      const body = await res.json();
      message = body.error ?? message;
      code = body.code ?? null;
    } catch {
      /* not JSON */
    }
    throw new ApiError(res.status, message, code);
  }
  return res.json() as Promise<T>;
}

export const api = {
  logout: () => request<unknown>('POST', '/auth/logout'),
  me: () => request<Me>('GET', '/me'),
  updateMe: (patch: MePatch) => request<unknown>('PATCH', '/me', patch),
  pushKey: () => request<{ public_key: string }>('GET', '/push/key'),
  pushSubscribe: (subscription: PushSubscriptionJSON) =>
    request<unknown>('POST', '/push/subscribe', subscription),
  pushUnsubscribe: (endpoint: string) =>
    request<unknown>('POST', '/push/unsubscribe', { endpoint }),
  pushTest: () => request<PushReport>('POST', '/push/test'),
  pushStatus: (endpoint: string | null) =>
    request<{ devices: number; this_device: boolean }>('POST', '/push/status', { endpoint }),
  repo: () => request<Repo | null>('GET', '/repo'),
  putRepo: (body: { full_name: string; branch: string | null }) =>
    request<Repo>('PUT', '/repo', body),
  githubRepos: () => request<GitHubRepos>('GET', '/github/repos'),
  syncRepo: () => request<SyncReport>('POST', '/repo/sync'),
  collections: () => request<{ collections: Collection[] }>('GET', '/collections'),
  setCollection: (name: string, enabled: boolean) =>
    request<Collection>('PUT', `/collections/${encodeURIComponent(name)}`, { enabled }),
  entries: (params: { tag?: string; q?: string; collection?: string } = {}) => {
    const qs = new URLSearchParams(
      Object.entries(params).filter(([, v]) => v) as [string, string][],
    );
    return request<{ entries: EntrySummary[] }>('GET', `/entries?${qs}`);
  },
  entry: (id: string) =>
    request<{ entry: Entry; state: CardState | null }>('GET', `/entries/${encodeURIComponent(id)}`),
  queue: (horizonHours = 24) =>
    request<Queue>('GET', `/review/queue?horizon_hours=${horizonHours}`),
  syncReviews: (reviews: ReviewIn[]) =>
    request<ReviewSyncResult>('POST', '/review/sync', { reviews }),
  stats: () => request<Stats>('GET', '/stats'),
  statsDetails: (params: { collection?: string; days?: number }) => {
    const qs = new URLSearchParams();
    if (params.collection) qs.set('collection', params.collection);
    if (params.days) qs.set('days', String(params.days));
    return request<StatsDetails>('GET', `/stats/details?${qs}`);
  },
};
