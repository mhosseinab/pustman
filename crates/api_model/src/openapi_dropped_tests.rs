//! Dropped OpenAPI pieces (webhooks, callbacks, links) reach the import report.

use crate::{ImportLimits, ImportReport, openapi::import_openapi};

fn report_for(spec: &str) -> ImportReport {
    import_openapi(spec.as_bytes(), &ImportLimits::default())
        .expect("the spec imports")
        .1
}

fn has_note(report: &ImportReport, path: &str, detail: &str) -> bool {
    report
        .problems
        .iter()
        .any(|problem| problem.path == path && problem.detail.contains(detail))
}

#[test]
fn test_every_dropped_webhook_gets_a_report_note() {
    let report = report_for(
        r#"{"openapi":"3.1.0","info":{"title":"t","version":"1"},
            "webhooks":{"newPet":{"post":{}},"oldPet":{"post":{}}}}"#,
    );
    assert!(has_note(&report, "webhooks.newPet", "webhook skipped"));
    assert!(has_note(&report, "webhooks.oldPet", "webhook skipped"));
}

#[test]
fn test_every_dropped_callback_gets_a_report_note() {
    let report = report_for(
        r#"{"openapi":"3.0.3","info":{"title":"t","version":"1"},"paths":{"/s":{"post":{
            "callbacks":{"onEvent":{},"onDone":{}},"responses":{"200":{"description":"ok"}}}}}}"#,
    );
    assert!(has_note(
        &report,
        "paths./s.post.callbacks.onEvent",
        "callback skipped"
    ));
    assert!(has_note(
        &report,
        "paths./s.post.callbacks.onDone",
        "callback skipped"
    ));
}

#[test]
fn test_every_dropped_link_gets_a_report_note_including_through_a_response_ref() {
    let report = report_for(
        r##"{"openapi":"3.0.3","info":{"title":"t","version":"1"},"paths":{"/u":{"get":{
            "responses":{"200":{"description":"ok","links":{"self":{}}},
                         "201":{"$ref":"#/components/responses/Made"}}}}},
            "components":{"responses":{"Made":{"description":"m","links":{"next":{}}}}}}"##,
    );
    assert!(has_note(
        &report,
        "paths./u.get.responses.200.links.self",
        "link skipped"
    ));
    assert!(has_note(
        &report,
        "paths./u.get.responses.201.links.next",
        "link skipped"
    ));
}
