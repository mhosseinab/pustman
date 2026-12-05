//! The OpenAPI import acceptance proof (REQ-IO-04) on a small corpus of public specs
//! (`fixtures/openapi_corpus/`, sources and licences in its `LICENSES.md`).
//!
//! - `openapi_corpus_ac`: every spec imports, the request count equals the operation count
//!   the spec itself declares, and every piece the importer cannot map is in the report.
//! - `openapi_round_trip_ac`: each imported collection is saved through `workspace_store`,
//!   reopened from disk and exported to Postman v2.1 with nothing dropped.
//! - `openapi_hostile_ac`: a 1e5-deep `$ref` chain and a billion-laughs YAML anchor bomb
//!   are refused within the default limits, quickly.

#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use api_model::{Child, Collection, ImportLimits, ImportReport, ItemId, Request, Workspace};
use serde_json::Value;
use workspace_store::{FORMAT_VERSION, Item, ItemBody, WorkspaceSnapshot};

const OPERATION_METHODS: [&str; 8] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

/// The hostile inputs must be refused well inside this, on a debug build.
const HOSTILE_BUDGET: Duration = Duration::from_secs(10);

fn corpus() -> Vec<(String, Vec<u8>)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/openapi_corpus");
    let mut specs: Vec<(String, Vec<u8>)> = std::fs::read_dir(&dir)
        .expect("the corpus directory reads")
        .map(|entry| entry.expect("a corpus entry reads").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "yaml" || extension == "json")
        })
        .map(|path| {
            let name = path
                .file_name()
                .expect("a corpus file has a name")
                .to_string_lossy()
                .into_owned();
            (name, std::fs::read(&path).expect("a corpus spec reads"))
        })
        .collect();
    specs.sort();
    assert!(specs.len() >= 5, "the corpus holds at least five specs");
    specs
}

/// The spec as plain JSON, read independently of the importer.
fn spec_value(bytes: &[u8]) -> Value {
    let yaml: serde_yaml_ng::Value = serde_yaml_ng::from_slice(bytes).expect("the spec is YAML");
    serde_json::to_value(yaml).expect("the spec converts to JSON")
}

/// Operations the spec declares: every HTTP method under every path item.
fn spec_operations(spec: &Value) -> usize {
    spec.get("paths")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|paths| paths.values())
        .map(|item| {
            OPERATION_METHODS
                .iter()
                .filter(|method| item.get(**method).is_some())
                .count()
        })
        .sum()
}

/// What the importer cannot map onto a request, found by walking the spec itself: external
/// `$ref`s and cookie parameters. Each is a substring its report line must carry.
fn spec_skipped_pieces(value: &Value, pieces: &mut Vec<String>) {
    match value {
        Value::Object(fields) => {
            if let Some(reference) = fields.get("$ref").and_then(Value::as_str)
                && !reference.starts_with('#')
            {
                pieces.push(format!("{reference:?}"));
            }
            if fields.get("in").and_then(Value::as_str) == Some("cookie")
                && let Some(name) = fields.get("name").and_then(Value::as_str)
            {
                pieces.push(format!("parameter {name:?} skipped"));
            }
            fields
                .values()
                .for_each(|field| spec_skipped_pieces(field, pieces));
        }
        Value::Array(items) => items
            .iter()
            .for_each(|item| spec_skipped_pieces(item, pieces)),
        _ => {}
    }
}

fn count_requests(children: &[Child]) -> usize {
    children
        .iter()
        .map(|child| match child {
            Child::Folder(folder) => count_requests(&folder.children),
            Child::Request(_) => 1,
        })
        .sum()
}

fn import(name: &str, bytes: &[u8]) -> (Collection, ImportReport) {
    api_model::import_openapi(bytes, &ImportLimits::default())
        .unwrap_or_else(|error| panic!("{name} imports: {error:?}"))
}

