# toxi-template

Server-side HTML templates with Jinja-style tags. Variables are HTML escaped
unless you ask for raw.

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
let html = templates.render("hello.html", &ctx)?;
```

The tags are `{{ var }}`, `{{ var | filter }}`, `{% if %}` with `{% elif %}`
and `{% else %}`, `{% for x in xs %}`, `{% block name %}`, `{% extends %}`
and `{% include %}`. Built-in filters: `uppercase` (`upper`), `lowercase`
(`lower`), `capitalize`, `title`, `trim`, `length`, `reverse`, `truncate`,
`slugify`, `default`. Register your own with `TemplateEngine::register_filter`.

Every interpolated value is escaped. `| safe` and `| raw` turn that off for
one value, and they are the only way to emit markup you built yourself.

`TemplateContext::new` does no I/O. The directory is read on the first
`render` and the compiled engine is reused after that, so a template changed
on disk is not picked up until you call `reload()`. There is no file watcher
and no auto-reload in development; wire `reload()` to whatever you want to
trigger it.

This is not Jinja. A condition takes `not`, `and`, `or` and the six
comparison operators and nothing else: no arithmetic, no method calls, no
`{% set %}`, no macros, no whitespace control. A filter is a
`fn(&str) -> String` and takes no arguments.

[Docs](https://rust-toxi.dev/docs/toxi-template) ·
[Repo](https://github.com/toxi-rs/toxi-template) ·
[Changelog](https://github.com/toxi-rs/toxi-template/blob/main/CHANGELOG.md)
