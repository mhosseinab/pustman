use super::SseSettings;

#[test]
fn reconnect_is_off_by_default() {
    let settings: SseSettings = serde_json::from_slice(b"{}").unwrap_or_default();
    assert_eq!(settings, SseSettings::default());
    assert!(!settings.reconnect);
    assert!(!settings.reconnect_policy().enabled);
}
