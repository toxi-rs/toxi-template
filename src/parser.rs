use crate::Result;
use regex::Regex;
use std::sync::OnceLock;

// then branch, (condition, body) per elif, else branch
type IfBranches = (
    Vec<TemplateNode>,
    Vec<(String, Vec<TemplateNode>)>,
    Option<Vec<TemplateNode>>,
);

fn variable_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\{\{\s*([a-zA-Z0-9_.]+)((?:\s*\|\s*[a-zA-Z0-9_]+)*)\s*\}\}")
            .expect("variable regex must compile")
    })
}

fn if_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*if\s+(.+?)\s*%\}").expect("if regex"))
}

fn elif_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*elif\s+(.+?)\s*%\}").expect("elif regex"))
}

fn for_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\{%\s*for\s+([a-zA-Z0-9_]+)\s+in\s+([a-zA-Z0-9_.]+)\s*%\}")
            .expect("for regex")
    })
}

fn block_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*block\s+([a-zA-Z0-9_]+)\s*%\}").expect("block regex"))
}

fn extends_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"\{%\s*extends\s+"([^"]+)"\s*%\}"#).expect("extends regex"))
}

fn if_open_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*if\s").expect("if open regex"))
}

fn endif_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*endif\s*%\}").expect("endif regex"))
}

fn for_open_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*for\s").expect("for open regex"))
}

fn endfor_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*endfor\s*%\}").expect("endfor regex"))
}

fn block_open_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*block\s").expect("block open regex"))
}

fn endblock_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*endblock\s*%\}").expect("endblock regex"))
}

fn else_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{%\s*else\s*%\}").expect("else regex"))
}

/// The close tag matching an open tag already consumed, counting nested
/// opens on the way. `source` starts just after the open tag; the result is
/// the byte offset of the close tag and its length.
///
/// Taking the first close tag instead, which is what this used to do, ended
/// an outer block at an inner block's close and dropped everything between.
fn find_matching(source: &str, open: &Regex, close: &Regex) -> Option<(usize, usize)> {
    let mut depth = 1usize;
    let mut pos = 0usize;

    while pos <= source.len() {
        let rest = &source[pos..];
        let open_at = open.find(rest).map(|m| m.start());
        let close_at = close.find(rest).map(|m| (m.start(), m.end() - m.start()));

        match (open_at, close_at) {
            (Some(open_at), Some((close_at, _))) if open_at < close_at => {
                depth += 1;
                pos += open_at + 2;
            }
            (_, Some((close_at, len))) => {
                depth -= 1;
                if depth == 0 {
                    return Some((pos + close_at, len));
                }
                pos += close_at + len;
            }
            (Some(open_at), None) => {
                depth += 1;
                pos += open_at + 2;
            }
            (None, None) => return None,
        }
    }

    None
}

/// Where this `if` body's own `elif` and `else` are. A nested `if` is
/// stepped over, so its `else` does not get taken for this one's.
struct Branch {
    start: usize,
    end: usize,
    /// The condition for an `elif`; `None` marks the `else`.
    condition: Option<String>,
}

fn top_level_branches(body: &str) -> Vec<Branch> {
    let mut found = Vec::new();
    let mut depth = 0usize;
    let mut pos = 0usize;

    while pos < body.len() {
        let rest = &body[pos..];
        let next = [
            (if_open_regex().find(rest), 0u8),
            (endif_regex().find(rest), 1),
            (elif_regex().find(rest), 2),
            (else_regex().find(rest), 3),
        ]
        .into_iter()
        .filter_map(|(m, kind)| m.map(|m| (m.start(), m.end() - m.start(), kind)))
        .min_by_key(|(start, _, _)| *start);

        let Some((start, len, kind)) = next else {
            break;
        };
        let at = pos + start;

        match kind {
            0 => {
                depth += 1;
                pos = at + 2;
            }
            1 => {
                depth = depth.saturating_sub(1);
                pos = at + len;
            }
            2 | 3 if depth == 0 => {
                let condition = if kind == 2 {
                    elif_regex()
                        .captures(&body[at..])
                        .map(|cap| cap[1].to_string())
                } else {
                    None
                };
                found.push(Branch { start: at, end: at + len, condition });
                pos = at + len;
            }
            _ => pos = at + len,
        }
    }

    found
}

fn starts_with_tag(source: &str, re: &Regex) -> bool {
    re.find(source).is_some_and(|m| m.start() == 0)
}

