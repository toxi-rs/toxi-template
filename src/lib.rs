//! # Toxi Template
//!
//! Server-side HTML templates for Toxi apps, with Jinja-style tags,
//! layouts and partials, plus a static file handler.
//!
//! `{{ }}` prints a value and `{% %}` is logic. Printed values are HTML
//! escaped unless you add `| safe`.
//!
//! ```rust
//! use toxi_template::{Context, Template};
//!
//! let tmpl = Template::new("Hello {{ name }}!").unwrap();
//! let mut ctx = Context::new();
//! ctx.set("name", "World");
//! assert_eq!(tmpl.render(&ctx).unwrap(), "Hello World!");
//! ```
//!
//! For a folder of templates, and for `{% extends %}` and
//! `{% include %}`, use [`TemplateContext`] (put it in router state) or
//! [`TemplateEngine`]. `TemplateContext` loads the folder on the first
//! render and reuses it after that.
//!
//! ```rust,no_run
//! use toxi_template::{Context, TemplateContext};
//!
//! let templates = TemplateContext::new("templates");
//! let mut ctx = Context::new();
//! ctx.set("name", "World");
//! let html = templates.render("index.html", &ctx).unwrap();
//! # let _ = html;
//! ```
//!
//! Edited files are picked up when you call [`TemplateContext::reload`].
//!
//! See the [README](https://github.com/toxi-rs/toxi-template/blob/main/README.md)
//! for examples, `docs/syntax.md` for the full syntax, and
//! `docs/static-files.md` for [`StaticFiles`].

use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::fs;
use std::sync::{Arc, RwLock};

/// Template parser (compiles template files into AST).
pub mod parser;

mod tags;

/// Template renderer (evaluates AST with context data).
pub mod renderer;

/// Built-in template filters (`upper`, `lower`, `capitalize`, `trim`,
/// `length`, `reverse`, `truncate`, `slugify`, `title`, `default`).
pub mod filters;

/// Static file serving utilities.
pub mod static_files;

pub use parser::{Parser, TemplateNode};
pub use renderer::Renderer;
pub use filters::Filters;
pub use static_files::{StaticFiles, serve_static, static_handler};
use toxi_core::types::ToxiResponse;

/// The variables a template is rendered against.
///
/// Values are stored as JSON, so anything `Serialize` goes in. A name is
/// looked up by splitting on dots and walking down objects, which is how
/// `{{ user.email }}` works. Arrays cannot be indexed.
///
/// ```rust
/// use toxi_template::Context;
///
/// let mut ctx = Context::new();
/// ctx.set("user", serde_json::json!({ "email": "a@example.invalid" }));
/// assert_eq!(
///     ctx.get("user.email").and_then(|v| v.as_str()),
///     Some("a@example.invalid")
/// );
/// ```
#[derive(Debug, Clone)]
pub struct Context {
    data: HashMap<String, Value>,
}

impl Context {
    /// Create an empty template context
    pub fn new() -> Self {
        Self {
            data: HashMap::new(),
        }
    }

    /// Insert a value into the template context by key
    ///
    /// Supports any type that implements `serde::Serialize`.
    /// Values can be accessed in templates with `{{ key }}`.
    pub fn set<T: serde::Serialize>(&mut self, key: impl Into<String>, value: T) {
        if let Ok(json_value) = serde_json::to_value(value) {
            self.data.insert(key.into(), json_value);
        }
    }

    /// Look up a value by dotted key path
    ///
    /// Supports nested access: `"user.name"` returns the `name` field inside `user`.
    pub fn get(&self, key: &str) -> Option<&Value> {
        // Support dotted notation: user.name
        let parts: Vec<&str> = key.split('.').collect();
        let mut current = self.data.get(parts[0])?;

        for part in &parts[1..] {
            current = current.get(part)?;
        }

        Some(current)
    }

    /// Build a context from a `serde_json::Value` object
    ///
    /// Each top-level key in the JSON object becomes a context variable.
    pub fn from_json(json: Value) -> Self {
        let mut context = Self::new();
        if let Value::Object(map) = json {
            for (key, value) in map {
                context.data.insert(key, value);
            }
        }
        context
    }
}

