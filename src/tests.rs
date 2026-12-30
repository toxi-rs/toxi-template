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

#[test]
fn default_covers_a_missing_variable() {
    let tmpl = Template::new("[{{ nope | default }}]").unwrap();
    assert_eq!(tmpl.render(&Context::new()).unwrap(), "[N/A]");

    // Without it a missing name still stops the render.
    let strict = Template::new("[{{ nope | upper }}]").unwrap();
    assert!(matches!(
        strict.render(&Context::new()),
        Err(TemplateError::VariableNotFound(_))
    ));
}
