//! Replacing a workspace's cookies is one transaction.

use super::*;

fn cookie(workspace_id: &str, name: &str) -> Cookie {
    Cookie {
        workspace_id: workspace_id.to_string(),
        domain: "example.test".to_string(),
        path: "/".to_string(),
        name: name.to_string(),
        value: "value".to_string(),
        attributes_json: serde_json::json!({}),
    }
}

#[test]
fn test_replace_all_swaps_one_workspaces_rows_and_leaves_the_others() -> Result<()> {
    let mut store = LocalStore::open_in_memory()?;
    store.migrate()?;
    store.cookies().insert(&cookie("w", "old"))?;
    store.cookies().insert(&cookie("other", "kept"))?;

    store
        .cookies()
        .replace_all("w", &[cookie("w", "a"), cookie("w", "b")])?;

    let names: Vec<String> = store
        .cookies()
        .list("w")?
        .into_iter()
        .map(|row| row.name)
        .collect();
    assert_eq!(names, ["a", "b"]);
    assert_eq!(store.cookies().list("other")?, [cookie("other", "kept")]);
    Ok(())
}

#[test]
fn test_a_replace_that_fails_part_way_leaves_the_previous_rows_whole() -> Result<()> {
    let mut store = LocalStore::open_in_memory()?;
    store.migrate()?;
    store.cookies().insert(&cookie("w", "old"))?;
    store.connection.execute_batch(
        "CREATE TRIGGER refuse_boom BEFORE INSERT ON cookies WHEN NEW.name = 'boom'
         BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    )?;

    let result = store
        .cookies()
        .replace_all("w", &[cookie("w", "a"), cookie("w", "boom")]);

    assert!(result.is_err());
    assert_eq!(store.cookies().list("w")?, [cookie("w", "old")]);
    Ok(())
}
