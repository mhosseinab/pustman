use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::sync::mpsc;
use std::time::Duration;

use smol::process::Command;

use crate::commands::Runner;
use crate::status::GitError;

/// A stand-in `ssh` that behaves like a real one waiting on a `/dev/tty` prompt — it
/// never returns — unless it is told `BatchMode=yes`, where it fails as ssh does.
const FAKE_SSH: &str = "#!/bin/sh\n\
for argument in \"$@\"; do\n\
  [ \"$argument\" = \"BatchMode=yes\" ] && { echo 'Permission denied (publickey).' >&2; exit 255; }\n\
done\n\
exec sleep 600\n";

#[test]
fn ssh_prompt_never_blocks() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let base = directory.path();
    let empty_config = base.join("empty.gitconfig");
    std::fs::write(&empty_config, "").expect("the empty config is written");
    let bin = base.join("bin");
    std::fs::create_dir(&bin).expect("the fake bin directory is created");
    let ssh = bin.join("ssh");
    std::fs::write(&ssh, FAKE_SSH).expect("the fake ssh is written");
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755))
        .expect("the fake ssh is executable");

    let mut path = OsString::from(bin.as_os_str());
    if let Some(existing) = std::env::var_os("PATH") {
        path.push(":");
        path.push(existing);
    }
    let mut environment: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(key, _)| {
            !matches!(
                key.to_str(),
                Some(
                    "PATH"
                        | "GIT_SSH"
                        | "GIT_SSH_COMMAND"
                        | "GIT_ASKPASS"
                        | "SSH_ASKPASS"
                        | "GIT_CONFIG_PARAMETERS"
                )
            )
        })
        .collect();
    environment.extend([
        ("PATH".into(), path),
        (
            "GIT_CONFIG_GLOBAL".into(),
            empty_config.clone().into_os_string(),
        ),
        ("GIT_CONFIG_SYSTEM".into(), empty_config.into_os_string()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
    ]);

    let root = base.join("repo");
    std::fs::create_dir(&root).expect("the repository directory is created");
    for arguments in [
        vec!["init", "-q", "-b", "main"],
        vec!["remote", "add", "origin", "ssh://git@127.0.0.1:1/repo.git"],
    ] {
        let output = smol::block_on(
            Command::new("git")
                .envs(environment.iter().cloned())
                .arg("-C")
                .arg(&root)
                .args(&arguments)
                .output(),
        )
        .expect("git is installed for these tests");
        assert!(output.status.success(), "setup git {arguments:?} succeeds");
    }

    let runner = Runner::new(&root, environment);
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        sender.send(smol::block_on(runner.fetch())).ok();
    });
    let result = receiver
        .recv_timeout(Duration::from_secs(60))
        .expect("fetch over ssh must fail rather than wait on a terminal prompt");

    assert!(
        matches!(result, Err(GitError::Run { .. })),
        "an ssh remote that would prompt is an error: {result:?}"
    );
}
