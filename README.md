# toxi-template

Server-side HTML templates for Toxi apps, with Jinja-style tags, layouts
and partials. Values are HTML escaped by default. Also includes a static
file handler.

## Install

```toml
[dependencies]
toxi-template = "4"
```

Through the `toxi` crate this is the `templates` feature, on by default.

## Quick start

```rust
use toxi_template::{Context, TemplateEngine};

let mut engine = TemplateEngine::new();
engine.add_template("hello.html", "<h1>Hello {{ name }}!</h1>").unwrap();

let mut ctx = Context::new();
ctx.set("name", "World");

let html = engine.render("hello.html", &ctx).unwrap();
assert_eq!(html, "<h1>Hello World!</h1>");
```

In an app, load a folder of templates with `TemplateContext` (see
[Use it in a handler](#use-it-in-a-handler)).

## Tags

| Tag | Does |
|---|---|
| `{{ name }}` | prints a value, HTML escaped |
| `{{ name \| upper }}` | prints a value through filters |
| `{% if c %}` `{% elif c %}` `{% else %}` `{% endif %}` | condition |
| `{% for x in xs %}` `{% endfor %}` | loop over an array |
| `{% block name %}` `{% endblock %}` | a slot a child template can fill |
| `{% extends "base.html" %}` | use another template as the layout |
| `{% include "part.html" %}` | insert another template |

[docs/syntax.md](https://github.com/toxi-rs/toxi-template/blob/main/docs/syntax.md) has the full syntax: conditions,
truthiness, every filter, and what is not supported.

## Passing data

`Context::set` takes anything that implements `serde::Serialize`. Use dots
to reach into nested objects.

```rust
use toxi_template::{Context, Template};

let mut ctx = Context::new();
ctx.set("user", serde_json::json!({ "name": "Alice", "email": "a@example.com" }));

let tmpl = Template::new("{{ user.name }} <{{ user.email }}>").unwrap();
assert_eq!(tmpl.render(&ctx).unwrap(), "Alice <a@example.com>");
```

A variable that is not in the context is an error
(`TemplateError::VariableNotFound`), not an empty string. Inside
`{% if %}` a missing variable is just false.

```rust
use toxi_template::{Context, Template, TemplateError};

let tmpl = Template::new("{{ missing }}").unwrap();
assert!(matches!(tmpl.render(&Context::new()), Err(TemplateError::VariableNotFound(_))));

let guarded = Template::new("{% if missing %}yes{% else %}no{% endif %}").unwrap();
assert_eq!(guarded.render(&Context::new()).unwrap(), "no");
```

## Conditions and loops

```rust
use toxi_template::{Context, Template};

let tmpl = Template::new(
    "{% for item in items %}{% if item.stock > 0 %}[{{ item.name }}]{% endif %}{% endfor %}",
).unwrap();

let mut ctx = Context::new();
ctx.set("items", serde_json::json!([
    { "name": "pen", "stock": 3 },
    { "name": "ink", "stock": 0 },
]));
assert_eq!(tmpl.render(&ctx).unwrap(), "[pen]");
```

Conditions support `not`, `and`, `or`, and `==`, `!=`, `>`, `<`, `>=`,
`<=`. There are no parentheses. Note that the number `0` counts as true on
its own, so write `{% if count > 0 %}`.

## Filters

```rust
use toxi_template::{Context, Template};

let tmpl = Template::new("{{ title | trim | upper }}").unwrap();
let mut ctx = Context::new();
ctx.set("title", "  hello  ");
assert_eq!(tmpl.render(&ctx).unwrap(), "HELLO");
```

Built in: `upper`, `lower`, `capitalize`, `title`, `trim`, `length`,
`reverse`, `truncate`, `slugify`, `default`, `safe`. Add your own on an
engine:

```rust
use toxi_template::{Context, TemplateEngine};

let mut engine = TemplateEngine::new();
engine.register_filter("shout", |s: &str| s.to_uppercase() + "!!!");
engine.add_template("t", "{{ greeting | shout }}").unwrap();

let mut ctx = Context::new();
ctx.set("greeting", "hello");
assert_eq!(engine.render("t", &ctx).unwrap(), "HELLO!!!");
```

A filter is a plain `fn(&str) -> String` and takes no arguments.

## Escaping

Every printed value is HTML escaped. Add `| safe` to print it as is.

```rust
use toxi_template::{Context, Template};

let mut ctx = Context::new();
ctx.set("content", "<p>Hello</p>");

let escaped = Template::new("{{ content }}").unwrap();
assert_eq!(escaped.render(&ctx).unwrap(), "&lt;p&gt;Hello&lt;/p&gt;");

let raw = Template::new("{{ content | safe }}").unwrap();
assert_eq!(raw.render(&ctx).unwrap(), "<p>Hello</p>");
```

Never use `| safe` on text a user typed. That is how cross-site scripting
happens.

## Layouts

A layout declares blocks; a page extends it and fills the ones it wants.

```rust
use toxi_template::{Context, TemplateEngine};

let mut engine = TemplateEngine::new();
engine.add_template(
    "base.html",
    "<title>{% block title %}Default{% endblock %}</title>\
     <main>{% block content %}Nothing{% endblock %}</main>",
).unwrap();
engine.add_template(
    "page.html",
    r#"{% extends "base.html" %}{% block title %}Page{% endblock %}"#,
).unwrap();

let out = engine.render("page.html", &Context::new()).unwrap();
assert_eq!(out, "<title>Page</title><main>Nothing</main>");
```

Layouts can extend other layouts, and blocks can nest. `{% extends %}`
must come first in the template and takes a quoted name.

## Partials

```rust
use toxi_template::{Context, TemplateEngine};

let mut engine = TemplateEngine::new();
engine.add_template("partials/nav.html", "<nav>NAV</nav>").unwrap();
engine.add_template("page", r#"{% include "partials/nav.html" %}<p>body</p>"#).unwrap();

assert_eq!(
    engine.render("page", &Context::new()).unwrap(),
    "<nav>NAV</nav><p>body</p>"
);
```

The name can also be a variable: `{% include partial %}`. An included
template sees the same variables.

## Loading a folder

```rust
use toxi_template::TemplateEngine;

let mut engine = TemplateEngine::new();
let loaded = engine.load_dir("templates");
# let _ = loaded;
```

`load_dir` loads every `.html` and `.htm` file under the folder,
recursively, and returns how many it loaded. Templates are named by their
path inside the folder: `templates/mail/welcome.html` is
`mail/welcome.html`. You can leave off the extension, so
`render("dashboard")` finds `dashboard.html`.

## Use it in a handler

Put a `TemplateContext` in router state. It loads the folder on the first
render and reuses the compiled templates after that.

```rust,no_run
use std::sync::Arc;
use toxi_core::{Error, Response, Result, Router, State};
use toxi_template::{Context, TemplateContext};

async fn index(templates: State<Arc<TemplateContext>>) -> Result<Response> {
    let mut context = Context::new();
    context.set("name", "Toxi");

    let body = templates
        .0
        .render("index.html", &context)
        .map_err(|e| Error::InternalServerError(e.to_string()))?;

    Ok(Response::html(body))
}

let mut router = Router::new();
router.with_state(Arc::new(TemplateContext::new("templates")));
router.get("/", index);
```

Templates are not reloaded when files change. Call `reload()` to pick up
edits, for example from an admin route or a signal handler:

```rust,no_run
# use toxi_template::TemplateContext;
let templates = TemplateContext::new("templates");
let count = templates.reload().unwrap();
println!("{count} templates");
```

`TemplateEngine::render_response` and `Template::render_response` return a
response with `Content-Type: text/html` directly.

## Static files

Serve a folder with caching headers, 304 responses and byte ranges:

```rust,no_run
use toxi_core::Router;
use toxi_template::static_handler;

let mut router = Router::new();
router.get("/*path", static_handler("public"));
```

See [docs/static-files.md](https://github.com/toxi-rs/toxi-template/blob/main/docs/static-files.md) for prefixes, cache
headers and precompressed files.

## Feature flags

None.

[Docs](https://rust-toxi.dev/docs/toxi-template) ·
[Repo](https://github.com/toxi-rs/toxi-template) ·
[Changelog](https://github.com/toxi-rs/toxi-template/blob/main/CHANGELOG.md)
