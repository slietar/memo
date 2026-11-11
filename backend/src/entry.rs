//! Parsing of Markdown entries with YAML front matter.
//!
//! ```markdown
//! ---
//! id: 2f6c1d0e-capital-of-australia   # required, stable forever
//! type: card                           # optional: card | note
//! tags: [geography, oceania]
//! ---
//! What is the capital of Australia?
//!
//! ???
//!
//! Canberra.
//! ```
//!
//! An entry is a *card* when it has `type: card`, a `prompt` field, or a line
//! containing only `???` that separates prompt from response. Anything else
//! is a *note*, reviewed by reading the whole rendered Markdown.

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Line that separates a card's prompt from its response.
pub const SEPARATOR: &str = "???";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Card,
    Note,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Card => "card",
            Kind::Note => "note",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ParsedEntry {
    pub id: String,
    pub kind: Kind,
    pub title: String,
    pub tags: Vec<String>,
    pub front_matter: Value,
    pub body: String,
    pub prompt: Option<String>,
    pub response: Option<String>,
    pub suspended: bool,
    pub content_hash: String,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ParseError {
    #[error("no front matter")]
    NoFrontMatter,
    #[error("front matter is not terminated by a `---` line")]
    UnterminatedFrontMatter,
    #[error("invalid YAML front matter: {0}")]
    Yaml(String),
    #[error("front matter has no `id`")]
    MissingId,
    #[error("unknown type `{0}` (expected `card` or `note`)")]
    UnknownType(String),
}

pub fn parse(path: &str, source: &str) -> Result<ParsedEntry, ParseError> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let (yaml, body) = split_front_matter(source)?;

    let yaml_value: serde_yaml::Value =
        serde_yaml::from_str(yaml).map_err(|e| ParseError::Yaml(e.to_string()))?;
    let fm: Value = match serde_json::to_value(&yaml_value) {
        Ok(Value::Object(map)) => Value::Object(map),
        Ok(Value::Null) => Value::Object(Default::default()),
        Ok(_) => return Err(ParseError::Yaml("front matter must be a mapping".into())),
        Err(e) => return Err(ParseError::Yaml(e.to_string())),
    };

    let id = match fm.get("id") {
        Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return Err(ParseError::MissingId),
    };

    let tags = match fm.get("tags") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|v| match v {
                Value::String(s) => Some(s.trim().to_string()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .filter(|s| !s.is_empty())
            .collect(),
        Some(Value::String(s)) => s
            .split(',')
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect(),
        _ => Vec::new(),
    };

    let str_field = |key: &str| fm.get(key).and_then(Value::as_str).map(str::to_string);
    let declared_type = str_field("type").map(|t| t.trim().to_lowercase());
    let fm_prompt = str_field("prompt");
    let fm_response = str_field("response");
    let separated = split_on_separator(body);

    let kind = match declared_type.as_deref() {
        Some("card") => Kind::Card,
        Some("note") => Kind::Note,
        Some(other) => return Err(ParseError::UnknownType(other.to_string())),
        None if fm_prompt.is_some() || separated.is_some() => Kind::Card,
        None => Kind::Note,
    };

    let (prompt, response) = match kind {
        Kind::Note => (None, None),
        Kind::Card => {
            if let Some(p) = fm_prompt {
                let r = fm_response.unwrap_or_else(|| body.trim().to_string());
                (Some(p), Some(r))
            } else if let Some((p, r)) = separated {
                (Some(p), Some(r))
            } else {
                // `type: card` without a split: the whole body is the prompt
                // and there is nothing to reveal.
                (Some(body.trim().to_string()), None)
            }
        }
    };

    let title = str_field("title")
        .or_else(|| first_heading(body))
        .or_else(|| prompt.as_deref().map(first_line))
        .unwrap_or_else(|| file_stem(path));

    let suspended = fm
        .get("suspended")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let mut hasher = Sha256::new();
    hasher.update(source.as_bytes());
    let content_hash = hex(&hasher.finalize());

    Ok(ParsedEntry {
        id,
        kind,
        title,
        tags,
        front_matter: fm,
        body: body.trim().to_string(),
        prompt,
        response,
        suspended,
        content_hash,
    })
}

fn split_front_matter(source: &str) -> Result<(&str, &str), ParseError> {
    let rest = source
        .strip_prefix("---\n")
        .or_else(|| source.strip_prefix("---\r\n"))
        .ok_or(ParseError::NoFrontMatter)?;
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        let trimmed = line.trim_end();
        if trimmed == "---" || trimmed == "..." {
            return Ok((&rest[..offset], &rest[offset + line.len()..]));
        }
        offset += line.len();
    }
    Err(ParseError::UnterminatedFrontMatter)
}

