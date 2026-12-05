//! `design_fixture <workspace-dir> <config-dir>`: write the board data of the Figma design
//! reference (workspace "Commerce API", its collections, environments, open tabs and
//! history) so every capture starts from the same state. Ids are fixed ULIDs and history
//! times are fixed instants, so two runs produce identical files and rows; the harness
//! runs the app under a fixed clock of 2026-12-03 10:00 UTC to match the boards' day
//! headers.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use api_model::{Collection, Environment, Folder, ItemId, Request, Workspace};
use serde_json::{Value, json};
use storage::{HistoryEntry, LocalStore, OpenTab, RecentWorkspace};
use time::macros::datetime;
use workspace_store::{Item, ItemBody, save_item};

/// Must match `pustman::WORKSPACE_ID`, the id the app stores its rows under.
const WORKSPACE_ID: &str = "default";

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let (Some(workspace_dir), Some(config_dir)) = (args.next(), args.next()) else {
        bail!("usage: design_fixture <workspace-dir> <config-dir>");
    };
    let workspace_dir = PathBuf::from(workspace_dir);
    let config_dir = PathBuf::from(config_dir);
    std::fs::create_dir_all(&workspace_dir)?;
    std::fs::create_dir_all(&config_dir)?;
    let requests = write_workspace(&workspace_dir)?;
    write_store(&workspace_dir, &config_dir, &requests)?;
    Ok(())
}

/// `DESIGN_FIXTURE_ENVIRONMENTS=0` (the harness's `SEED=noenv`): a workspace with no
/// environments at all, for the boards that show the picker's and panel's empty states.
fn without_environments() -> bool {
    std::env::var("DESIGN_FIXTURE_ENVIRONMENTS").is_ok_and(|value| value == "0")
}

/// The GraphQL request as History records it: the HTTP POST `http_engine` sends, which
/// is what reopening a GQL row reads back into a GraphQL tab.
fn graphql_as_sent(item: &Value) -> Result<Value> {
    let Request::GraphQl(request) = serde_json::from_value::<Request>(item.clone())? else {
        bail!("the fixture's GraphQL request does not decode as one");
    };
    let sent = http_engine::graphql::to_http_request(&request)?;
    Ok(serde_json::to_value(sent)?)
}

fn id(text: &str) -> Result<ItemId> {
    text.parse().with_context(|| format!("fixture id {text}"))
}

/// The requests the open tabs and history refer to.
struct Requests {
    list_orders: Value,
    create_order: Value,
    product_query: Value,
}

fn http(id_text: &str, name: &str, method: &str, url: &str, extra: Value) -> Value {
    let mut request = json!({
        "type": "http", "id": id_text, "name": name, "method": method, "url": url,
    });
    if let (Some(target), Some(source)) = (request.as_object_mut(), extra.as_object()) {
        for (key, value) in source {
            target.insert(key.clone(), value.clone());
        }
    }
    request
}

fn kv(key: &str, value: &str, description: &str) -> Value {
    json!({ "key": key, "value": value, "description": description, "enabled": true })
}

fn save(root: &Path, body: ItemBody, dir: &str) -> Result<()> {
    let item = Item {
        body,
        dir: PathBuf::from(dir),
        path: None,
    };
    save_item(root, &item).with_context(|| format!("saving {}", item.name()))?;
    Ok(())
}

fn request(value: &Value) -> Result<ItemBody> {
    Ok(ItemBody::Request(serde_json::from_value::<Request>(
        value.clone(),
    )?))
}

