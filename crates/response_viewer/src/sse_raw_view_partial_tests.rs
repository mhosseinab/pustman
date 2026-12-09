//! Once the raw ring has dropped its front, the cut first line is not shown as a line
//! of its own: no mid-line byte passes for a comment, and the first shown line keeps
//! its offset as the ring drops more.

use http_engine::event_stream::RawSnapshot;

use super::raw_lines;

#[test]
fn test_a_cut_first_line_is_left_out_and_never_read_as_a_comment() {
    // The ring cut "data: a:b" after "data: a", so its bytes start at ":b".
    let lines = raw_lines(&RawSnapshot {
        bytes: b":b\ndata: next\n".to_vec(),
        dropped: 7,
    });

    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].display_text(), "data: next");
    assert!(!lines[0].is_comment);
    assert_eq!(lines[0].offset, 10);
}

#[test]
fn test_the_first_shown_line_keeps_its_offset_as_the_ring_drops_more() {
    let first = raw_lines(&RawSnapshot {
        bytes: b"abc\ndata: kept\n".to_vec(),
        dropped: 100,
    });
    let later = raw_lines(&RawSnapshot {
        bytes: b"c\ndata: kept\n".to_vec(),
        dropped: 102,
    });

    assert_eq!(first[0].offset, later[0].offset);
}

#[test]
fn test_a_ring_holding_only_a_cut_line_shows_it_but_not_as_a_comment() {
    let lines = raw_lines(&RawSnapshot {
        bytes: b": not a comment".to_vec(),
        dropped: 3,
    });

    assert_eq!(lines.len(), 1);
    assert!(!lines[0].is_comment);
}

#[test]
fn test_an_untruncated_ring_keeps_its_first_line() {
    let lines = raw_lines(&RawSnapshot {
        bytes: b": ping\ndata: x\n".to_vec(),
        dropped: 0,
    });

    assert_eq!(lines.len(), 2);
    assert!(lines[0].is_comment);
}
