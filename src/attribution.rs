use crate::client::git_value;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(crate) struct Attribution {
    pub agent: Option<String>,
    pub thread: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub pr: Option<String>,
}

pub(crate) fn env_first(keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| env::var(key).ok().filter(|value| !value.is_empty()))
}

pub(crate) fn collect(branch: Option<&str>) -> Attribution {
    let codex_thread = env_first(&["CODEX_THREAD_ID"]);
    let t3_thread = env_first(&["T3CODE_THREAD_ID"]);
    let codex = codex_thread.as_deref().and_then(|id| {
        if env::var_os("CLAUDECODE").is_some() {
            return None;
        }
        let home = env::var_os("CODEX_HOME").map(PathBuf::from).or_else(|| {
            env::var_os("HOME")
                .or_else(|| env::var_os("USERPROFILE"))
                .map(|home| PathBuf::from(home).join(".codex"))
        })?;
        let file = codex_rollout(&home.join("sessions"), id)?;
        read_codex(BufReader::new(File::open(file).ok()?), id)
    });
    let runtime_pr = t3_thread.as_deref().and_then(t3_pr);
    Attribution {
        agent: env_first(&["SNAG_AGENT", "AI_AGENT"]).or_else(|| {
            if env::var_os("CLAUDECODE").is_some() {
                Some("claude-code".into())
            } else if codex_thread.is_some()
                || env::var_os("CODEX_HOME").is_some()
                || env::var_os("CODEX_SANDBOX").is_some()
            {
                Some("codex".into())
            } else {
                None
            }
        }),
        thread: env_first(&["SNAG_THREAD"])
            .or(t3_thread)
            .or_else(|| env_first(&["CLAUDE_CODE_SESSION_ID"]))
            .or(codex_thread),
        model: env_first(&["SNAG_MODEL", "CODEX_MODEL", "CLAUDE_MODEL"])
            .or_else(|| codex.as_ref()?.model.clone()),
        effort: env_first(&["SNAG_EFFORT", "CODEX_REASONING_EFFORT", "CLAUDE_EFFORT"])
            .or_else(|| codex?.effort),
        pr: runtime_pr.or_else(|| branch.and_then(git_pr)),
    }
}

fn codex_rollout(sessions: &Path, id: &str) -> Option<PathBuf> {
    let suffix = format!("-{id}.jsonl");
    let mut directories = vec![sessions.to_owned()];
    let mut matched = None;
    for depth in 0..=3 {
        let mut next = Vec::new();
        for dir in directories {
            for entry in fs::read_dir(dir).ok()?.filter_map(Result::ok) {
                let name = entry.file_name();
                let Some(name) = name.to_str() else { continue };
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if depth < 3
                    && kind.is_dir()
                    && name.len() == if depth == 0 { 4 } else { 2 }
                    && name.bytes().all(|byte| byte.is_ascii_digit())
                {
                    next.push(entry.path());
                }
                if depth == 3
                    && kind.is_file()
                    && name.starts_with("rollout-")
                    && name.ends_with(&suffix)
                {
                    if matched.is_some() {
                        return None;
                    }
                    matched = Some(entry.path());
                }
            }
        }
        directories = next;
    }
    matched
}

fn read_codex(reader: impl BufRead, id: &str) -> Option<Attribution> {
    let mut session_matches = false;
    let mut active = HashMap::new();
    for line in reader.lines() {
        let line = line.ok()?;
        let record: Value = serde_json::from_str(&line).ok()?;
        let payload = &record["payload"];
        let turn = payload["turn_id"].as_str();
        match (record["type"].as_str(), payload["type"].as_str(), turn) {
            (Some("session_meta"), _, _) => {
                if session_matches || payload["id"].as_str() != Some(id) {
                    return None;
                }
                session_matches = true;
            }
            (Some("event_msg"), Some("task_started"), Some(turn)) => {
                active.insert(turn.to_owned(), Attribution::default());
            }
            (Some("event_msg"), Some("task_complete" | "turn_aborted"), Some(turn)) => {
                active.remove(turn);
            }
            (Some("turn_context"), _, Some(turn)) => {
                if let Some(context) = active.get_mut(turn) {
                    context.model = nonempty(&payload["model"]).map(str::to_owned);
                    context.effort = nonempty(&payload["effort"]).map(str::to_owned);
                }
            }
            _ => {}
        }
    }
    if session_matches && active.len() == 1 {
        return active.into_values().next();
    }
    None
}

