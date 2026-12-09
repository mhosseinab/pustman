use ui::{Color, IconName};
use websocket_client::frames::CloseInitiator;

use super::status_icon;
use crate::websocket_editor::ConnectionState;

#[test]
fn test_a_refused_upgrade_shows_the_warning_icon() {
    let refused = ConnectionState::Closed {
        initiator: CloseInitiator::Refused,
        code: Some(404),
        reason: String::new(),
    };
    assert_eq!(
        status_icon(&refused),
        (IconName::CircleAlert, Color::Warning)
    );
}

#[test]
fn test_a_normal_close_keeps_the_muted_check() {
    let closed = ConnectionState::Closed {
        initiator: CloseInitiator::Client,
        code: Some(1000),
        reason: String::new(),
    };
    assert_eq!(status_icon(&closed), (IconName::CircleCheck, Color::Muted));
}
