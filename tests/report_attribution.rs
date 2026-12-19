use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn report_requires_a_unique_github_pull_upstream() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let fixture =
        Fixture(std::env::temp_dir().join(format!("snag-pr-{}-{nonce}", std::process::id())));
    fs::create_dir(&fixture.0).unwrap();
    let git_config = fixture.0.join("global-git-config");
    fs::write(&git_config, "").unwrap();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .current_dir(&fixture.0)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", &git_config)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-b", "fixture"]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--allow-empty",
        "-m",
        "fixture",
    ]);
    git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/owner/repo.git",
    ]);
    git(&["config", "branch.fixture.remote", "origin"]);
    git(&[
        "config",
        "--add",
        "branch.fixture.merge",
        "refs/pull/42/head",
    ]);

    let config = if cfg!(target_os = "macos") {
        fixture.0.join("Library/Application Support/snag")
    } else {
        fixture.0.join("snag")
    };
    let report = || {
        let output = Command::new(env!("CARGO_BIN_EXE_snag"))
            .current_dir(&fixture.0)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", &git_config)
            .env("HOME", &fixture.0)
            .env("APPDATA", &fixture.0)
            .env("XDG_CONFIG_HOME", &fixture.0)
            .env_remove("T3CODE_THREAD_ID")
            .env_remove("CODEX_THREAD_ID")
            .args([
                "--url",
                "http://127.0.0.1:0",
                "--token",
                "fixture",
                "report",
                "Fixture",
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let spool = fs::read_to_string(config.join("spool.jsonl")).unwrap();
        let row: Value = serde_json::from_str(spool.lines().last().unwrap()).unwrap();
        row["pr"].clone()
    };
    assert_eq!(report(), "https://github.com/owner/repo/pull/42");
    git(&[
        "config",
        "--add",
        "branch.fixture.merge",
        "refs/pull/43/head",
    ]);
    assert!(report().is_null());
    git(&[
        "config",
        "--replace-all",
        "branch.fixture.merge",
        "refs/pull/42/head",
    ]);
    git(&[
        "remote",
        "set-url",
        "origin",
        "git@gitlab.example:owner/repo.git",
    ]);
    assert!(report().is_null());
}