fn include_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"\{%\s*include\s+(?:"([^"]+)"|([a-zA-Z0-9_.]+))\s*%\}"#).expect("include regex"))
}

/// Template AST nodes
#[derive(Debug, Clone, PartialEq)]
pub enum TemplateNode {
    Text(String),
    Variable { name: String, filters: Vec<String> },
    If {
        condition: String,
        then_branch: Vec<TemplateNode>,
        elif_branches: Vec<(String, Vec<TemplateNode>)>,
        else_branch: Option<Vec<TemplateNode>>,
    },
    For { item: String, iterable: String, body: Vec<TemplateNode> },
    Block { name: String, body: Vec<TemplateNode> },
    Extends(String),
    Include(String),
}

/// Template parser
pub struct Parser {
    source: String,
}

impl Parser {
    /// Create a new parser for the given template source string
    pub fn new(source: &str) -> Self {
        Self {
            source: source.to_string(),
        }
    }

    /// Parse the template source into a vector of AST nodes
    ///
    /// Returns `TemplateError::ParseError` on invalid syntax.
    pub fn parse(&self) -> Result<Vec<TemplateNode>> {
        let mut nodes = Vec::new();
        let mut pos = 0;
        let source = self.source.as_str();

        while pos < source.len() {
            // Try to parse template tags
            if let Some((node, new_pos)) = self.parse_tag(&source[pos..])? {
                nodes.push(node);
                pos += new_pos;
            } else if let Some((text, new_pos)) = self.parse_text(&source[pos..]) {
                nodes.push(TemplateNode::Text(text));
                pos += new_pos;
            } else {
                break;
            }
        }

        Ok(nodes)
    }

    fn parse_tag(&self, source: &str) -> Result<Option<(TemplateNode, usize)>> {
        // Variable: {{ variable | filter }}
        if source.starts_with("{{") {
            return self.parse_variable(source);
        }

        // Control structures: {% if %}, {% for %}, {% block %}, {% extends %}, {% include %}
        if source.starts_with("{%") {
            return self.parse_control(source);
        }

        Ok(None)
    }

