# Template syntax

The full syntax of `toxi-template`. See the [README](../README.md) for
getting started.

## Tags

| Tag | Does |
|---|---|
| `{{ name }}` | prints a value, HTML escaped |
| `{{ name \| filter }}` | prints a value through one or more filters |
| `{% if c %}` `{% elif c %}` `{% else %}` `{% endif %}` | condition |
| `{% for x in xs %}` `{% endfor %}` | loop over an array |
| `{% block name %}` `{% endblock %}` | a slot a child template can fill |
| `{% extends "base.html" %}` | use another template as the layout |
| `{% include "part.html" %}` | insert another template |

Spaces inside the tags are optional: `{%if on%}yes{%endif%}` works.

`Template::new` checks the syntax, so errors show up when you load a
template, not on the first request. A tag that is opened and never closed
is a `TemplateError::ParseError` naming the tag and its line:

```rust
use toxi_template::{Template, TemplateError};

let err = Template::new("A{% if x %}B").unwrap_err();
assert!(matches!(err, TemplateError::ParseError(_)));
assert!(err.to_string().contains("line 1"), "{err}");
```

Text in `{% %}` that is not one of the tags above is printed as is.

A standalone `Template` cannot use `{% extends %}` or `{% include %}`.
Those need a `TemplateEngine` or `TemplateContext`.

## Variables

```rust
use toxi_template::Context;

let mut ctx = Context::new();
ctx.set("name", "Alice");
ctx.set("count", 3);
ctx.set("user", serde_json::json!({ "email": "a@example.com" }));

assert_eq!(ctx.get("name").and_then(|v| v.as_str()), Some("Alice"));
assert_eq!(ctx.get("user.email").and_then(|v| v.as_str()), Some("a@example.com"));
```

- `set` takes anything that implements `serde::Serialize`.
- `Context::from_json(value)` makes a context from a JSON object, one
  variable per key. Anything other than an object gives an empty context.
- Dots reach into objects: `{{ user.email }}`. Arrays cannot be indexed,
  so `{{ items.0 }}` does not work.
- A missing variable in `{{ }}` is `TemplateError::VariableNotFound`,
  unless a `default` filter follows it: `{{ name | default }}` prints `N/A`.

## Conditions

A condition can be:

- `not X`
- `A and B`
- `A or B`
- a comparison with `==`, `!=`, `>=`, `<=`, `>`, `<`
- a single value, tested for truth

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

Each side of a comparison can be a variable, a quoted string, a number,
`true`, `false`, `null` or `none`. A missing variable is `null`, so
`{% if role == "admin" %}` is false when `role` is not set.

- `==` and `!=` compare values exactly, so `1` is not equal to `"1"`.
- `>`, `<`, `>=`, `<=` compare numbers as numbers and strings
  alphabetically.

Truth for a single value:

| Value | True when |
|---|---|
| boolean | it is `true` |
| null or missing | never |
| string | not empty |
| array, object | not empty |
| number | always, even `0` |

Write `{% if count > 0 %}` to test a number.

Limits:

- No parentheses.
- `and` binds looser than `or`: `a or b and c` means `(a or b) and c`. Use
  nested `{% if %}` blocks when it matters.

```rust
use toxi_template::{Context, Template};

let tmpl = Template::new("{% if a or b and c %}yes{% else %}no{% endif %}").unwrap();
let mut ctx = Context::new();
ctx.set("a", true);
ctx.set("b", false);
ctx.set("c", false);
assert_eq!(tmpl.render(&ctx).unwrap(), "no");
```

## Loops

```rust
use toxi_template::{Context, Template};

let tmpl = Template::new("{% for n in ns %}[{{ n }}]{% endfor %}").unwrap();
let mut ctx = Context::new();
ctx.set("ns", serde_json::json!(["a", "b"]));
assert_eq!(tmpl.render(&ctx).unwrap(), "[a][b]");
```

- Only arrays can be looped over. Anything else is a
  `TemplateError::RenderError`.
- The rest of the context is visible inside the loop.
- Loops and conditions nest freely.
- There is no `loop.index`, no `{% empty %}` and no looping over objects.

## Filters

| Filter | Does |
|---|---|
| `uppercase`, `upper` | uppercase |
| `lowercase`, `lower` | lowercase |
| `capitalize` | uppercase the first character |
| `title` | uppercase the first character of each word |
| `trim` | remove leading and trailing whitespace |
| `length` | number of characters |
| `reverse` | reverse the characters |
| `truncate` | cut text over 100 characters to 97 plus `...` |
| `slugify` | lowercase, non-alphanumerics become hyphens |
| `default` | `N/A` when the value is blank or missing |
| `safe`, `raw` | print without HTML escaping |

Filters run left to right on the value as text, so `{{ count | length }}`
counts digits. An unknown filter is `TemplateError::FilterNotFound`.

Your own filter is a `fn(&str) -> String`:

```rust
use toxi_template::{Context, TemplateEngine};

let mut engine = TemplateEngine::new();
engine.register_filter("shout", |s: &str| s.to_uppercase() + "!!!");
engine.add_template("t", "{{ greeting | shout }}").unwrap();

let mut ctx = Context::new();
ctx.set("greeting", "hello");
assert_eq!(engine.render("t", &ctx).unwrap(), "HELLO!!!");
```

Filters take no arguments, so `{{ x | truncate(20) }}` does not work.
Register a separate filter instead.

## Escaping

Every printed value has `&`, `<`, `>`, `"` and `'` replaced with HTML
entities. `| safe` or `| raw` anywhere in the filter chain turns that off
for that value. Text written in the template itself is never changed.

```rust
use toxi_template::{Context, Template};

let mut ctx = Context::new();
ctx.set("body", "  <b>hi</b>  ");
let tmpl = Template::new("{{ body | trim | safe }}").unwrap();
assert_eq!(tmpl.render(&ctx).unwrap(), "<b>hi</b>");
```

## Layouts

A child fills blocks from its layout. Blocks it does not fill keep the
layout's content. Layouts can extend layouts, the most specific block
wins, and blocks can nest:

```rust
use toxi_template::{Context, TemplateEngine};

let mut engine = TemplateEngine::new();
engine.add_template("base", "Base: {% block content %}Base{% endblock %}").unwrap();
engine.add_template(
    "middle",
    r#"{% extends "base" %}{% block content %}Middle > {% block inner %}Inner{% endblock %}{% endblock %}"#,
).unwrap();
engine.add_template("child", r#"{% extends "middle" %}{% block inner %}Child{% endblock %}"#).unwrap();

assert_eq!(engine.render("child", &Context::new()).unwrap(), "Base: Middle > Child");
```

- `{% extends %}` must be the first thing in the template (whitespace
  aside) and takes a quoted name, not a variable.
- Only top level blocks in the child count as overrides.
- Extending a template that is not loaded is a render error.

## Includes

The name can be quoted or a variable:

```rust
use toxi_template::{Context, TemplateEngine};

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

An unquoted name that is not a variable is used as the template name. An
included template sees your variables, but a `{% block %}` inside it
always shows its own content.

## Not supported

No arithmetic, method or function calls, `{% set %}`, macros,
`{% with %}`, comment tags, whitespace control (`{%- -%}`), loop
variables, array indexing or filter arguments.