fn write_workspace(root: &Path) -> Result<Requests> {
    save(
        root,
        ItemBody::Workspace(Workspace {
            id: id("01JDESGNWS0000000000000000")?,
            name: "Commerce API".into(),
            format_version: workspace_store::FORMAT_VERSION.into(),
            extra: Default::default(),
        }),
        "",
    )?;

    let list_orders = http(
        "01JDESGNRQ0000000000000001",
        "List orders",
        "GET",
        "{{base_url}}/orders?status=processing&limit=20",
        json!({
            "params": [
                kv("status", "processing", "Filter by order status"),
                kv("limit", "20", "Maximum orders returned"),
            ],
            "headers": [
                kv("Accept", "application/json", ""),
                kv("X-Tenant", "{{tenant_id}}", ""),
                // Disabled: the container has no keychain to hold the secret `token`.
                json!({ "key": "Authorization", "value": "Bearer {{token}}", "enabled": false }),
            ],
        }),
    );
    let create_order = http(
        "01JDESGNRQ0000000000000003",
        "Create order",
        "POST",
        "{{base_url}}/orders",
        json!({ "body": { "mode": "raw", "language": "json",
            "text": "{\n  \"customer_id\": \"{{customer_id}}\",\n  \"items\": [{ \"sku\": \"sku-1042\", \"qty\": 1 }]\n}\n" } }),
    );
    let product_query = json!({
        "type": "graphql", "id": "01JDESGNRQ0000000000000007", "name": "Product query",
        "url": "{{shop_url}}/graphql",
        "query": "query Product($id: ID!) {\n  product(id: $id) {\n    id\n    title\n  }\n}\n",
        "variables": "{\n  \"id\": \"sku-1042\"\n}\n",
    });

    let commerce = "collections";
    save(
        root,
        ItemBody::Collection(Collection {
            id: id("01JDESGNCC0000000000000001")?,
            name: "Commerce API".into(),
            description: None,
            auth: Default::default(),
            variables: Vec::new(),
            order: vec![
                id("01JDESGNFD0000000000000001")?,
                id("01JDESGNFD0000000000000002")?,
            ],
            children: Vec::new(),
            extra: Default::default(),
        }),
        commerce,
    )?;
    let orders_dir = "collections/commerce-api";
    save(
        root,
        folder(
            "01JDESGNFD0000000000000001",
            "Orders",
            &[
                "01JDESGNRQ0000000000000001",
                "01JDESGNRQ0000000000000002",
                "01JDESGNRQ0000000000000003",
                "01JDESGNRQ0000000000000004",
                "01JDESGNRQ0000000000000005",
            ],
        )?,
        orders_dir,
    )?;
    save(
        root,
        folder(
            "01JDESGNFD0000000000000002",
            "Health",
            &["01JDESGNRQ0000000000000006"],
        )?,
        orders_dir,
    )?;
    let orders = "collections/commerce-api/orders";
    save(root, request(&list_orders)?, orders)?;
    save(
        root,
        request(&http(
            "01JDESGNRQ0000000000000002",
            "Get order",
            "GET",
            "{{base_url}}/orders/ord_1042",
            json!({}),
        ))?,
        orders,
    )?;
    save(root, request(&create_order)?, orders)?;
    save(
        root,
        request(&http(
            "01JDESGNRQ0000000000000004",
            "Update order",
            "PATCH",
            "{{base_url}}/orders/ord_1042",
            json!({}),
        ))?,
        orders,
    )?;
    save(
        root,
        request(&http(
            "01JDESGNRQ0000000000000005",
            "Delete order",
            "DELETE",
            "{{base_url}}/orders/ord_0999",
            json!({}),
        ))?,
        orders,
    )?;
    save(
        root,
        request(&http(
            "01JDESGNRQ0000000000000006",
            "Health check",
            "GET",
            "{{base_url}}/health",
            json!({}),
        ))?,
        "collections/commerce-api/health",
    )?;

    save(
        root,
        ItemBody::Collection(Collection {
            id: id("01JDESGNCC0000000000000002")?,
            name: "Storefront GraphQL".into(),
            description: None,
            auth: Default::default(),
            variables: Vec::new(),
            order: vec![
                id("01JDESGNRQ0000000000000007")?,
                id("01JDESGNFD0000000000000003")?,
            ],
            children: Vec::new(),
            extra: Default::default(),
        }),
        commerce,
    )?;
    save(
        root,
        request(&product_query)?,
        "collections/storefront-graphql",
    )?;
    save(
        root,
        folder(
            "01JDESGNFD0000000000000003",
            "Realtime (legacy)",
            &["01JDESGNRQ0000000000000008"],
        )?,
        "collections/storefront-graphql",
    )?;
    save(
        root,
        request(
            &json!({ "type": "websocket", "id": "01JDESGNRQ0000000000000008",
            "name": "Order events", "url": "{{ws_host}}/orders/events" }),
        )?,
        "collections/storefront-graphql/realtime-legacy",
    )?;

    let environments: &[(&str, &str, bool)] = if without_environments() {
        &[]
    } else {
        &[
            ("01JDESGNEN0000000000000001", "Development", true),
            ("01JDESGNEN0000000000000002", "Staging", false),
            ("01JDESGNEN0000000000000003", "Production", false),
            ("01JDESGNEN0000000000000004", "Local mock", false),
        ]
    };
    for &(id_text, name, full) in environments {
        let variables = if full {
            json!([
                { "key": "base_url", "value": "https://api.dev.orbit.example/v1", "kind": "default", "enabled": true, "description": "Root of the Orders API" },
                { "key": "shop_url", "value": "https://shop.dev.orbit.example", "kind": "default", "enabled": true },
                { "key": "customer_id", "value": "cus_081", "kind": "default", "enabled": true, "description": "Default customer" },
                { "key": "api_key", "kind": "secret", "enabled": true, "description": "Dev tenant key" },
                { "key": "token", "kind": "secret", "enabled": true, "description": "Bearer for /orders" },
                { "key": "tenant_id", "value": "t_demo", "kind": "default", "enabled": true, "description": "Not used yet" },
            ])
        } else {
            json!([])
        };
        save(
            root,
            ItemBody::Environment(Environment {
                id: id(id_text)?,
                name: name.into(),
                variables: serde_json::from_value(variables)?,
                extra: Default::default(),
            }),
            "environments",
        )?;
    }

    Ok(Requests {
        list_orders,
        create_order,
        product_query,
    })
}

