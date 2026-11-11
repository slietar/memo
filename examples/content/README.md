# Example Memo content repo

Every `*.md` file with front matter and an `id` becomes an entry. Copy this
folder into its own Git repository and point Memo at it.

- `id` is required and must never change: review history is keyed by it, so
  you can rename or move files freely.
- `tags` is a list (or a comma-separated string).
- `type` is `card` or `note`. If you leave it out, a file with a `???` line or
  a `prompt` field is a card and anything else is a note.
- `suspended: true` keeps an entry out of reviews.