fn nonempty(value: &Value) -> Option<&str> {
    value.as_str().filter(|value| !value.trim().is_empty())
}

fn github_repo(remote: &str) -> Option<&str> {
    let path = ["https://", "http://", "ssh://", "git://"]
        .iter()
        .find_map(|prefix| remote.strip_prefix(prefix))
        .and_then(|address| {
            let (authority, path) = address.split_once('/')?;
            let host = authority.rsplit('@').next()?;
            host.eq_ignore_ascii_case("github.com").then_some(path)
        })
        .or_else(|| {
            let (authority, path) = remote.split_once(':')?;
            let host = authority.rsplit('@').next()?;
            host.eq_ignore_ascii_case("github.com").then_some(path)
        })?;
    let path = path
        .trim_end_matches('/')
        .strip_suffix(".git")
        .unwrap_or(path.trim_end_matches('/'));
    let (owner, repo) = path.split_once('/')?;
    [owner, repo]
        .iter()
        .all(|segment| {
            !segment.is_empty()
                && *segment != "."
                && *segment != ".."
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        })
        .then_some(path)
}

fn pull_number(number: &str) -> Option<u64> {
    if !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    number.parse().ok().filter(|number| *number > 0)
}

fn pr_from_upstream(merges: &str, remote_url: &str) -> Option<String> {
    let number = merges.strip_prefix("refs/pull/")?.strip_suffix("/head")?;
    Some(format!(
        "https://github.com/{}/pull/{}",
        github_repo(remote_url)?,
        pull_number(number)?
    ))
}

fn git_config_single(key: &str) -> Option<String> {
    let output = std::process::Command::new("git")
        .args(["config", "--null", "--get-all", key])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8(output.stdout).ok()?;
    let value = raw.strip_suffix('\0')?;
    (!value.is_empty() && !value.contains('\0')).then(|| value.to_owned())
}

fn git_pr(branch: &str) -> Option<String> {
    let remote = git_config_single(&format!("branch.{branch}.remote"))?;
    let merge = git_config_single(&format!("branch.{branch}.merge"))?;
    let remote_url = git_value(&["remote", "get-url", "--", &remote])?;
    pr_from_upstream(&merge, &remote_url)
}

fn t3_pr(thread: &str) -> Option<String> {
    let db = PathBuf::from(env::var_os("T3CODE_HOME")?).join("userdata/statev2.sqlite");
    let connection = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let _ = connection.busy_timeout(std::time::Duration::from_millis(50));
    let payload: String = connection.query_row(
        "SELECT payload_json FROM orchestration_v2_projection_threads WHERE thread_id = ?1 AND deleted_at IS NULL",
        [thread],
        |row| row.get(0),
    ).ok()?;
    let payload: Value = serde_json::from_str(&payload).ok()?;
    let remotes = git_value(&["remote", "-v"])?;
    let repos: HashSet<_> = remotes
        .lines()
        .filter_map(|line| {
            let (_, value) = line.split_once('\t')?;
            github_repo(value.strip_suffix(" (fetch)")?).map(str::to_ascii_lowercase)
        })
        .collect();
    explicit_pr(&payload, &repos)
}

