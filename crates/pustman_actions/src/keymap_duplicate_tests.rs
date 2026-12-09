use super::load_keymap;
use gpui::TestAppContext;

#[gpui::test]
fn a_keystroke_bound_twice_in_one_context_is_reported(cx: &mut TestAppContext) {
    let json = r#"[
        { "context": "Workspace", "bindings": { "ctrl-s": "workspace::Save" } },
        { "context": "Workspace", "bindings": { "ctrl-s": "workspace::NewTab" } }
    ]"#;

    let problems = cx.update(|cx| load_keymap(cx, json));

    assert_eq!(problems.len(), 1, "{problems:?}");
    let problem = &problems[0];
    assert!(problem.contains("\"ctrl-s\""), "{problem}");
    assert!(problem.contains("workspace::NewTab"), "{problem}");
    assert!(problem.contains("shadows workspace::Save"), "{problem}");
}

#[gpui::test]
fn a_keystroke_repeated_inside_one_json_object_is_reported(cx: &mut TestAppContext) {
    let json = r#"[
        { "context": "Workspace", "bindings": { "ctrl-s": "workspace::Save", "ctrl-s": "workspace::NewTab" } }
    ]"#;

    let problems = cx.update(|cx| load_keymap(cx, json));

    assert_eq!(problems.len(), 1, "{problems:?}");
}

#[gpui::test]
fn the_same_keystroke_in_different_contexts_is_not_a_duplicate(cx: &mut TestAppContext) {
    let json = r#"[
        { "context": "Workspace", "bindings": { "ctrl-s": "workspace::Save" } },
        { "context": "RequestEditor", "bindings": { "ctrl-s": "workspace::Save" } }
    ]"#;

    let problems = cx.update(|cx| load_keymap(cx, json));

    assert!(problems.is_empty(), "{problems:?}");
}
