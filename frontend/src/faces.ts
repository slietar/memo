import type { Entry } from './api';

/** Notes show their title up front; don't repeat it when revealing the body. */
function stripTitle(body: string, title: string) {
  const [first, ...rest] = body.split('\n');
  return first.trim() === `# ${title}` ? rest.join('\n').trim() : body;
}

/** What to show before and after revealing an entry. */
export function faces(entry: Entry) {
  const isCard = entry.kind === 'card';
  return {
    isCard,
    front: isCard ? (entry.prompt ?? '') : `# ${entry.title}`,
    back: isCard ? entry.response : stripTitle(entry.body, entry.title),
  };
}
