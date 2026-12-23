use crate::attribution::env_first;
use crate::util::{ago, config_dir, now, redact, resolve_token, resolve_url, Res, SUGGESTION};
use serde_json::{json, Value};
use std::io::Write;
use std::time::Duration;

struct Api {
    url: String,
    auth: String,
    agent: ureq::Agent,
}

impl Api {
    fn new(url: Option<String>, token: Option<String>) -> Res<Api> {
        let url = resolve_url(url)
            .ok_or("no server: run `snag login <url> --token <t>` or set SNAG_URL")?;
        let token = resolve_token(token).ok_or("no token: run `snag login` or set SNAG_TOKEN")?;
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(5)))
            .http_status_as_error(false)
            .build()
            .into();
        Ok(Api {
            url,
            auth: format!("Bearer {token}"),
            agent,
        })
    }

    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Res<Value> {
        let url = format!("{}{path}", self.url);
        let resp = match (method, body) {
            ("POST", b) => self
                .agent
                .post(&url)
                .header("Authorization", &self.auth)
                .send_json(b.unwrap_or(&json!({}))),
            _ => self
                .agent
                .get(&url)
                .header("Authorization", &self.auth)
                .call(),
        };
        let mut resp = resp.map_err(|e| format!("{url}: {e}"))?;
        let status = resp.status().as_u16();
        let v: Value = resp.body_mut().read_json().map_err(|e| e.to_string())?;
        if status >= 300 {
            return Err(format!(
                "server {status}: {}",
                v["error"].as_str().unwrap_or("?")
            ));
        }
        Ok(v)
    }
}

fn spool_path() -> std::path::PathBuf {
    config_dir().join("spool.jsonl")
}

fn spool(r: &Value) -> Res {
    std::fs::create_dir_all(config_dir()).map_err(|e| e.to_string())?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(spool_path())
        .map_err(|e| e.to_string())?;
    writeln!(f, "{r}").map_err(|e| e.to_string())
}

/// Send reports queued while the server was unreachable. Keeps whatever still fails.
fn flush(api: &Api) {
    let Ok(text) = std::fs::read_to_string(spool_path()) else {
        return;
    };
    let mut left = String::new();
    let mut sent = 0;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        match serde_json::from_str::<Value>(line) {
            Ok(v) if api.call("POST", "/report", Some(&v)).is_ok() => sent += 1,
            Ok(_) => left.push_str(&format!("{line}\n")),
            Err(_) => {}
        }
    }
    let _ = if left.is_empty() {
        std::fs::remove_file(spool_path())
    } else {
        std::fs::write(spool_path(), left)
    };
    if sent > 0 {
        eprintln!("snag: sent {sent} queued report(s)");
    }
}

fn hostname() -> String {
    let full = env_first(&["SNAG_HOST", "HOSTNAME", "COMPUTERNAME"]).unwrap_or_else(|| {
        std::process::Command::new("hostname")
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    });
    full.split('.').next().unwrap_or_default().to_string()
}

fn repo() -> Option<String> {
    let o = std::process::Command::new("git")
        .args(["remote", "get-url", "origin"])
        .output()
        .ok()?;
    let u = String::from_utf8_lossy(&o.stdout).trim().to_string();
    let u = u.trim_end_matches(".git");
    let tail: Vec<&str> = u.rsplit(['/', ':']).take(2).collect();
    (tail.len() == 2 && o.status.success()).then(|| format!("{}/{}", tail[1], tail[0]))
}

pub(crate) fn git_value(args: &[&str]) -> Option<String> {
    let o = std::process::Command::new("git").args(args).output().ok()?;
    if !o.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&o.stdout).trim().to_string();
    (!value.is_empty()).then_some(value)
}