fn split_on_separator(body: &str) -> Option<(String, String)> {
    let mut offset = 0;
    let mut in_fence = false;
    for line in body.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
        }
        if !in_fence && trimmed == SEPARATOR {
            let prompt = body[..offset].trim().to_string();
            let response = body[offset + line.len()..].trim().to_string();
            return Some((prompt, response));
        }
        offset += line.len();
    }
    None
}

fn first_heading(body: &str) -> Option<String> {
    body.lines()
        .find_map(|l| l.strip_prefix("# "))
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty())
}

fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    let line = line.trim_start_matches('#').trim();
    // Titles are shown as plain text; drop inline emphasis and code marks.
    let line = line.replace("**", "").replace("__", "").replace('`', "");
    let line = line.as_str();
    if line.chars().count() > 80 {
        let cut: String = line.chars().take(77).collect();
        format!("{cut}…")
    } else {
        line.to_string()
    }
}

fn file_stem(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_suffix(".md").unwrap_or(name).to_string()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_with_separator() {
        let e = parse(
            "geo/canberra.md",
            "---\nid: canberra\ntags: [geo, oceania]\n---\nCapital of **Australia**?\n\n???\n\nCanberra.\n",
        )
        .unwrap();
        assert_eq!(e.id, "canberra");
        assert_eq!(e.kind, Kind::Card);
        assert_eq!(e.tags, vec!["geo", "oceania"]);
        assert_eq!(e.prompt.as_deref(), Some("Capital of **Australia**?"));
        assert_eq!(e.response.as_deref(), Some("Canberra."));
        assert_eq!(e.title, "Capital of Australia?");
    }

    #[test]
    fn card_from_front_matter() {
        let e = parse(
            "x.md",
            "---\nid: 42\ntype: card\nprompt: What is 6 x 7?\nresponse: \"42\"\n---\n",
        )
        .unwrap();
        assert_eq!(e.id, "42");
        assert_eq!(e.prompt.as_deref(), Some("What is 6 x 7?"));
        assert_eq!(e.response.as_deref(), Some("42"));
    }

    #[test]
    fn note_by_default() {
        let e = parse(
            "notes/rust-lifetimes.md",
            "---\nid: lifetimes\ntags: rust, types\n---\n# Lifetimes\n\nSome text.\n",
        )
        .unwrap();
        assert_eq!(e.kind, Kind::Note);
        assert_eq!(e.title, "Lifetimes");
        assert_eq!(e.tags, vec!["rust", "types"]);
        assert!(e.prompt.is_none());
    }

    #[test]
    fn separator_inside_code_fence_is_ignored() {
        let e = parse("a.md", "---\nid: a\n---\n```\n???\n```\n").unwrap();
        assert_eq!(e.kind, Kind::Note);
    }

    #[test]
    fn errors() {
        assert_eq!(
            parse("a.md", "# hi").unwrap_err(),
            ParseError::NoFrontMatter
        );
        assert_eq!(
            parse("a.md", "---\ntags: [a]\n---\nx").unwrap_err(),
            ParseError::MissingId
        );
        assert_eq!(
            parse("a.md", "---\nid: a\n").unwrap_err(),
            ParseError::UnterminatedFrontMatter
        );
        assert!(matches!(
            parse("a.md", "---\nid: a\ntype: quiz\n---\n").unwrap_err(),
            ParseError::UnknownType(_)
        ));
    }
}