impl Default for Context {
    fn default() -> Self {
        Self::new()
    }
}

/// Read-only template configuration, safe to share as `State<TemplateContext>`.
 ///
 /// Holds the template directory path with a cached compiled engine. The
 /// directory is parsed once on first render rather than on every request,
 /// since directory traversal with re-parsing dominated render cost. Call
 /// `reload()` to pick up template changes from disk without restarting.
 ///
 /// # Example
 ///
 /// ```rust,no_run
 /// use toxi_template::{Context, TemplateContext};
 ///
 /// let templates = TemplateContext::new("templates");
 /// let ctx = Context::new();
 /// let html = templates.render("index.html", &ctx).unwrap();
 /// # let _ = html;
 /// ```
#[derive(Clone)]
pub struct TemplateContext {
    directory: PathBuf,
    engine: Arc<RwLock<Option<TemplateEngine>>>,
}

impl std::fmt::Debug for TemplateContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let loaded = self.engine.read().map(|e| e.is_some()).unwrap_or(false);
        f.debug_struct("TemplateContext")
            .field("directory", &self.directory)
            .field("loaded", &loaded)
            .finish()
    }
}

impl TemplateContext {
    /// Create a new template context pointing at the given directory.
    ///
    /// Loading is deferred to the first `render` call so that construction
    /// performs no I/O and cannot fail.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            directory: dir.into(),
            engine: Arc::new(RwLock::new(None)),
        }
    }

    /// Reload templates from disk, replacing the cached engine.
    ///
    /// Renders that are in flight complete against the previous engine,
    /// since the swap holds the write lock only for the replacement.
    pub fn reload(&self) -> Result<usize> {
        let mut engine = TemplateEngine::new();
        let count = engine.load_dir(&self.directory).map_err(|e| {
            TemplateError::RenderError(format!(
                "failed to load templates from {:?}: {e}",
                self.directory
            ))
        })?;
        *self.engine.write().unwrap_or_else(|e| e.into_inner()) = Some(engine);
        Ok(count)
    }

    /// Render a template by name.
    ///
    /// The directory is loaded once and the compiled engine is reused for
    /// subsequent renders. Load errors surface on the first render that
    /// triggers loading; later renders fail only when rendering itself
    /// fails, which keeps the core server runtime decoupled from repeated
    /// filesystem access.
    pub fn render(&self, template: &str, context: &Context) -> Result<String> {
        // Fast path: serve from the cached engine under a read lock.
        if let Some(engine) = self.engine.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
            return engine.render(template, context);
        }
        // Slow path: first render loads the directory under a write lock.
        // A second checked read covers races between concurrent first renders.
        {
            let mut guard = self.engine.write().unwrap_or_else(|e| e.into_inner());
            if guard.is_none() {
                let mut engine = TemplateEngine::new();
                engine.load_dir(&self.directory).map_err(|e| {
                    TemplateError::RenderError(format!(
                        "failed to load templates from {:?}: {e}",
                        self.directory
                    ))
                })?;
                *guard = Some(engine);
            }
        }
        self.engine
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .expect("engine loaded above")
            .render(template, context)
    }
}

/// Template engine that compiles, stores, and renders templates
///
/// Manages a collection of named `Template` values and registered filter functions.
/// Use `load_dir()` to batch-load templates from disk, or `add_template()` for
/// programmatic registration.
pub struct TemplateEngine {
    templates: HashMap<String, Template>,
    filters: Filters,
}

impl TemplateEngine {
    /// Create an empty template engine with default built-in filters
    pub fn new() -> Self {
        Self {
            templates: HashMap::new(),
            filters: Filters::new(),
        }
    }

    /// Register a template by name from its source string
    ///
    /// The template is parsed immediately; a parse error is returned if the
    /// source contains invalid template syntax.
    pub fn add_template(&mut self, name: impl Into<String>, source: impl Into<String>) -> Result<()> {
        let template = Template::new(source)?;
        self.templates.insert(name.into(), template);
        Ok(())
    }

