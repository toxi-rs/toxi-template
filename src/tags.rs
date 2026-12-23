//! The regular expressions every tag is recognised by, and nothing else.
//!
//! They live apart from the parser because the open and close forms of
//! each tag have to stay in step: `{% if %}` and `{%if%}` are one tag, so
//! `if_open_regex` and `if_regex` both tolerate the missing space.

use regex::Regex;
use std::sync::OnceLock;

pub(crate) fn variable_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\{\{\s*([a-zA-Z0-9_.]+)((?:\s*\|\s*[a-zA-Z0-9_]+)*)\s*\}\}")
            .expect("variable regex must compile")
    })
}

pub(crate) fn if_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*if\s+(.+?)\s*%\}").expect("if regex"))
}

pub(crate) fn elif_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*elif\s+(.+?)\s*%\}").expect("elif regex"))
}

pub(crate) fn for_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\{%\s*for\s+([a-zA-Z0-9_]+)\s+in\s+([a-zA-Z0-9_.]+)\s*%\}")
            .expect("for regex")
    })
}

pub(crate) fn block_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*block\s+([a-zA-Z0-9_]+)\s*%\}").expect("block regex"))
}

pub(crate) fn extends_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"\{%\s*extends\s+"([^"]+)"\s*%\}"#).expect("extends regex"))
}

pub(crate) fn if_open_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*if\s").expect("if open regex"))
}

pub(crate) fn endif_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*endif\s*%\}").expect("endif regex"))
}

pub(crate) fn for_open_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*for\s").expect("for open regex"))
}

pub(crate) fn endfor_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*endfor\s*%\}").expect("endfor regex"))
}

pub(crate) fn block_open_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*block\s").expect("block open regex"))
}

pub(crate) fn endblock_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*endblock\s*%\}").expect("endblock regex"))
}

pub(crate) fn else_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*else\s*%\}").expect("else regex"))
}

pub(crate) fn starts_with_tag(source: &str, re: &Regex) -> bool {
    re.find(source).is_some_and(|m| m.start() == 0)
}

pub(crate) fn include_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"\{%\s*include\s+(?:"([^"]+)"|([a-zA-Z0-9_.]+))\s*%\}"#).expect("include regex"))
}
