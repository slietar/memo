//! Collections are the folders of the content repo, at any depth.
//!
//! An entry belongs to the folder it is in (`geography/capitals`) and to
//! every folder above it. Any folder can be switched on or off: the nearest
//! folder with a setting decides, starting with the entry's own, and with no
//! setting at all it's on. Files at the repo root have no collection and are
//! always on.

use std::collections::HashMap;

/// SQL expression that is 1 when the entry aliased `e` is in an enabled
/// collection. Kept as a macro so it can go into `concat!`.
macro_rules! enabled_sql {
    () => {
        "(e.collection IS NULL OR COALESCE(
            (SELECT s.enabled FROM collection_settings s
             WHERE s.user_id = e.user_id
               AND (s.name = e.collection
                    OR substr(e.collection, 1, length(s.name) + 1) = s.name || '/')
             ORDER BY length(s.name) DESC LIMIT 1), 1))"
    };
}
pub(crate) use enabled_sql;

/// SQL condition that keeps entries aliased `e` in collection `?` or below
/// it, or every entry when `?` is NULL. Bind the name four times.
macro_rules! within_sql {
    () => {
        "(? IS NULL OR e.collection = ? OR substr(e.collection, 1, length(?) + 1) = ? || '/')"
    };
}
pub(crate) use within_sql;

/// The collection a file is in: its directory, or `None` at the repo root.
pub fn of_path(path: &str) -> Option<&str> {
    path.rsplit_once('/').map(|(dir, _)| dir)
}

/// `name` and every folder above it, outermost first:
/// `a/b/c` gives `a`, `a/b`, `a/b/c`.
pub fn with_ancestors(name: &str) -> impl Iterator<Item = &str> {
    name.match_indices('/')
        .map(move |(i, _)| &name[..i])
        .chain(std::iter::once(name))
}

/// Whether collection `name` is on, given the explicit settings: the
/// nearest folder with one decides, and with none it's on.
pub fn is_enabled(settings: &HashMap<String, bool>, name: &str) -> bool {
    with_ancestors(name)
        .filter_map(|n| settings.get(n))
        .last()
        .copied()
        .unwrap_or(true)
}

/// What `name` would get from the folders above it alone.
pub fn inherited(settings: &HashMap<String, bool>, name: &str) -> bool {
    match name.rsplit_once('/') {
        Some((parent, _)) => is_enabled(settings, parent),
        None => true,
    }
}

/// Orders folders as a tree: each one right before what's inside it.
pub fn tree_order(a: &str, b: &str) -> std::cmp::Ordering {
    a.split('/').cmp(b.split('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(pairs: &[(&str, bool)]) -> HashMap<String, bool> {
        pairs.iter().map(|(n, e)| (n.to_string(), *e)).collect()
    }

    #[test]
    fn collection_is_the_directory() {
        assert_eq!(of_path("geography/canberra.md"), Some("geography"));
        assert_eq!(of_path("rust/deep/nested.md"), Some("rust/deep"));
        assert_eq!(of_path("loose.md"), None);
    }

    #[test]
    fn ancestors_outermost_first() {
        assert_eq!(
            with_ancestors("a/b/c").collect::<Vec<_>>(),
            ["a", "a/b", "a/b/c"]
        );
        assert_eq!(with_ancestors("a").collect::<Vec<_>>(), ["a"]);
    }

    #[test]
    fn nearest_setting_wins() {
        let s = settings(&[("geo", false), ("geo/capitals", true)]);
        assert!(!is_enabled(&s, "geo"));
        assert!(!is_enabled(&s, "geo/rivers"));
        assert!(is_enabled(&s, "geo/capitals"));
        assert!(is_enabled(&s, "geo/capitals/europe"));
        assert!(is_enabled(&s, "rust"));
        assert!(!inherited(&s, "geo/capitals"));
        assert!(inherited(&s, "geo"));
    }

    #[test]
    fn tree_order_keeps_children_after_their_parent() {
        let mut names = vec!["geo-x", "geo/capitals", "geo", "api"];
        names.sort_by(|a, b| tree_order(a, b));
        assert_eq!(names, ["api", "geo", "geo/capitals", "geo-x"]);
    }
}