pub fn report(
    url: Option<String>,
    token: Option<String>,
    title: String,
    kind: String,
    detail: Option<String>,
    workaround: Option<String>,
) {
    let branch = git_value(&["branch", "--show-current"]);
    let attribution = crate::attribution::collect(branch.as_deref());
    let r = json!({
        "title": redact(&title),
        "kind": kind.to_lowercase(),
        "detail": detail.map(|d| redact(&d)),
        "workaround": workaround.map(|w| redact(&w)),
        "host": hostname(),
        "agent": attribution.agent,
        "thread": attribution.thread,
        "cwd": std::env::current_dir().ok().map(|p| p.display().to_string()),
        "repo": repo(),
        "branch": branch,
        "worktree": git_value(&["rev-parse", "--show-toplevel"]),
        "pr": attribution.pr,
        "model": attribution.model,
        "effort": attribution.effort,
        "at": now(),
    });
    // Reporting must never block the agent: any failure queues locally and exits 0.
    let api = match Api::new(url, token) {
        Ok(a) => a,
        Err(e) => {
            let _ = spool(&r);
            eprintln!("snag: {e}; queued locally");
            return;
        }
    };
    flush(&api);
    match api.call("POST", "/report", Some(&r)) {
        Ok(v) if r["kind"] == SUGGESTION && v["new"] == true => {
            println!("snag #{}: suggestion recorded", v["id"])
        }
        Ok(v) if r["kind"] == SUGGESTION => println!(
            "snag #{}: already suggested ({}), counted {} times",
            v["id"],
            v["status"].as_str().unwrap_or("open"),
            v["count"]
        ),
        Ok(v) if v["new"] == true => println!("snag #{}: new issue recorded", v["id"]),
        Ok(v) => println!("snag #{}: known issue, seen {} times", v["id"], v["count"]),
        Err(e) => {
            let _ = spool(&r);
            eprintln!("snag: {e}; queued locally, will send on next snag call");
        }
    }
}

#[derive(clap::Args)]
pub struct LsArgs {
    #[arg(help = "Search title, kind, detail, workaround, repo, host")]
    query: Option<String>,
    #[arg(short, long, help = "Include entries that are no longer open")]
    all: bool,
    #[arg(short, long, help = "List suggested improvements instead of problems")]
    suggestions: bool,
    #[arg(long, help = "Only this repository: owner/name or name")]
    repo: Option<String>,
    #[arg(long)]
    host: Option<String>,
    #[arg(long)]
    json: bool,
}

pub fn ls(url: Option<String>, token: Option<String>, args: LsArgs) -> Res {
    let api = Api::new(url, token)?;
    flush(&api);
    let query = args.query.filter(|q| !q.trim().is_empty());
    let status = if args.all || query.is_some() { "all" } else { "open" };
    let mut path = format!("/issues?status={status}");
    if args.suggestions {
        path.push_str("&suggestions=1");
    }
    for (name, value) in [("host", args.host), ("repo", args.repo), ("q", query)] {
        if let Some(value) = value {
            path.push_str(&format!("&{name}={}", enc(&value)));
        }
    }
    let v = api.call("GET", &path, None)?;
    if args.json {
        println!("{v}");
        return Ok(());
    }
    let rows = v.as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        println!("no {}", if args.suggestions { "suggestions" } else { "issues" });
    }
    for i in rows {
        let status = match i["status"].as_str() {
            Some("open") | None => String::new(),
            Some(status) => format!(" [{status}]"),
        };
        let label = if args.suggestions { "repos" } else { "kind" };
        println!(
            "#{:<4} {:>3}x  {:<8} {}{}  ({}; last {} ago)",
            i["id"],
            i["count"],
            i[label].as_str().unwrap_or("-"),
            i["title"].as_str().unwrap_or(""),
            status,
            i["hosts"].as_str().unwrap_or("-"),
            ago(i["last_seen"].as_i64().unwrap_or(0))
        );
    }
    Ok(())
}

