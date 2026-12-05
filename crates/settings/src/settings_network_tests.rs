use std::path::PathBuf;

use api_model::{NetworkSettings, ProxyMode, ProxyScheme, SecretRef};
use gpui::TestAppContext;

use crate::{Settings, SettingsError, SettingsStore, load_defaults, merge, network_settings};

#[test]
fn test_network_settings_default_to_the_bundled_network_section() {
    assert_eq!(load_defaults().network, NetworkSettings::default());
    assert_eq!(Settings::default().network, NetworkSettings::default());
}

#[test]
fn test_network_settings_overlay_key_by_key() {
    let base = Settings {
        network: NetworkSettings {
            ca_bundle_path: Some(PathBuf::from("/certs/ca.pem")),
            ..NetworkSettings::default()
        },
        ..Settings::default()
    };
    let user = r#"{"network": {"proxy": {
        "mode": "manual", "scheme": "socks5", "host": "proxy.test", "port": 1080,
        "auth_secret": "corp-proxy", "password": "fake-proxy-password"
    }}}"#;
    let merged = merge(base.clone(), Some(user)).expect("a valid network section");

    assert_eq!(
        merged.network.proxy.mode,
        ProxyMode::Manual {
            scheme: ProxyScheme::Socks5,
            host: "proxy.test".to_string(),
            port: 1080,
            auth_secret: Some(SecretRef::new("corp-proxy")),
        }
    );
    assert_eq!(
        merged.network.ca_bundle_path,
        Some(PathBuf::from("/certs/ca.pem")),
        "a key the user left out keeps its value"
    );
    assert!(
        !format!("{merged:?}").contains("fake-proxy-password"),
        "a password pasted into the file is never read into the settings"
    );

    let cleared =
        merge(base, Some(r#"{"network": {"ca_bundle_path": null}}"#)).expect("null is a value");
    assert_eq!(cleared.network.ca_bundle_path, None);
}

#[test]
fn test_network_settings_with_an_unknown_proxy_mode_are_a_parse_error() {
    let error = merge(
        Settings::default(),
        Some(r#"{"network": {"proxy": {"mode": "pac"}}}"#),
    );
    assert!(matches!(error, Err(SettingsError::Parse(_))));
}

#[test]
fn test_a_settings_parse_error_names_the_place_never_the_value() {
    let user = "{\"network\": {\"proxy\": {\n  \"mode\": \"manual\", \"scheme\": \"http\",\n  \"host\": \"proxy.test\", \"port\": \"fake-proxy-password\"\n}}}";
    let Err(error) = merge(Settings::default(), Some(user)) else {
        panic!("a string port does not parse");
    };
    let message = error.to_string();
    assert!(
        !message.contains("fake-proxy-password"),
        "the value never reaches the message: {message}"
    );
    assert!(message.contains("line "), "{message}");
}

#[gpui::test]
fn test_network_settings_apply_live_on_reload(cx: &mut TestAppContext) {
    cx.update(|cx| {
        assert_eq!(
            network_settings(cx),
            NetworkSettings::default(),
            "no store installed reads as the defaults"
        );

        let init = SettingsStore::init(cx, None);
        assert_eq!(init, Ok(()));
        assert_eq!(network_settings(cx), NetworkSettings::default());

        let reload = SettingsStore::reload(
            cx,
            Some(r#"{"network": {"proxy": {"mode": "none", "no_proxy": ["10.0.0.0/8"]}}}"#),
        );
        assert_eq!(reload, Ok(()));
        let network = network_settings(cx);
        assert_eq!(network.proxy.mode, ProxyMode::None);
        assert_eq!(network.proxy.no_proxy, vec!["10.0.0.0/8"]);
    });
}