    /// Look up a compiled template by name.
    ///
    /// `load_dir` keys templates on their path under the directory, which
    /// includes the extension, so `dashboard` also finds `dashboard.html`.
    pub fn get_template(&self, name: &str) -> Option<&Template> {
        if let Some(found) = self.templates.get(name) {
            return Some(found);
        }
        if name.contains('.') {
            return None;
        }
        self.templates
            .get(&format!("{name}.html"))
            .or_else(|| self.templates.get(&format!("{name}.htm")))
    }

    /// The names a render can ask for, for an error message worth reading.
    fn loaded_names(&self) -> String {
        let mut names: Vec<&str> = self.templates.keys().map(String::as_str).collect();
        names.sort_unstable();
        if names.is_empty() {
            return "none loaded".to_string();
        }
        if names.len() > 12 {
            let shown = names[..12].join(", ");
            return format!("{shown}, and {} more", names.len() - 12);
        }
        names.join(", ")
    }

    /// Register a custom template filter.
    ///
    /// The filter function receives the string value of the variable and returns a new string.
    /// Once registered, the filter can be used in templates with `{{ var | filter_name }}`.
    ///
    /// # Example
    ///
    /// ```rust
    /// use toxi_template::{Context, TemplateEngine};
    ///
    /// let mut engine = TemplateEngine::new();
    /// engine.register_filter("shout", |s: &str| s.to_uppercase() + "!!!");
    /// engine.add_template("t", "{{ greeting | shout }}").unwrap();
    ///
    /// let mut ctx = Context::new();
    /// ctx.set("greeting", "hello");
    /// assert_eq!(engine.render("t", &ctx).unwrap(), "HELLO!!!");
    /// ```
    pub fn register_filter(&mut self, name: impl Into<String>, filter: fn(&str) -> String) {
        self.filters.register(name.into(), filter);
    }

    /// Render a named template with the given context and return the output string
    pub fn render(&self, name: &str, context: &Context) -> Result<String> {
        let template = self.get_template(name).ok_or_else(|| {
            TemplateError::RenderError(format!(
                "Template not found: {name}. Loaded: {}",
                self.loaded_names()
            ))
        })?;
        
        let mut renderer = Renderer::new(context, Some(self));
        renderer.render(template)
    }
    
    /// Render a template as an HTML response
    pub fn render_response(&self, name: &str, context: &Context) -> Result<ToxiResponse> {
        let html = self.render(name, context)?;
        Ok(ToxiResponse::html(html))
    }
    
    /// Load all templates from a directory (recursive)
    pub fn load_dir(&mut self, dir: impl AsRef<Path>) -> Result<usize> {
        let dir = dir.as_ref();
        let mut count = 0;
        
        if !dir.is_dir() {
            return Err(TemplateError::RenderError(format!("Not a directory: {:?}", dir)));
        }
        
        self.load_dir_recursive(dir, dir, &mut count)?;
        Ok(count)
    }
    
    fn load_dir_recursive(&mut self, base_dir: &Path, current_dir: &Path, count: &mut usize) -> Result<()> {
        for entry in fs::read_dir(current_dir)
            .map_err(|e| TemplateError::RenderError(format!("Failed to read directory: {}", e)))? 
        {
            let entry = entry.map_err(|e| TemplateError::RenderError(e.to_string()))?;
            let path = entry.path();
            
            if path.is_dir() {
                // Recursively load templates from subdirectories
                self.load_dir_recursive(base_dir, &path, count)?;
            } else if path.is_file() {
                if let Some(ext) = path.extension() {
                    if ext == "html" || ext == "htm" {
                        let content = fs::read_to_string(&path)
                            .map_err(|e| TemplateError::RenderError(format!("Failed to read file: {}", e)))?;
                        
                        // Get relative path from base_dir to preserve directory structure
                        let relative_path = path.strip_prefix(base_dir)
                            .map_err(|e| TemplateError::RenderError(e.to_string()))?;
                        
                        let name = relative_path.to_str()
                            .ok_or_else(|| TemplateError::RenderError("Invalid filename".to_string()))?;
                        
                        self.add_template(name, content)?;
                        *count += 1;
                    }
                }
            }
        }
        
        Ok(())
    }
}

impl Default for TemplateEngine {
    fn default() -> Self {
        Self::new()
    }
}

