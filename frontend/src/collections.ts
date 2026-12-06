// Collections are the repo's folders, at any depth (`geography/capitals`).
// An entry is in the folder it sits in and in every folder above it.

/** Whether an entry in collection `c` is shown when filtering on `filter`
 * (empty string: every collection). */
export function isInCollection(c: string | null, filter: string): boolean {
  return !filter || (c !== null && (c === filter || c.startsWith(filter + '/')));
}

/** `a/b/c` → `a`, `a/b`, `a/b/c`. */
export function withAncestors(name: string): string[] {
  const parts = name.split('/');
  return parts.map((_, i) => parts.slice(0, i + 1).join('/'));
}

export function parentOf(name: string): string | null {
  const i = name.lastIndexOf('/');
  return i < 0 ? null : name.slice(0, i);
}

/** Orders folders as a tree: each one right before what's inside it. */
export function treeOrder(a: string, b: string): number {
  const pa = a.split('/');
  const pb = b.split('/');
  for (let i = 0; i < Math.min(pa.length, pb.length); i++) {
    const d = pa[i].localeCompare(pb[i]);
    if (d) return d;
  }
  return pa.length - pb.length;
}

/** How to show `name` in a list sorted with `treeOrder`: its last part,
 * indented under its parent, or the full path when the parent isn't listed. */
export function treeLabel(name: string, listed: Set<string>): { label: string; depth: number } {
  let parent = parentOf(name);
  if (parent === null || !listed.has(parent)) return { label: name, depth: 0 };
  let depth = 1;
  while ((parent = parentOf(parent)) !== null && listed.has(parent)) depth++;
  return { label: name.slice(name.lastIndexOf('/') + 1), depth };
}
