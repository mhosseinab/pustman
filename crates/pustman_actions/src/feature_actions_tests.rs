use gpui::TestAppContext;

/// Every action, as `namespace::Name`.
const M7_ACTIONS: &[&str] = &[
    "git::TogglePanel",
    "git::StageSelected",
    "git::UnstageSelected",
    "git::Commit",
    "git::Fetch",
    "git::Pull",
    "git::Push",
    "git::SwitchBranch",
    "git::CreateBranch",
    "git::ShowItemDiff",
    "graphql::FetchSchema",
    "graphql::ToggleSchemaExplorer",
    "graphql::Subscribe",
    "graphql::Unsubscribe",
    "console::ExportHar",
];

/// The only action with a default keystroke; the rest are palette-only.
const BOUND_M7_ACTIONS: &[&str] = &["git::TogglePanel"];

/// (platform, keymap JSON, expected git::TogglePanel keystroke).
const KEYMAPS: &[(&str, &str, &str)] = &[
    (
        "macos",
        include_str!("../../../assets/keymaps/default-macos.json"),
        "cmd-shift-g",
    ),
    (
        "linux",
        include_str!("../../../assets/keymaps/default-linux.json"),
        "ctrl-shift-g",
    ),
    (
        "windows",
        include_str!("../../../assets/keymaps/default-windows.json"),
        "ctrl-shift-g",
    ),
];

/// Every (context, keystroke, action name) in one keymap file.
fn bindings(platform: &str, json: &str) -> Vec<(String, String, String)> {
    let groups: serde_json::Value = serde_json::from_slice(json.as_bytes())
        .unwrap_or_else(|error| panic!("{platform}: invalid keymap JSON: {error}"));
    let mut result = Vec::new();
    for group in groups.as_array().into_iter().flatten() {
        let context = group["context"].as_str().unwrap_or_default().to_string();
        for (keystroke, spec) in group["bindings"].as_object().into_iter().flatten() {
            let action = match spec {
                serde_json::Value::Array(parts) => parts.first().and_then(|name| name.as_str()),
                other => other.as_str(),
            }
            .unwrap_or_default()
            .to_string();
            result.push((context.clone(), keystroke.clone(), action));
        }
    }
    result
}

#[gpui::test]
fn every_feature_action_is_in_every_platform_keymap_or_palette(cx: &mut TestAppContext) {
    cx.update(|cx| {
        // The command palette lists every registered action, so registration is palette entry.
        let registered = cx.all_action_names();
        for &name in M7_ACTIONS {
            assert!(registered.contains(&name), "{name} is not registered");
            cx.build_action(name, None)
                .unwrap_or_else(|error| panic!("{name} must build: {error}"));
        }
    });
    for &(platform, json, _) in KEYMAPS {
        let entries = bindings(platform, json);
        for &name in BOUND_M7_ACTIONS {
            assert!(
                entries.iter().any(|(_, _, action)| action == name),
                "{name} is not bound in the {platform} keymap"
            );
        }
        let unexpected: Vec<&String> = entries
            .iter()
            .map(|(_, _, action)| action)
            .filter(|action| {
                M7_ACTIONS.contains(&action.as_str())
                    && !BOUND_M7_ACTIONS.contains(&action.as_str())
            })
            .collect();
        assert!(
            unexpected.is_empty(),
            "{platform}: palette-only actions are bound: {unexpected:?}"
        );
    }
}

#[test]
fn git_toggle_panel_binding_does_not_shadow_an_existing_binding() {
    for &(platform, json, expected) in KEYMAPS {
        let entries = bindings(platform, json);
        let toggles: Vec<&String> = entries
            .iter()
            .filter(|(_, _, action)| action == "git::TogglePanel")
            .map(|(_, keystroke, _)| keystroke)
            .collect();
        assert_eq!(toggles, vec![expected], "{platform}");
        // Checked across every context: the same keystroke anywhere could shadow it.
        let clashes: Vec<String> = entries
            .iter()
            .filter(|(_, keystroke, action)| keystroke == expected && action != "git::TogglePanel")
            .map(|(context, _, action)| format!("{action} in {context}"))
            .collect();
        assert!(
            clashes.is_empty(),
            "{platform}: {expected} shadows {clashes:?}"
        );
    }
}