    fn parse_variable(&self, source: &str) -> Result<Option<(TemplateNode, usize)>> {
        if let Some(cap) = variable_regex().captures(source) {
            let full_match = cap.get(0).unwrap();
            let var_name = cap.get(1).unwrap().as_str().to_string();
            let filter = cap
                .get(2)
                .map(|m| {
                    m.as_str()
                        .split('|')
                        .map(str::trim)
                        .filter(|part| !part.is_empty())
                        .map(ToOwned::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();

            let node = TemplateNode::Variable {
                name: var_name,
                filters: filter,
            };

            return Ok(Some((node, full_match.end())));
        }

        Ok(None)
    }

    fn parse_control(&self, source: &str) -> Result<Option<(TemplateNode, usize)>> {
        // Matching on "{% if " meant a tag written without the spaces was
        // not a tag at all, and came out in the page as text.
        if starts_with_tag(source, if_open_regex()) {
            return self.parse_if(source);
        }
        if starts_with_tag(source, for_open_regex()) {
            return self.parse_for(source);
        }
        if starts_with_tag(source, block_open_regex()) {
            return self.parse_block(source);
        }
        if starts_with_tag(source, extends_regex()) {
            return self.parse_extends(source);
        }
        if starts_with_tag(source, include_regex()) {
            return self.parse_include(source);
        }

        Ok(None)
    }

    fn parse_if(&self, source: &str) -> Result<Option<(TemplateNode, usize)>> {
        let Some(cap) = if_regex().captures(source) else {
            return Ok(None);
        };
        let whole = cap.get(0).expect("group 0 always matches");
        if whole.start() != 0 {
            return Ok(None);
        }
        let condition = cap.get(1).expect("if condition group").as_str().to_string();
        let start_pos = whole.end();

        let Some((endif_at, endif_len)) =
            find_matching(&source[start_pos..], if_open_regex(), endif_regex())
        else {
            return Ok(None);
        };

        let body_source = &source[start_pos..start_pos + endif_at];
        let (then_branch, elif_branches, else_branch) = self.parse_if_body(body_source)?;

        let node = TemplateNode::If {
            condition,
            then_branch,
            elif_branches,
            else_branch,
        };

        Ok(Some((node, start_pos + endif_at + endif_len)))
    }

    /// Parse the body of an if block, splitting into then/elif/else branches
    fn parse_if_body(&self, body: &str) -> Result<IfBranches> {
        let branches = top_level_branches(body);

        if branches.is_empty() {
            return Ok((Parser::new(body).parse()?, Vec::new(), None));
        }

        let then_branch = Parser::new(&body[..branches[0].start]).parse()?;
        let mut elif_branches = Vec::new();
        let mut else_branch = None;

        for (i, branch) in branches.iter().enumerate() {
            let next = branches.get(i + 1).map_or(body.len(), |b| b.start);
            let nodes = Parser::new(&body[branch.end..next]).parse()?;
            match &branch.condition {
                Some(condition) => elif_branches.push((condition.clone(), nodes)),
                None => else_branch = Some(nodes),
            }
        }

        Ok((then_branch, elif_branches, else_branch))
    }

    fn parse_for(&self, source: &str) -> Result<Option<(TemplateNode, usize)>> {
        let Some(cap) = for_regex().captures(source) else {
            return Ok(None);
        };
        let whole = cap.get(0).expect("group 0 always matches");
        if whole.start() != 0 {
            return Ok(None);
        }
        let item = cap.get(1).expect("loop variable").as_str().to_string();
        let iterable = cap.get(2).expect("iterable").as_str().to_string();
        let start_pos = whole.end();

        let Some((endfor_at, endfor_len)) =
            find_matching(&source[start_pos..], for_open_regex(), endfor_regex())
        else {
            return Ok(None);
        };

        let body = Parser::new(&source[start_pos..start_pos + endfor_at]).parse()?;

        Ok(Some((
            TemplateNode::For { item, iterable, body },
            start_pos + endfor_at + endfor_len,
        )))
    }

    fn parse_block(&self, source: &str) -> Result<Option<(TemplateNode, usize)>> {
        let Some(cap) = block_regex().captures(source) else {
            return Ok(None);
        };
        let whole = cap.get(0).expect("group 0 always matches");
        if whole.start() != 0 {
            return Ok(None);
        }
        let name = cap.get(1).expect("block name").as_str().to_string();
        let start_pos = whole.end();

        let Some((end_at, end_len)) =
            find_matching(&source[start_pos..], block_open_regex(), endblock_regex())
        else {
            return Ok(None);
        };

        let body = Parser::new(&source[start_pos..start_pos + end_at]).parse()?;

        Ok(Some((
            TemplateNode::Block { name, body },
            start_pos + end_at + end_len,
        )))
    }

    fn parse_extends(&self, source: &str) -> Result<Option<(TemplateNode, usize)>> {
        if let Some(cap) = extends_regex().captures(source) {
            let template = cap.get(1).unwrap().as_str().to_string();
            let len = cap.get(0).unwrap().len();
            
            return Ok(Some((TemplateNode::Extends(template), len)));
        }

        Ok(None)
    }

    fn parse_include(&self, source: &str) -> Result<Option<(TemplateNode, usize)>> {
        if let Some(cap) = include_regex().captures(source) {
            // Group 1 = quoted string literal, Group 2 = variable name
            let template = cap.get(1)
                .or_else(|| cap.get(2))
                .unwrap()
                .as_str()
                .to_string();
            let len = cap.get(0).unwrap().len();
            
            return Ok(Some((TemplateNode::Include(template), len)));
        }

        Ok(None)
    }

    fn parse_text(&self, source: &str) -> Option<(String, usize)> {
        // Find next template tag
        let pos_var = source.find("{{");
        let pos_tag = source.find("{%");

        let next_tag = match (pos_var, pos_tag) {
            (Some(v), Some(t)) => Some(std::cmp::min(v, t)),
            (Some(v), None) => Some(v),
            (None, Some(t)) => Some(t),
            (None, None) => None,
        };
        
        if let Some(pos) = next_tag {
            if pos > 0 {
                Some((source[..pos].to_string(), pos))
            } else {
                None
            }
        } else {
            // No more tags, rest is text
            Some((source.to_string(), source.len()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Parser, TemplateNode};

    #[test]
    fn parse_variable_with_multiple_filters() {
        let nodes = Parser::new("{{ user.name | trim | uppercase }}")
            .parse()
            .expect("parser should succeed");
        assert_eq!(
            nodes,
            vec![TemplateNode::Variable {
                name: "user.name".to_string(),
                filters: vec!["trim".to_string(), "uppercase".to_string()]
            }]
        );
    }
}