#[test]
fn openapi_corpus_ac_every_spec_imports_every_operation_and_reports_every_skip() {
    for (name, bytes) in corpus() {
        let spec = spec_value(&bytes);
        let (collection, report) = import(&name, &bytes);
        let operations = spec_operations(&spec);
        assert!(operations > 0, "{name} declares operations");
        assert_eq!(
            count_requests(&collection.children),
            operations,
            "{name}: one request per operation"
        );
        let mut skipped = Vec::new();
        spec_skipped_pieces(&spec, &mut skipped);
        for piece in skipped {
            assert!(
                report
                    .problems
                    .iter()
                    .any(|problem| problem.detail.contains(&piece)),
                "{name}: the skipped piece {piece} is in the report {:?}",
                report.problems
            );
        }
    }
}

/// Save the collection the way an import lands it — the container childless, then its
/// children in its directory, then the container again with the ids that landed.
fn save_tree(root: &Path, dir: &Path, body: ItemBody, children: &[Child]) -> ItemId {
    let mut container = Item {
        body,
        dir: dir.to_path_buf(),
        path: None,
    };
    let id = container.id().expect("an imported container has an id");
    let saved = workspace_store::save_item(root, &container).expect("the container saves");
    let children_dir = saved
        .parent()
        .expect("a container file lives in its own directory")
        .to_path_buf();
    let mut landed = Vec::new();
    for child in children {
        landed.push(match child {
            Child::Folder(folder) => {
                let mut body = folder.clone();
                body.children = Vec::new();
                save_tree(
                    root,
                    &children_dir,
                    ItemBody::Folder(body),
                    &folder.children,
                )
            }
            Child::Request(request) => {
                workspace_store::save_item(
                    root,
                    &Item {
                        body: ItemBody::Request(request.clone()),
                        dir: children_dir.clone(),
                        path: None,
                    },
                )
                .expect("the request saves");
                request.id().expect("an imported request has an id")
            }
        });
    }
    match &mut container.body {
        ItemBody::Collection(collection) => collection.order = landed,
        ItemBody::Folder(folder) => folder.order = landed,
        _ => unreachable!("only containers are saved as trees"),
    }
    container.path = Some(saved);
    workspace_store::save_item(root, &container).expect("the container saves its order");
    id
}

fn reload_children(snapshot: &WorkspaceSnapshot, order: &[ItemId]) -> Vec<Child> {
    order
        .iter()
        .map(|id| {
            match &snapshot
                .items
                .get(id)
                .expect("every ordered child reloads")
                .body
            {
                ItemBody::Folder(folder) => {
                    let mut folder = folder.clone();
                    folder.children = reload_children(snapshot, &folder.order);
                    Child::Folder(folder)
                }
                ItemBody::Request(request) => Child::Request(request.clone()),
                other => panic!("an ordered child is a folder or request, not {other:?}"),
            }
        })
        .collect()
}