/// Template
#[derive(Debug, Clone)]
pub struct Template {
    _source: String,
    parsed: Vec<TemplateNode>,
}

impl Template {
    /// Parse source text into a compiled template
    ///
    /// Returns `Err` if the template contains invalid syntax.
    pub fn new(source: impl Into<String>) -> Result<Self> {
        let source = source.into();
        let parser = Parser::new(&source);
        let parsed = parser.parse()?;

        Ok(Self { _source: source, parsed })
    }

    /// Render this template with the given context (standalone, no engine needed)
    pub fn render(&self, context: &Context) -> Result<String> {
        let mut renderer = Renderer::new(context, None);
        renderer.render(self)
    }
    
    /// Render the template as an HTML response
    pub fn render_response(&self, context: &Context) -> Result<ToxiResponse> {
        let html = self.render(context)?;
        Ok(ToxiResponse::html(html))
    }
}

/// What went wrong.
///
/// `VariableNotFound` is the one to expect: a name the context does not
/// carry stops the render rather than rendering as nothing. An `{% if %}`
/// on the same name is false instead, so guard what might be absent.
///
/// `ParseError` names a tag that was opened and never closed, and the
/// line it was opened on.
#[derive(Debug, thiserror::Error)]
pub enum TemplateError {
    #[error("Parse error: {0}")]
    ParseError(String),

    #[error("Render error: {0}")]
    RenderError(String),

    #[error("Variable not found: {0}")]
    VariableNotFound(String),

    #[error("Filter not found: {0}")]
    FilterNotFound(String),
}

/// Convenience alias for template operations that may fail
pub type Result<T> = std::result::Result<T, TemplateError>;

/// The README and docs pages are compiled as doctests.
#[cfg(doctest)]
mod prose {
    #[doc = include_str!("../README.md")]
    pub struct Readme;

    #[doc = include_str!("../docs/static-files.md")]
    pub struct StaticFilesDoc;

    #[doc = include_str!("../docs/syntax.md")]
    pub struct Syntax;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_simple_variable() {
        let tmpl = Template::new("Hello {{ name }}!").unwrap();
        let mut ctx = Context::new();
        ctx.set("name", "World");
        
        let result = tmpl.render(&ctx).unwrap();
        assert_eq!(result, "Hello World!");
    }

    #[test]
    fn test_comparison_ignores_operators_inside_quotes() {
        let tmpl = Template::new("{% if \"1==2\" != label %}yes{% else %}no{% endif %}").unwrap();
        let mut ctx = Context::new();
        ctx.set("label", "1==2");
        assert_eq!(tmpl.render(&ctx).unwrap(), "no");
    }

    #[test]
    fn test_condition_with_multibyte_text() {
        let tmpl = Template::new("{% if name == \"héllo\" and ok %}yes{% else %}no{% endif %}").unwrap();
        let mut ctx = Context::new();
        ctx.set("name", "héllo");
        ctx.set("ok", true);
        assert_eq!(tmpl.render(&ctx).unwrap(), "yes");
    }

    #[test]
    fn test_dotted_notation() {
        let tmpl = Template::new("Hello {{ user.name }}!").unwrap();
        let mut ctx = Context::new();
        ctx.set("user", serde_json::json!({ "name": "Alice" }));
        
        let result = tmpl.render(&ctx).unwrap();
        assert_eq!(result, "Hello Alice!");
    }

    // ISSUE 1: safe filter tests
    #[test]
    fn test_safe_filter_skips_html_escaping() {
        let tmpl = Template::new("{{ content | safe }}").unwrap();
        let mut ctx = Context::new();
        ctx.set("content", "<p>Hello</p>");

        let result = tmpl.render(&ctx).unwrap();
        assert_eq!(result, "<p>Hello</p>");
    }

    #[test]
    fn test_raw_filter_skips_html_escaping() {
        let tmpl = Template::new("{{ content | raw }}").unwrap();
        let mut ctx = Context::new();
        ctx.set("content", "<b>Bold</b>");

        let result = tmpl.render(&ctx).unwrap();
        assert_eq!(result, "<b>Bold</b>");
    }

