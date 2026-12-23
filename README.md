# toxi-template

Server-side HTML templates with Jinja-style tags, and a static file
handler. Variables are HTML escaped unless you ask for raw.

```toml
[dependencies]
toxi-template = "4"
```

Through the facade it is the `templates` feature, which is on by default.

```rust
use toxi_template::{Context, TemplateContext};

let templates = TemplateContext::new("templates");
let mut ctx = Context::new();
ctx.set("name", "World");
let html = templates.render("hello.html", &ctx);
# let _ = html;
```

## Contents

- [The tags](#the-tags)
- [The context](#the-context)
- [Conditions](#conditions)
- [Loops](#loops)
- [Filters](#filters)
- [Escaping](#escaping)
- [Inheritance](#inheritance)
- [Includes](#includes)
- [Loading from a directory](#loading-from-a-directory)
- [Wiring it into a handler](#wiring-it-into-a-handler)
- [Static files](docs/static-files.md)
- [What this is not](#what-this-is-not)

## The tags

| Tag | |
|---|---|
| `{{ name }}` | a value, HTML escaped |
| `{{ name \| filter }}` | the same, through one or more filters |
| `{% if c %}` `{% elif c %}` `{% else %}` `{% endif %}` | a conditional |
| `{% for x in xs %}` `{% endfor %}` | a loop over an array |
| `{% block name %}` `{% endblock %}` | a slot a child template can fill |
| `{% extends "base.html" %}` | fill the slots in that template instead |
| `{% include "part.html" %}` | render another template here |

The spaces inside `{% %}` are optional: `{%if on%}yes{%endif%}` is the same
tag. The braces are not: there is no `{%- -%}` whitespace control.

```rust
use toxi_template::{Context, Template};

let tmpl = Template::new("Hello {{ name }}!").unwrap();
let mut ctx = Context::new();
ctx.set("name", "World");
assert_eq!(tmpl.render(&ctx).unwrap(), "Hello World!");
```

`Template::new` parses, so a syntax error surfaces there rather than on the
first request. A standalone `Template` has the built-in filters and nothing
else: `{% extends %}` and `{% include %}` need an engine, and say so.

## The context

```rust
use toxi_template::Context;

let mut ctx = Context::new();
ctx.set("name", "Alice");
ctx.set("count", 3);
ctx.set("user", serde_json::json!({ "email": "a@example.invalid" }));

assert_eq!(ctx.get("name").and_then(|v| v.as_str()), Some("Alice"));
assert_eq!(
    ctx.get("user.email").and_then(|v| v.as_str()),
    Some("a@example.invalid")
);
```

`set` takes anything `serde::Serialize` and stores it as JSON.
`Context::from_json(value)` builds one from a JSON object, each top level
key becoming a variable; anything that is not an object gives an empty
context.

A name is looked up by splitting on dots and walking down objects, so
`{{ user.email }}` reaches into a nested map. Only objects: there is no
array indexing, so `{{ items.0 }}` finds nothing.

**A name that is not in the context is an error**, not an empty string.
`render` returns `TemplateError::VariableNotFound` naming it. Put the value
in the context, or guard it with `{% if %}`, which treats a missing name as
false rather than failing.

```rust
use toxi_template::{Context, Template, TemplateError};

let tmpl = Template::new("{{ missing }}").unwrap();
let err = tmpl.render(&Context::new()).unwrap_err();
assert!(matches!(err, TemplateError::VariableNotFound(_)));

// An `if` is happy with a name nothing set.
let guarded = Template::new("{% if missing %}yes{% else %}no{% endif %}").unwrap();
assert_eq!(guarded.render(&Context::new()).unwrap(), "no");
```

## Conditions

A condition is one of these, tried in this order:

1. `not X`, as a prefix, negating the rest of the condition
2. `A and B`
3. `A or B`
4. a comparison: `==`, `!=`, `>=`, `<=`, `>`, `<`
5. a bare name, tested for truth

```rust
use toxi_template::{Context, Template};

fn render(src: &str, pairs: &[(&str, serde_json::Value)]) -> String {
    let tmpl = Template::new(src).unwrap();
    let mut ctx = Context::new();
    for (k, v) in pairs {
        ctx.set(*k, v.clone());
    }
    tmpl.render(&ctx).unwrap()
}

let yes = serde_json::json!(true);

assert_eq!(render(r#"{% if status == "active" %}on{% else %}off{% endif %}"#,
    &[("status", serde_json::json!("active"))]), "on");

assert_eq!(render("{% if count > 5 %}many{% else %}few{% endif %}",
    &[("count", serde_json::json!(10))]), "many");

assert_eq!(render("{% if not off %}shown{% endif %}",
    &[("off", serde_json::json!(false))]), "shown");

assert_eq!(render("{% if a and b %}both{% endif %}",
    &[("a", yes.clone()), ("b", yes)]), "both");
```

Either side of a comparison may be a name, a quoted string, `true`,
`false`, `null`, `none`, or a number. A name that is not in the context
resolves to null, so `{% if role == "admin" %}` on a context with no `role`
is simply false.

`==` and `!=` compare the JSON values, so a number is not equal to the
string of the same digits. The ordering comparisons compare numbers
numerically and strings lexicographically; anything else falls back to
comparing their JSON text, which is rarely what you meant.

Truth, for a bare name: a boolean is itself, null is false, a string is
true when it is not empty, an array or object is true when it is not empty,
and **a number is always true, including zero**. Write `{% if count > 0 %}`
when you mean that.

An operator inside a quoted string is not an operator, so
`{% if label != "1==2" %}` compares against the five characters.

One wrinkle worth knowing: `and` is looked for before `or`, so
`a or b and c` groups as `(a or b) and c`, which is not the precedence most
languages give you. Parentheses are not supported either. Split the
condition into nested `{% if %}` blocks when it matters.

## Loops

```rust
# use toxi_template::{Context, Template};
let tmpl = Template::new("{% for n in ns %}[{{ n }}]{% endfor %}").unwrap();
let mut ctx = Context::new();
ctx.set("ns", serde_json::json!(["a", "b"]));
assert_eq!(tmpl.render(&ctx).unwrap(), "[a][b]");
```

The loop variable shadows anything of the same name for the body, and the
rest of the context is visible. Loops nest, and so do conditionals, in any
combination.

Only arrays iterate. A name holding an object, a string or a number is a
`RenderError` naming it and saying what it holds, and a name that is not in
the context is `VariableNotFound`. There is no `loop.index`, no
`{% empty %}` and no dictionary iteration.

## Filters

```rust
# use toxi_template::{Context, Template};
let tmpl = Template::new("{{ title | trim | upper }}").unwrap();
let mut ctx = Context::new();
ctx.set("title", "  hello  ");
assert_eq!(tmpl.render(&ctx).unwrap(), "HELLO");
```

| Filter | |
|---|---|
| `uppercase`, `upper` | uppercase |
| `lowercase`, `lower` | lowercase |
| `capitalize` | first character uppercased |
| `title` | first character of each word uppercased |
| `trim` | leading and trailing whitespace removed |
| `length` | the number of characters, as text |
| `reverse` | characters reversed |
| `truncate` | 97 characters and `...`, for input longer than 100 |
| `slugify` | lowercased, non-alphanumerics to hyphens, runs collapsed |
| `default` | `N/A` when the value is blank |
| `safe`, `raw` | markers: see escaping, below |

Filters run left to right. Each one is handed the **string form** of the
value, so `{{ count | length }}` gives the number of digits. An unknown
filter is `TemplateError::FilterNotFound`.

Your own filter is a `fn(&str) -> String`, registered on an engine:

```rust
use toxi_template::{Context, TemplateEngine};

let mut engine = TemplateEngine::new();
engine.register_filter("shout", |s: &str| s.to_uppercase() + "!!!");
engine.add_template("t", "{{ greeting | shout }}").unwrap();

let mut ctx = Context::new();
ctx.set("greeting", "hello");
assert_eq!(engine.render("t", &ctx).unwrap(), "HELLO!!!");
```

A filter is a plain function pointer, not a closure, and takes no
arguments: there is no `{{ x | truncate(20) }}`. Register a second filter
instead.

## Escaping

Every interpolated value is HTML escaped. `&`, `<`, `>`, `"` and `'` become
entities.

```rust
# use toxi_template::{Context, Template};
let mut ctx = Context::new();
ctx.set("content", "<p>Hello</p>");

let escaped = Template::new("{{ content }}").unwrap();
assert_eq!(escaped.render(&ctx).unwrap(), "&lt;p&gt;Hello&lt;/p&gt;");

let raw = Template::new("{{ content | safe }}").unwrap();
assert_eq!(raw.render(&ctx).unwrap(), "<p>Hello</p>");
```

`| safe` and `| raw` are the same marker and turn escaping off for that one
expression. They are the only way to emit markup you built yourself, and
they are an assertion that you trust the value: a `| safe` on anything a
user typed is the whole of a cross-site scripting bug.

The marker can sit anywhere in the chain and applies to the result:
`{{ body | trim | safe }}` trims and does not escape. Literal text in the
template is never touched, and an included template escapes its own
variables on its own terms.

## Inheritance

A parent declares slots; a child fills them.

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

A block the child does not override keeps the parent's body. Chains work:
`page` extends `middle` extends `base`, and the most derived definition of
a block wins, because blocks are collected on the way up and the first one
seen is kept. Blocks nest inside blocks, so a child can override an inner
slot of an override it did not write.

```rust
# use toxi_template::{Context, TemplateEngine};
let mut engine = TemplateEngine::new();
engine.add_template("base", "Base: {% block content %}Base{% endblock %}").unwrap();
engine.add_template(
    "middle",
    r#"{% extends "base" %}{% block content %}Middle > {% block inner %}Inner{% endblock %}{% endblock %}"#,
).unwrap();
engine.add_template("child", r#"{% extends "middle" %}{% block inner %}Child{% endblock %}"#).unwrap();

assert_eq!(engine.render("child", &Context::new()).unwrap(), "Base: Middle > Child");
```

`{% extends %}` must be the first thing in the template, leading whitespace
aside, and takes a quoted name only, never a variable. Only top level
blocks in the child are collected as overrides. A parent that is not loaded
is a render error naming it, and `{% extends %}` on a standalone `Template`
with no engine is an error too.

## Includes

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

The name may also be a variable, which is how one page picks a partial at
render time:

```rust
# use toxi_template::{Context, TemplateEngine};
let mut engine = TemplateEngine::new();
engine.add_template("partials/header.html", "<header>H</header>").unwrap();
engine.add_template("partials/footer.html", "<footer>F</footer>").unwrap();
engine.add_template("page", "{% include partial %}").unwrap();

let mut ctx = Context::new();
ctx.set("partial", "partials/header.html");
assert_eq!(engine.render("page", &ctx).unwrap(), "<header>H</header>");

ctx.set("partial", "partials/footer.html");
assert_eq!(engine.render("page", &ctx).unwrap(), "<footer>F</footer>");
```

An unquoted name is looked up in the context first and used literally if
nothing sets it. The include is rendered with a fresh renderer sharing the
same context and engine, so it sees your variables but **not** the block
overrides of an inheritance chain: a `{% block %}` inside an included
template always renders its own body.

## Loading from a directory

```rust
use toxi_template::TemplateEngine;

let mut engine = TemplateEngine::new();
let loaded = engine.load_dir("templates");
# let _ = loaded;
```

`load_dir` walks the directory, recursively, taking `.html` and `.htm`
files and nothing else, and returns how many it loaded. A path that is not
a directory is an error.

A template is keyed on its path **under that directory, extension and
all**, so `templates/mail/welcome.html` is `mail/welcome.html`. A name with
no dot in it also matches the `.html` or `.htm` file of that name, so
`render("dashboard")` finds `dashboard.html`. A render that still finds
nothing says which names are loaded:

```text
Template not found: nope. Loaded: index.html, mail/welcome.html
```

## Wiring it into a handler

`TemplateContext` is the type to put in router state. It is `Clone`, holds
its compiled engine behind an `Arc`, and does no I/O when you build it: the
directory is read on the first render that needs it.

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

The first render loads the directory under a write lock; every render after
it takes a read lock and uses the compiled engine. A load failure surfaces
on that first render, as a `RenderError` naming the directory, and is
retried on the next one.

**A template changed on disk is not picked up until you call `reload()`.**
There is no file watcher and no auto-reload in development. `reload()`
rebuilds the engine and swaps it in, holding the write lock only for the
swap, so renders already in flight finish against the old one. Wire it to
whatever you want to trigger it: a signal, an admin route, a dev-only
timer.

```rust,no_run
# use toxi_template::TemplateContext;
let templates = TemplateContext::new("templates");
let count = templates.reload().unwrap();
println!("{count} templates");
```

If you would rather not keep the engine around, `TemplateEngine::render_response`
and `Template::render_response` give you a `ToxiResponse` with
`Content-Type: text/html` directly.

## Static files

`StaticFiles` serves a directory with validators, conditional requests and
byte ranges, and keeps a bounded in-memory cache. See
[docs/static-files.md](docs/static-files.md).

```rust,no_run
use toxi_core::Router;
use toxi_template::static_handler;

let mut router = Router::new();
router.get("/*path", static_handler("public"));
```

## What this is not

This is not Jinja, and not Tera. A condition takes `not`, `and`, `or` and
the six comparison operators and nothing else: no arithmetic, no method
calls, no function calls, no parentheses. There is no `{% set %}`, no
macros, no `{% with %}`, no comments tag, no whitespace control, no loop
variables and no array indexing. A filter is a `fn(&str) -> String` and
takes no arguments.

Templates are parsed with regular expressions over the source, so the
grammar is the table of tags above and nothing besides. Two things follow
from that, and neither is silent.

A tag opened and never closed is a parse error, from `Template::new`,
naming the tag and the line it was opened on:

```rust
use toxi_template::{Template, TemplateError};

let err = Template::new("A{% if x %}B").unwrap_err();
assert!(matches!(err, TemplateError::ParseError(_)));
assert!(err.to_string().contains("line 1"), "{err}");
```

A `{% %}` that is not one of the tags above, a `{% endif %}` with nothing
to end included, is literal text and renders as itself.

[Docs](https://rust-toxi.dev/docs/toxi-template) ·
[Repo](https://github.com/toxi-rs/toxi-template) ·
[Changelog](https://github.com/toxi-rs/toxi-template/blob/main/CHANGELOG.md)
