//! What `load_dir` names a template, and what happens when a render asks
//! for a name that is not there.

use toxi_template::{Context, TemplateEngine};

fn dir_with(files: &[(&str, &str)], tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("toxi-tpl-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (name, body) in files {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, body).unwrap();
    }
    dir
}

#[test]
fn a_loaded_template_answers_to_its_name_without_the_extension() {
    let dir = dir_with(&[("dashboard.html", "<p>{{ who }}</p>")], "ext");
    let mut engine = TemplateEngine::new();
    engine.load_dir(&dir).unwrap();

    let mut ctx = Context::new();
    ctx.set("who", "hopper");

    // Both spellings are what a caller will reach for.
    assert_eq!(
        engine.render("dashboard.html", &ctx).unwrap(),
        "<p>hopper</p>"
    );
    assert_eq!(
        engine.render("dashboard", &ctx).unwrap(),
        "<p>hopper</p>",
        "the file is dashboard.html and the obvious name for it is dashboard"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_missing_template_says_what_is_there() {
    let dir = dir_with(
        &[("index.html", "a"), ("mail/welcome.html", "b")],
        "missing",
    );
    let mut engine = TemplateEngine::new();
    engine.load_dir(&dir).unwrap();

    let err = engine
        .render("nope", &Context::new())
        .expect_err("not loaded")
        .to_string();
    assert!(err.contains("nope"), "{err}");
    assert!(
        err.contains("index.html"),
        "a name that is not there should come with the names that are: {err}"
    );
    assert!(err.contains("mail/welcome.html"), "{err}");

    let _ = std::fs::remove_dir_all(&dir);
}