    #[test]
    fn test_auto_escape_without_safe_filter() {
        let tmpl = Template::new("{{ content }}").unwrap();
        let mut ctx = Context::new();
        ctx.set("content", "<p>Hello</p>");

        let result = tmpl.render(&ctx).unwrap();
        assert_eq!(result, "&lt;p&gt;Hello&lt;/p&gt;");
    }

    // ISSUE 3: comparison operator tests

    fn render(src: &str, pairs: &[(&str, serde_json::Value)]) -> Result<String> {
        let mut engine = TemplateEngine::new();
        engine.add_template("t", src)?;
        let mut ctx = Context::new();
        for (key, value) in pairs {
            ctx.set(*key, value.clone());
        }
        engine.render("t", &ctx)
    }

    #[test]
    fn an_if_inside_an_if_keeps_both() {
        let out = render(
            "{% if outer %}A{% if inner %}B{% endif %}C{% endif %}D",
            &[("outer", serde_json::json!(true)), ("inner", serde_json::json!(true))],
        )
        .expect("render");
        assert_eq!(out, "ABCD");
    }

    #[test]
    fn a_nested_if_does_not_end_the_outer_one_early() {
        let out = render(
            "{% if outer %}A{% if inner %}B{% endif %}C{% endif %}D",
            &[("outer", serde_json::json!(true)), ("inner", serde_json::json!(false))],
        )
        .expect("render");
        assert_eq!(out, "ACD");
    }

    #[test]
    fn a_nested_else_belongs_to_the_nested_if() {
        let out = render(
            "{% if a %}1{% if b %}2{% else %}3{% endif %}4{% else %}5{% endif %}",
            &[("a", serde_json::json!(true)), ("b", serde_json::json!(false))],
        )
        .expect("render");
        assert_eq!(out, "134");
    }

    #[test]
    fn a_for_inside_a_for_runs_both() {
        let out = render(
            "{% for r in rows %}[{% for c in cols %}{{ c }}{% endfor %}]{% endfor %}",
            &[
                ("rows", serde_json::json!([1, 2])),
                ("cols", serde_json::json!(["x", "y"])),
            ],
        )
        .expect("render");
        assert_eq!(out, "[xy][xy]");
    }

    #[test]
    fn tags_do_not_need_the_spaces() {
        let out = render("{%if on%}yes{%endif%}", &[("on", serde_json::json!(true))])
            .expect("render");
        assert_eq!(out, "yes");
        let out = render(
            "{%for n in ns%}{{ n }}{%endfor%}",
            &[("ns", serde_json::json!([1, 2]))],
        )
        .expect("render");
        assert_eq!(out, "12");
    }

    #[test]
    fn a_block_still_nests() {
        let mut engine = TemplateEngine::new();
        engine
            .add_template("base", "{% block outer %}default{% endblock %}")
            .expect("base");
        engine
            .add_template(
                "child",
                r#"{% extends "base" %}{% block outer %}A{% block inner %}B{% endblock %}C{% endblock %}"#,
            )
            .expect("child");
        let out = engine.render("child", &Context::new()).expect("render");
        assert_eq!(out, "ABC");
    }