fn explicit_pr(payload: &Value, repos: &HashSet<String>) -> Option<String> {
    let validated = |pr: &Value| {
        let url = pr["url"].as_str()?.strip_prefix("https://github.com/")?;
        let (repo, number) = url.split_once("/pull/")?;
        if !repos.contains(&repo.to_ascii_lowercase())
            || pull_number(number)? != pr["number"].as_u64()?
        {
            return None;
        }
        Some(format!(
            "https://github.com/{}/pull/{}",
            repo.to_ascii_lowercase(),
            pull_number(number)?
        ))
    };
    if let Some(pr) = validated(&payload["linkedPullRequest"]) {
        return Some(pr);
    }
    let urls: HashSet<_> = payload["pullRequests"]
        .as_array()?
        .iter()
        .filter(|pr| matches!(pr["source"].as_str(), Some("manual" | "created" | "agent")))
        .filter_map(validated)
        .collect();
    if urls.len() == 1 {
        return urls.into_iter().next();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn github_upstream_requires_one_pull_ref_and_github_remote() {
        let merge = "refs/pull/42/head";
        let expected = Some("https://github.com/owner/repo/pull/42".to_owned());
        for remote in [
            "https://github.com/owner/repo.git",
            "git@github.com:owner/repo.git",
            "ssh://git@github.com/owner/repo.git",
        ] {
            assert_eq!(pr_from_upstream(merge, remote), expected);
        }
        for remote in [
            "git@gitlab.com:owner/repo.git",
            "https://github.com@other.example/owner/repo.git",
            "file:///tmp/github.com/owner/repo.git",
            "https://github.com/extra/owner/repo",
        ] {
            assert_eq!(pr_from_upstream(merge, remote), None);
        }
        for merge in [
            "refs/pull/42/head\nrefs/pull/43/head",
            "refs/heads/42",
            "refs/pull/42/merge",
            "refs/pull/0/head",
        ] {
            assert_eq!(pr_from_upstream(merge, "git@github.com:owner/repo"), None);
        }
    }

    #[test]
    fn t3_explicit_links_are_scoped_to_git_remotes_and_unambiguous() {
        let repos = HashSet::from(["owner/repo".to_owned()]);
        let first =
            json!({"source":"manual","url":"https://github.com/Owner/Repo/pull/42","number":42});
        let second =
            json!({"source":"created","url":"https://github.com/owner/repo/pull/43","number":43});
        let other =
            json!({"source":"manual","url":"https://github.com/other/repo/pull/44","number":44});
        let stack =
            json!({"source":"stack","url":"https://github.com/owner/repo/pull/45","number":45});
        let expected = Some("https://github.com/owner/repo/pull/42".to_owned());
        assert_eq!(
            explicit_pr(&json!({"pullRequests":[first, other, stack]}), &repos),
            expected
        );
        assert_eq!(
            explicit_pr(&json!({"pullRequests":[first, second]}), &repos),
            None
        );
        assert_eq!(
            explicit_pr(
                &json!({"linkedPullRequest":first,"pullRequests":[first, second]}),
                &repos
            ),
            expected
        );
        assert_eq!(
            explicit_pr(
                &json!({"linkedPullRequest":{"url":"https://github.com/owner/repo/pull/42","number":43}}),
                &repos
            ),
            None
        );
    }

    #[test]
    fn codex_uses_only_the_matching_sessions_unique_active_turn() {
        let start = r#"{"type":"session_meta","payload":{"id":"session"}}
{"type":"event_msg","payload":{"type":"task_started","turn_id":"old"}}
{"type":"turn_context","payload":{"turn_id":"old","model":"previous","effort":"high"}}
{"type":"event_msg","payload":{"type":"task_complete","turn_id":"old"}}
"#;
        let active = r#"{"type":"event_msg","payload":{"type":"task_started","turn_id":"current"}}
{"type":"turn_context","payload":{"turn_id":"current","model":"selected","effort":"low"}}
"#;
        let competing = r#"{"type":"event_msg","payload":{"type":"task_started","turn_id":"other"}}
"#;
        let aborted = r#"{"type":"event_msg","payload":{"type":"turn_aborted","turn_id":"other"}}
"#;
        let rollout = format!("{start}{active}");
        let attribution = read_codex(rollout.as_bytes(), "session").unwrap();
        assert_eq!(attribution.model.as_deref(), Some("selected"));
        assert_eq!(attribution.effort.as_deref(), Some("low"));
        assert!(read_codex(rollout.as_bytes(), "wrong").is_none());
        assert!(read_codex(start.as_bytes(), "session").is_none());
        assert!(read_codex(format!("{rollout}{competing}").as_bytes(), "session").is_none());
        assert_eq!(
            read_codex(
                format!("{rollout}{competing}{aborted}").as_bytes(),
                "session"
            )
            .unwrap()
            .model
            .as_deref(),
            Some("selected")
        );
    }
}