pub fn log(
    url: Option<String>,
    token: Option<String>,
    host: Option<String>,
    limit: u32,
    as_json: bool,
) -> Res {
    let api = Api::new(url, token)?;
    flush(&api);
    let mut path = format!("/log?limit={limit}");
    if let Some(h) = host {
        path.push_str(&format!("&host={h}"));
    }
    let v = api.call("GET", &path, None)?;
    if as_json {
        println!("{v}");
        return Ok(());
    }
    let s = |v: &Value, k: &str| v[k].as_str().unwrap_or("-").to_string();
    for o in v.as_array().cloned().unwrap_or_default() {
        let resolved = if o["status"] == "resolved" {
            " [resolved]"
        } else {
            ""
        };
        println!(
            "{:>4} ago  {:<16} #{:<4} {:<8} {}{}",
            ago(o["at"].as_i64().unwrap_or(0)),
            s(&o, "host"),
            o["id"],
            s(&o, "kind"),
            s(&o, "title"),
            resolved
        );
        let mut ctx = vec![s(&o, "agent")];
        if o["repo"].is_string() {
            ctx.push(s(&o, "repo"));
        }
        if o["thread"].is_string() {
            ctx.push(format!("thread {}", s(&o, "thread")));
        }
        println!("{:10}{}", "", ctx.join(" · "));
    }
    Ok(())
}

pub fn show(url: Option<String>, token: Option<String>, id: i64, as_json: bool) -> Res {
    let v = Api::new(url, token)?.call("GET", &format!("/issues/{id}"), None)?;
    if as_json {
        println!("{v}");
        return Ok(());
    }
    let s = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    println!(
        "#{id} [{}] {} — {}, seen {}x",
        s(&v, "kind"),
        s(&v, "title"),
        s(&v, "status"),
        v["count"]
    );
    if let Some(note) = v["acknowledgement"].as_str() {
        println!("note: {note}");
    }
    if let Some(r) = v["resolution"].as_str() {
        println!("resolution: {r}");
    }
    for o in v["occurrences"].as_array().cloned().unwrap_or_default() {
        println!(
            "\n- {} ago on {} by {} {}",
            ago(o["at"].as_i64().unwrap_or(0)),
            s(&o, "host"),
            s(&o, "agent"),
            if s(&o, "repo").is_empty() {
                String::new()
            } else {
                format!("in {}", s(&o, "repo"))
            }
        );
        for (label, k) in [
            ("thread", "thread"),
            ("cwd", "cwd"),
            ("detail", "detail"),
            ("workaround", "workaround"),
        ] {
            if !s(&o, k).is_empty() {
                println!("  {label}: {}", s(&o, k));
            }
        }
    }
    Ok(())
}

pub fn acknowledge(url: Option<String>, token: Option<String>, id: i64, message: String) -> Res {
    Api::new(url, token)?.call("POST", &format!("/issues/{id}/ack"), Some(&json!({"note": message})))?;
    println!("snag #{id}: acknowledged");
    Ok(())
}

pub fn judge(url: Option<String>, token: Option<String>, id: i64, verdict: &str, message: Option<String>) -> Res {
    let v = Api::new(url, token)?.call(
        "POST",
        &format!("/issues/{id}/{verdict}"),
        Some(&json!({"note": message})),
    )?;
    println!("snag #{id}: {}", v["status"].as_str().unwrap_or(verdict));
    Ok(())
}

pub fn resolve(
    url: Option<String>,
    token: Option<String>,
    id: i64,
    message: Option<String>,
) -> Res {
    Api::new(url, token)?.call(
        "POST",
        &format!("/issues/{id}/resolve"),
        Some(&json!({"note": message})),
    )?;
    println!("snag #{id}: resolved");
    Ok(())
}

pub fn login(url: &str, token: &str) -> Res {
    let dir = config_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("config.json");
    std::fs::write(
        &path,
        json!({"url": url.trim_end_matches('/'), "token": token}).to_string(),
    )
    .map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    let api = Api::new(None, None)?;
    api.call("GET", "/issues?status=open", None)?;
    println!("snag: logged in to {url} ({})", path.display());
    Ok(())
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}
