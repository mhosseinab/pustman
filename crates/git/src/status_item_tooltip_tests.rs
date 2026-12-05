use super::*;

#[test]
fn test_branch_tooltip_titles_the_branch_and_counts_changed_files_below() {
    let status = GitStatus {
        branch: "main".to_string(),
        dirty: 2,
    };
    assert_eq!(
        tooltip_lines(&status),
        (
            "main".to_string(),
            "2 changed files in the working tree".to_string()
        )
    );
}
