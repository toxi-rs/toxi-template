//! A tag that is opened and never closed, and a `{% for %}` over
//! something that is not an array.

use serde_json::json;
use toxi_template::{Context, Template, TemplateError};

fn parse_error(source: &str) -> String {
    match Template::new(source) {
        Err(TemplateError::ParseError(message)) => message,
        Err(other) => panic!("wrong error for {source:?}: {other}"),
        Ok(template) => panic!(
            "{source:?} parsed, and rendered {:?}",
            template.render(&Context::new())
        ),
    }
}

#[test]
fn unclosed_if() {
    let message = parse_error("A{% if x %}B");
    assert!(message.contains("if"), "{message}");
    assert!(message.contains("line 1"), "{message}");
}

#[test]
fn unclosed_for() {
    let message = parse_error("{% for n in ns %}x");
    assert!(message.contains("for"), "{message}");
}

#[test]
fn unclosed_block() {
    let message = parse_error("{% block body %}x");
    assert!(message.contains("block"), "{message}");
}

#[test]
fn the_line_is_the_one_the_tag_was_opened_on() {
    let message = parse_error("one\ntwo\n{% if x %}\nfour\n");
    assert!(message.contains("line 3"), "{message}");
}

#[test]
fn an_unclosed_tag_nested_in_a_closed_one() {
    let message = parse_error("{% for n in ns %}{% if n %}x{% endfor %}");
    assert!(message.contains("line 1"), "{message}");
}

#[test]
fn a_close_with_no_open_renders_as_text() {
    let template = Template::new("A{% endif %}B").expect("parses");
    assert_eq!(
        template.render(&Context::new()).expect("renders"),
        "A{% endif %}B"
    );
}

#[test]
fn an_unknown_tag_renders_as_text() {
    let template = Template::new("A{% nope %}B").expect("parses");
    assert_eq!(
        template.render(&Context::new()).expect("renders"),
        "A{% nope %}B"
    );
}

#[test]
fn for_over_a_string_is_a_render_error() {
    let template = Template::new("{% for n in ns %}[{{ n }}]{% endfor %}").expect("parses");
    let mut context = Context::new();
    context.set("ns", json!("abc"));

    let error = template.render(&context).unwrap_err();
    let TemplateError::RenderError(message) = error else {
        panic!("wrong error: {error}");
    };
    assert!(message.contains("ns"), "{message}");
}

#[test]
fn for_over_an_object_is_a_render_error() {
    let template = Template::new("{% for n in ns %}x{% endfor %}").expect("parses");
    let mut context = Context::new();
    context.set("ns", json!({ "a": 1 }));
    assert!(matches!(
        template.render(&context),
        Err(TemplateError::RenderError(_))
    ));
}

#[test]
fn an_array_still_iterates() {
    let template = Template::new("{% for n in ns %}[{{ n }}]{% endfor %}").expect("parses");
    let mut context = Context::new();
    context.set("ns", json!(["a", "b"]));
    assert_eq!(template.render(&context).expect("renders"), "[a][b]");
}