    #[test]
    fn test_if_equality_comparison() {
        let mut engine = TemplateEngine::new();
        engine.add_template("test", r#"{% if status == "active" %}ON{% else %}OFF{% endif %}"#).unwrap();

        let mut ctx = Context::new();
        ctx.set("status", "active");
        assert_eq!(engine.render("test", &ctx).unwrap(), "ON");

        let mut ctx2 = Context::new();
        ctx2.set("status", "inactive");
        assert_eq!(engine.render("test", &ctx2).unwrap(), "OFF");
    }

    #[test]
    fn test_if_inequality_comparison() {
        let mut engine = TemplateEngine::new();
        engine.add_template("test", r#"{% if status != "draft" %}Published{% else %}Draft{% endif %}"#).unwrap();

        let mut ctx = Context::new();
        ctx.set("status", "published");
        assert_eq!(engine.render("test", &ctx).unwrap(), "Published");

        let mut ctx2 = Context::new();
        ctx2.set("status", "draft");
        assert_eq!(engine.render("test", &ctx2).unwrap(), "Draft");
    }

    #[test]
    fn test_if_numeric_comparison() {
        let mut engine = TemplateEngine::new();
        engine.add_template("test", "{% if count > 5 %}many{% else %}few{% endif %}").unwrap();

        let mut ctx = Context::new();
        ctx.set("count", 10);
        assert_eq!(engine.render("test", &ctx).unwrap(), "many");

        let mut ctx2 = Context::new();
        ctx2.set("count", 3);
        assert_eq!(engine.render("test", &ctx2).unwrap(), "few");
    }

    // ISSUE 5: elif tests
    #[test]
    fn test_elif_branches() {
        let mut engine = TemplateEngine::new();
        engine.add_template("test", r#"{% if color == "red" %}RED{% elif color == "blue" %}BLUE{% elif color == "green" %}GREEN{% else %}OTHER{% endif %}"#).unwrap();

        let mut ctx = Context::new();
        ctx.set("color", "red");
        assert_eq!(engine.render("test", &ctx).unwrap(), "RED");

        let mut ctx2 = Context::new();
        ctx2.set("color", "blue");
        assert_eq!(engine.render("test", &ctx2).unwrap(), "BLUE");

        let mut ctx3 = Context::new();
        ctx3.set("color", "green");
        assert_eq!(engine.render("test", &ctx3).unwrap(), "GREEN");

        let mut ctx4 = Context::new();
        ctx4.set("color", "yellow");
        assert_eq!(engine.render("test", &ctx4).unwrap(), "OTHER");
    }

    // ISSUE 6: custom filter registration test
    #[test]
    fn test_register_custom_filter() {
        let mut engine = TemplateEngine::new();
        engine.register_filter("shout", |s: &str| s.to_uppercase() + "!!!");
        engine.add_template("test", "{{ greeting | shout }}").unwrap();

        let mut ctx = Context::new();
        ctx.set("greeting", "hello");

        let result = engine.render("test", &ctx).unwrap();
        assert_eq!(result, "HELLO!!!");
    }

    // ISSUE 2: variable include test
    #[test]
    fn test_include_with_variable() {
        let mut engine = TemplateEngine::new();
        engine.add_template("partials/header.html", "<header>HEADER</header>").unwrap();
        engine.add_template("partials/footer.html", "<footer>FOOTER</footer>").unwrap();
        engine.add_template("page", "{% include partial_path %}").unwrap();

        let mut ctx = Context::new();
        ctx.set("partial_path", "partials/header.html");
        assert_eq!(engine.render("page", &ctx).unwrap(), "<header>HEADER</header>");

        let mut ctx2 = Context::new();
        ctx2.set("partial_path", "partials/footer.html");
        assert_eq!(engine.render("page", &ctx2).unwrap(), "<footer>FOOTER</footer>");
    }

    #[test]
    fn test_include_with_string_literal_still_works() {
        let mut engine = TemplateEngine::new();
        engine.add_template("partials/nav.html", "<nav>NAV</nav>").unwrap();
        engine.add_template("page", r#"{% include "partials/nav.html" %}"#).unwrap();

        let ctx = Context::new();
        assert_eq!(engine.render("page", &ctx).unwrap(), "<nav>NAV</nav>");
    }

    #[test]
    fn test_template_context_caches_directory_load() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let dir = std::env::temp_dir().join(format!(
            "toxi-tmpl-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("page.html"), "v1 {{ x }}").unwrap();

        let templates = TemplateContext::new(&dir);
        let mut ctx = Context::new();
        ctx.set("x", "!");
        assert_eq!(templates.render("page.html", &ctx).unwrap(), "v1 !");

        // Disk changes are invisible until reload: the compiled engine is cached.
        std::fs::write(dir.join("page.html"), "v2 {{ x }}").unwrap();
        assert_eq!(templates.render("page.html", &ctx).unwrap(), "v1 !");

        // Explicit reload picks up the new source.
        assert_eq!(templates.reload().unwrap(), 1);
        assert_eq!(templates.render("page.html", &ctx).unwrap(), "v2 !");

        std::fs::remove_dir_all(&dir).ok();
    }
}