#[test]
fn openapi_round_trip_ac_imported_collections_save_reload_and_export_without_loss() {
    for (name, bytes) in corpus() {
        let (collection, _) = import(&name, &bytes);
        let scratch = tempfile::tempdir().expect("a scratch directory");
        let root = scratch.path();
        workspace_store::save_item(
            root,
            &Item {
                body: ItemBody::Workspace(Workspace {
                    id: ItemId::new(),
                    name: "OpenAPI AC".to_string(),
                    format_version: FORMAT_VERSION.to_string(),
                    extra: BTreeMap::new(),
                }),
                dir: PathBuf::new(),
                path: None,
            },
        )
        .expect("the workspace saves");
        let mut body = collection.clone();
        body.children = Vec::new();
        let id = save_tree(
            root,
            Path::new("collections"),
            ItemBody::Collection(body),
            &collection.children,
        );

        let snapshot = workspace_store::open(root).expect("the workspace reopens");
        assert!(snapshot.problems.is_empty(), "{name}: every file reads");
        let ItemBody::Collection(reloaded) = &snapshot.items.get(&id).expect("it reloads").body
        else {
            panic!("{name}: the collection reloads as a collection");
        };
        let mut reloaded = reloaded.clone();
        reloaded.children = reload_children(&snapshot, &reloaded.order);
        assert_eq!(
            count_requests(&reloaded.children),
            count_requests(&collection.children),
            "{name}: every request reloads"
        );

        let (original_export, _) = api_model::export_collection(&collection);
        let (exported, export_report) = api_model::export_collection(&reloaded);
        assert!(
            export_report.warnings.is_empty(),
            "{name}: the v2.1 export drops nothing: {:?}",
            export_report.warnings
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&exported).expect("the export is JSON"),
            serde_json::from_slice::<Value>(&original_export).expect("the export is JSON"),
            "{name}: the reloaded collection exports exactly as the imported one"
        );
        let (reimported, _) = api_model::import_collection(&exported, &ImportLimits::default())
            .expect("the v2.1 export imports back");
        assert_eq!(
            count_requests(&reimported.children),
            count_requests(&collection.children),
            "{name}: the v2.1 file carries every request"
        );
        let methods = |children: &[Child]| {
            let mut found = Vec::new();
            collect_requests(children, &mut found);
            found
        };
        assert_eq!(methods(&reimported.children), methods(&collection.children));
    }
}

/// Method and URL of every request, depth first: what the v2.1 file must carry.
fn collect_requests(children: &[Child], found: &mut Vec<(String, String)>) {
    for child in children {
        match child {
            Child::Folder(folder) => collect_requests(&folder.children, found),
            Child::Request(Request::Http(http)) => {
                found.push((format!("{:?}", http.method), http.url.clone()));
            }
            Child::Request(other) => panic!("an OpenAPI import yields HTTP requests: {other:?}"),
        }
    }
}

#[test]
fn openapi_hostile_ac_deep_ref_chain_and_anchor_bomb_are_refused_within_limits() {
    const CHAIN: usize = 100_000;
    let mut path_items = serde_json::Map::new();
    for index in 0..CHAIN {
        path_items.insert(
            format!("p{index}"),
            serde_json::json!({ "$ref": format!("#/components/pathItems/p{}", index + 1) }),
        );
    }
    path_items.insert(
        format!("p{CHAIN}"),
        serde_json::json!({ "get": { "responses": {} } }),
    );
    let chain = serde_json::json!({
        "openapi": "3.1.0",
        "info": { "title": "Deep chain", "version": "1" },
        "paths": { "/deep": { "$ref": "#/components/pathItems/p0" } },
        "components": { "pathItems": path_items },
    });
    let bytes = serde_json::to_vec(&chain).expect("the chain serializes");
    let started = Instant::now();
    let (collection, report) = import("deep $ref chain", &bytes);
    assert!(
        started.elapsed() < HOSTILE_BUDGET,
        "the chain is refused quickly"
    );
    assert_eq!(
        count_requests(&collection.children),
        0,
        "nothing behind the chain is imported"
    );
    assert!(
        report
            .problems
            .iter()
            .any(|problem| problem.detail.contains("hops skipped")),
        "the refused chain is in the report: {:?}",
        report.problems
    );

    let mut bomb = String::from("openapi: 3.0.0\ninfo: {title: bomb, version: '1'}\n");
    bomb.push_str("a0: &a0 [lol, lol, lol, lol, lol, lol, lol, lol, lol, lol]\n");
    for level in 1..10 {
        let previous = format!("*a{}", level - 1);
        let row = [previous.as_str(); 10].join(", ");
        bomb.push_str(&format!("a{level}: &a{level} [{row}]\n"));
    }
    bomb.push_str("paths: {}\n");
    let started = Instant::now();
    let refused = api_model::import_openapi(bomb.as_bytes(), &ImportLimits::default());
    assert!(
        started.elapsed() < HOSTILE_BUDGET,
        "the bomb is refused quickly"
    );
    assert!(refused.is_err(), "the anchor bomb is refused: {refused:?}");
}