fn folder(id_text: &str, name: &str, order: &[&str]) -> Result<ItemBody> {
    Ok(ItemBody::Folder(Folder {
        id: id(id_text)?,
        name: name.into(),
        description: None,
        auth: Default::default(),
        children: Vec::new(),
        order: order.iter().map(|text| id(text)).collect::<Result<_>>()?,
        extra: Default::default(),
    }))
}

fn write_store(workspace_dir: &Path, config_dir: &Path, requests: &Requests) -> Result<()> {
    let mut store = LocalStore::open(config_dir.join("pustman.db"))?;
    store.migrate()?;
    let folder = workspace_dir.canonicalize()?;
    store.recent_workspaces().insert(&RecentWorkspace {
        path: folder.to_string_lossy().into_owned(),
        opened_at: datetime!(2026-12-03 09:00 UTC),
    })?;
    // The boards' other two recents ("~/work/payments", "~/src/internal-tools-workspace"):
    // real workspaces beside the fixture one, so the list resolves them like any other.
    if let Some(home) = folder.parent().and_then(Path::parent) {
        let others = [
            (
                "01JDESGNWS0000000000000001",
                "Payments sandbox",
                home.join("work/payments"),
                datetime!(2026-12-02 09:00 UTC),
            ),
            (
                "01JDESGNWS0000000000000002",
                "Internal tools",
                home.join("src/internal-tools-workspace"),
                datetime!(2026-11-28 09:00 UTC),
            ),
        ];
        for (id_text, name, path, opened_at) in others {
            std::fs::create_dir_all(&path)?;
            save(
                &path,
                ItemBody::Workspace(Workspace {
                    id: id(id_text)?,
                    name: name.into(),
                    format_version: workspace_store::FORMAT_VERSION.into(),
                    extra: Default::default(),
                }),
                "",
            )?;
            store.recent_workspaces().insert(&RecentWorkspace {
                path: path.canonicalize()?.to_string_lossy().into_owned(),
                opened_at,
            })?;
        }
    }

    let workspace_key = pustman::scope_wiring::workspace_key("01JDESGNWS0000000000000000", &folder);
    if !without_environments() {
        store.kv().insert(
            &format!("environment_picker.active_environment.{workspace_key}"),
            "01JDESGNEN0000000000000001",
        )?;
    }

    // DESIGN_FIXTURE_TABS=0: no restored tabs, for the boards that show the Welcome page.
    let tabs: &[&Value] = if std::env::var("DESIGN_FIXTURE_TABS").is_ok_and(|value| value == "0") {
        &[]
    } else {
        &[
            &requests.list_orders,
            &requests.create_order,
            &requests.product_query,
        ]
    };
    for (position, item) in tabs.iter().enumerate() {
        store.open_tabs().insert(&OpenTab {
            workspace_id: WORKSPACE_ID.into(),
            position: i64::try_from(position)?,
            item_id: item["id"].as_str().unwrap_or_default().into(),
            pinned: false,
            draft_json: Some((*item).clone()),
        })?;
    }

    // Board "History — list" minus its newest row, which the board's own send of List
    // orders records at the fixed clock.
    let rows = [
        (
            datetime!(2026-11-28 15:10 UTC),
            "PUT",
            "{{base_url}}/catalog/sku-1042",
            Some(200),
            Some(233),
            None,
        ),
        (
            datetime!(2026-12-02 16:20 UTC),
            "GET",
            "{{base_url}}/health",
            None,
            None,
            None,
        ),
        (
            datetime!(2026-12-02 16:30 UTC),
            "PATCH",
            "{{base_url}}/orders/ord_1042",
            Some(409),
            Some(120),
            None,
        ),
        (
            datetime!(2026-12-02 16:40 UTC),
            "DELETE",
            "{{base_url}}/orders/ord_0999",
            Some(204),
            Some(77),
            None,
        ),
        (
            datetime!(2026-12-03 09:10 UTC),
            "GET",
            "https://self-signed.orbit.test/health",
            None,
            Some(4000),
            Some(json!({ "cancelled": true })),
        ),
        (
            datetime!(2026-12-03 09:20 UTC),
            "POST",
            "{{base_url}}/graphql",
            Some(200),
            Some(96),
            None,
        ),
        (
            datetime!(2026-12-03 09:30 UTC),
            "POST",
            "{{base_url}}/orders",
            None,
            Some(1200),
            Some(json!({ "error": "connect" })),
        ),
    ];
    for (created_at, method, target, status, duration_ms, summary) in rows {
        let (protocol, target, request_json) = if target.ends_with("/graphql") {
            (
                "graphql",
                "{{shop_url}}/graphql".to_string(),
                graphql_as_sent(&requests.product_query)?,
            )
        } else {
            let mut request = http(
                "01JDESGNHH0000000000000000",
                target,
                method,
                target,
                json!({}),
            );
            if method == "POST" {
                request = requests.create_order.clone();
            }
            ("http", target.to_string(), request)
        };
        // Recorded in this folder, as the app records a send: a reopened row is then
        // keyed to the open workspace instead of opening as a plain unkeyed tab.
        store.history().insert_recorded_in(
            &HistoryEntry {
                id: None,
                workspace_id: WORKSPACE_ID.into(),
                created_at,
                protocol: protocol.into(),
                method: method.into(),
                target,
                status,
                duration_ms,
                request_json,
                response_summary_json: summary,
                response_body_prefix: None,
            },
            Some(&workspace_key),
        )?;
    }
    Ok(())
}
