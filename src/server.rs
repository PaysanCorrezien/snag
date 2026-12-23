use crate::util::{fingerprint, now, similar_title, Res, SUGGESTION};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::io::Read;
use tiny_http::{Header, Method, Request, Response, Server};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS issues(
  id INTEGER PRIMARY KEY, fingerprint TEXT NOT NULL, kind TEXT NOT NULL, title TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'open', count INTEGER NOT NULL DEFAULT 1,
  first_seen INTEGER NOT NULL, last_seen INTEGER NOT NULL, resolved_at INTEGER, resolution TEXT);
CREATE INDEX IF NOT EXISTS issues_fp ON issues(fingerprint, status);
CREATE TABLE IF NOT EXISTS occurrences(
  id INTEGER PRIMARY KEY, issue_id INTEGER NOT NULL REFERENCES issues(id), at INTEGER NOT NULL,
  host TEXT, agent TEXT, thread TEXT, cwd TEXT, repo TEXT, detail TEXT, workaround TEXT,
  model TEXT, effort TEXT, branch TEXT, worktree TEXT, pr TEXT);
CREATE INDEX IF NOT EXISTS occ_issue ON occurrences(issue_id);
";

pub fn open(db: &str) -> Res<Connection> {
    let mut c = Connection::open(db).map_err(|e| e.to_string())?;
    let migration = c
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    migration.execute_batch(SCHEMA).map_err(|e| e.to_string())?;
    let columns = migration
        .prepare("PRAGMA table_info(occurrences)")
        .map_err(|e| e.to_string())?
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    for column in ["model", "effort", "branch", "worktree", "pr"] {
        if !columns.iter().any(|name| name == column) {
            migration
                .execute_batch(&format!("ALTER TABLE occurrences ADD COLUMN {column} TEXT"))
                .map_err(|e| e.to_string())?;
        }
    }
    let has_acknowledgement: bool = migration.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('issues') WHERE name='acknowledgement')",
        [], |row| row.get(0),
    ).map_err(|e| e.to_string())?;
    if !has_acknowledgement {
        migration.execute_batch("ALTER TABLE issues ADD COLUMN acknowledgement TEXT")
            .map_err(|e| e.to_string())?;
    }
    migration.commit().map_err(|e| e.to_string())?;
    c.pragma_update(None, "journal_mode", "WAL")
        .map_err(|e| e.to_string())?;
    Ok(c)
}

pub fn serve(listen: &str, db: &str, token: &str) -> Res {
    let conn = open(db)?;
    let server = Server::http(listen).map_err(|e| e.to_string())?;
    eprintln!("snag: listening on http://{listen}, db {db}");
    let auth = format!("Bearer {token}");
    for mut req in server.incoming_requests() {
        if req.method() == &Method::Get && (req.url() == "/" || req.url() == "/viewer.css") {
            let (body, content_type) = if req.url() == "/viewer.css" {
                (include_str!("viewer.css"), "text/css; charset=utf-8")
            } else {
                (include_str!("viewer.html"), "text/html; charset=utf-8")
            };
            let response = Response::from_string(body)
                .with_header(Header::from_bytes("Content-Type", content_type).unwrap())
                .with_header(Header::from_bytes("Content-Security-Policy", "default-src 'none'; script-src 'unsafe-inline'; style-src 'self' 'unsafe-inline'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'").unwrap())
                .with_header(Header::from_bytes("X-Content-Type-Options", "nosniff").unwrap())
                .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap());
            let _ = req.respond(response);
            continue;
        }
        let (status, body) = if req.url() == "/health" {
            (200, json!({"ok": true}))
        } else if !viewer_request(&req)
            && !req
                .headers()
                .iter()
                .any(|h| h.field.equiv("Authorization") && h.value.as_str() == auth)
        {
            (401, json!({"error": "unauthorized"}))
        } else {
            match route(&conn, &mut req) {
                Ok(v) => (200, v),
                Err((code, e)) => (code, json!({"error": e})),
            }
        };
        let resp = Response::from_string(body.to_string())
            .with_status_code(status)
            .with_header(Header::from_bytes("Content-Type", "application/json").unwrap());
        let _ = req.respond(resp);
    }
    Ok(())
}

fn viewer_request(req: &Request) -> bool {
    let path = req.url().split('?').next().unwrap_or("");
    let header = req
        .headers()
        .iter()
        .any(|h| h.field.equiv("X-Snag-Viewer") && h.value.as_str() == "1");
    viewer_allowed(req.method(), path, header)
}

fn viewer_allowed(method: &Method, path: &str, header: bool) -> bool {
    let parts: Vec<_> = path.trim_matches('/').split('/').collect();
    let allowed = match (method, parts.as_slice()) {
        (Method::Get, ["ui", "issues"] | ["ui", "issues", _]) => true,
        _ => false,
    };
    allowed && header
}

type RouteRes = Result<Value, (u16, String)>;

fn bad<E: ToString>(e: E) -> (u16, String) {
    (400, e.to_string())
}

fn route(c: &Connection, req: &mut Request) -> RouteRes {
    let url = req.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let q = |k: &str| {
        query
            .split('&')
            .find_map(|kv| kv.strip_prefix(&format!("{k}=")))
            .map(decode)
    };
    let path = path.strip_prefix("/ui/").unwrap_or(path);
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    let mut body = String::new();
    req.as_reader()
        .take(1 << 20)
        .read_to_string(&mut body)
        .map_err(bad)?;
    let json_body =
        || serde_json::from_str::<Value>(if body.is_empty() { "{}" } else { &body }).map_err(bad);
    match (req.method(), parts.as_slice()) {
        (Method::Post, ["report"]) => report(c, &json_body()?).map_err(bad),
        (Method::Get, ["log"]) => {
            let limit = q("limit").and_then(|l| l.parse().ok()).unwrap_or(30);
            log(c, q("host").as_deref(), limit).map_err(bad)
        }
        (Method::Get, ["issues"]) => list(c, &Filter {
            suggestions: q("suggestions").as_deref() == Some("1"),
            status: q("status"),
            host: q("host"),
            repo: q("repo"),
            search: q("q"),
        }).map_err(bad),
        (Method::Get, ["issues", id]) => show(c, id.parse().map_err(bad)?),
        (Method::Post, ["issues", id, "ack"]) => {
            let body = json_body()?;
            let note = body["note"].as_str().map(str::trim).filter(|note| !note.is_empty())
                .ok_or((400, "acknowledgement requires a note".into()))?;
            acknowledge(c, id.parse().map_err(bad)?, note)?;
            Ok(json!({"ok": true}))
        }
        (Method::Post, ["issues", id, verdict @ ("accept" | "decline")]) => {
            let status = if *verdict == "accept" { "accepted" } else { "declined" };
            let note = json_body()?["note"].as_str().map(String::from);
            judge(c, id.parse().map_err(bad)?, status, note.as_deref())?;
            Ok(json!({"ok": true, "status": status}))
        }
        (Method::Post, ["issues", id, "resolve"]) => {
            let note = json_body()?["note"].as_str().map(String::from);
            let n = c
                .execute(
                    "UPDATE issues SET status='resolved', resolved_at=?2, resolution=?3 WHERE id=?1",
                    params![id.parse::<i64>().map_err(bad)?, now(), note],
                )
                .map_err(bad)?;
            if n == 0 {
                Err((404, "no such issue".into()))
            } else {
                Ok(json!({"ok": true}))
            }
        }
        _ => Err((404, "not found".into())),
    }
}

fn acknowledge(c: &Connection, id: i64, note: &str) -> Result<(), (u16, String)> {
    let count = c.execute(
        "UPDATE issues SET status='acknowledged', acknowledgement=?2
         WHERE id=?1 AND status IN ('open','acknowledged') AND kind<>?3",
        params![id, note, SUGGESTION],
    ).map_err(bad)?;
    if count == 0 {
        return Err((404, "no active issue with that ID".into()));
    }
    Ok(())
}

fn judge(c: &Connection, id: i64, status: &str, note: Option<&str>) -> Result<(), (u16, String)> {
    let count = c.execute(
        "UPDATE issues SET status=?2, acknowledgement=?3 WHERE id=?1 AND kind=?4 AND status<>'resolved'",
        params![id, status, note, SUGGESTION],
    ).map_err(bad)?;
    if count == 0 {
        return Err((404, "no active suggestion with that ID".into()));
    }
    Ok(())
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                if let Some(v) = s
                    .get(i + 1..i + 3)
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
                {
                    out.push(v);
                    i += 2;
                } else {
                    out.push(b'%');
                }
            }
            x => out.push(x),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn report(c: &Connection, r: &Value) -> rusqlite::Result<Value> {
    let s = |k: &str| r[k].as_str().map(String::from);
    let title = s("title").unwrap_or_default();
    let kind = s("kind").unwrap_or_else(|| "other".into());
    let suggestion = kind == SUGGESTION;
    let repo = s("repo");
    // A judged suggestion stays judged when it is repeated; a problem that recurs is open again.
    let candidate = "status<>'resolved' AND (kind<>'suggestion'
        OR EXISTS(SELECT 1 FROM occurrences o WHERE o.issue_id=issues.id AND o.repo IS ?2))";
    let at = r["at"].as_i64().unwrap_or_else(now);
    let fp = fingerprint(&kind, &title);
    let mut existing: Option<i64> = c
        .query_row(
            &format!("SELECT id FROM issues WHERE fingerprint=?1 AND {candidate} ORDER BY id DESC LIMIT 1"),
            params![fp, repo],
            |r| r.get(0),
        )
        .optional()?;
    if existing.is_none() {
        let mut st = c.prepare(&format!("SELECT id, title FROM issues WHERE lower(kind)=lower(?1) AND {candidate} ORDER BY id"))?;
        let candidates = st
            .query_map(params![kind, repo], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let matches: Vec<_> = candidates
            .iter()
            .filter(|(_, other)| similar_title(&title, other))
            .collect();
        if matches.len() == 1 {
            existing = Some(matches[0].0);
        }
    }
    let (id, new) = match existing {
        Some(id) => {
            c.execute(
                "UPDATE issues SET count=count+1, last_seen=max(last_seen, ?2), status=iif(?3, status, 'open') WHERE id=?1",
                params![id, at, suggestion],
            )?;
            (id, false)
        }
        None => {
            c.execute(
                "INSERT INTO issues(fingerprint, kind, title, first_seen, last_seen) VALUES(?1,?2,?3,?4,?4)",
                params![fp, kind, title, at],
            )?;
            (c.last_insert_rowid(), true)
        }
    };
    c.execute(
        "INSERT INTO occurrences(issue_id, at, host, agent, thread, cwd, repo, detail, workaround, model, effort, branch, worktree, pr)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
        params![id, at, s("host"), s("agent"), s("thread"), s("cwd"), repo, s("detail"), s("workaround"), s("model"), s("effort"), s("branch"), s("worktree"), s("pr")],
    )?;
    let (count, status): (i64, String) =
        c.query_row("SELECT count, status FROM issues WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(json!({"id": id, "new": new, "count": count, "status": status}))
}

#[derive(Default)]
pub struct Filter {
    pub suggestions: bool,
    pub status: Option<String>,
    pub host: Option<String>,
    pub repo: Option<String>,
    pub search: Option<String>,
}

pub fn list(c: &Connection, f: &Filter) -> rusqlite::Result<Value> {
    let mut st = c.prepare(
        "SELECT i.id, i.kind, i.title, i.status, i.count, i.first_seen, i.last_seen,
                (SELECT group_concat(DISTINCT o.host) FROM occurrences o WHERE o.issue_id=i.id),
                (SELECT group_concat(DISTINCT o.repo) FROM occurrences o WHERE o.issue_id=i.id)
         FROM issues i
         WHERE (?1 = 'all' OR i.status = ?1)
           AND (?2 IS NULL OR EXISTS(SELECT 1 FROM occurrences o WHERE o.issue_id=i.id AND o.host=?2))
           AND (?3 IS NULL OR i.title LIKE ?3 OR i.kind LIKE ?3 OR i.acknowledgement LIKE ?3 OR EXISTS(SELECT 1 FROM occurrences o WHERE o.issue_id=i.id
                AND (o.detail LIKE ?3 OR o.workaround LIKE ?3 OR o.repo LIKE ?3 OR o.host LIKE ?3)))
           AND (i.kind='suggestion') = ?4
           AND (?5 IS NULL OR EXISTS(SELECT 1 FROM occurrences o WHERE o.issue_id=i.id
                AND lower(?5) IN (lower(o.repo), lower(substr(o.repo, instr(o.repo,'/')+1)))))
         ORDER BY i.last_seen DESC LIMIT 200",
    )?;
    let rows = st.query_map(params![f.status.as_deref().unwrap_or("open"), f.host, f.search.as_deref().filter(|s| !s.is_empty()).map(|s| format!("%{s}%")), f.suggestions, f.repo.as_deref().filter(|s| !s.is_empty())], |r| {
        Ok(json!({"id": r.get::<_, i64>(0)?, "kind": r.get::<_, String>(1)?, "title": r.get::<_, String>(2)?,
            "status": r.get::<_, String>(3)?, "count": r.get::<_, i64>(4)?, "first_seen": r.get::<_, i64>(5)?,
            "last_seen": r.get::<_, i64>(6)?, "hosts": r.get::<_, Option<String>>(7)?, "repos": r.get::<_, Option<String>>(8)?}))
    })?;
    Ok(Value::Array(rows.collect::<Result<_, _>>()?))
}

/// Every problem report, newest first, with the device it came from.
pub fn log(c: &Connection, host: Option<&str>, limit: i64) -> rusqlite::Result<Value> {
    let mut st = c.prepare(
        "SELECT o.issue_id, o.at, o.host, o.agent, o.thread, o.repo, o.detail, o.workaround, i.kind, i.title, i.status, o.model, o.effort, o.branch, o.worktree, o.pr
         FROM occurrences o JOIN issues i ON i.id = o.issue_id
         WHERE i.kind<>'suggestion' AND (?1 IS NULL OR o.host = ?1) ORDER BY o.at DESC, o.id DESC LIMIT ?2",
    )?;
    let rows = st.query_map(params![host, limit.clamp(1, 1000)], |r| {
        let o = |i| r.get::<_, Option<String>>(i);
        Ok(json!({"id": r.get::<_, i64>(0)?, "at": r.get::<_, i64>(1)?, "host": o(2)?, "agent": o(3)?,
            "thread": o(4)?, "repo": o(5)?, "detail": o(6)?, "workaround": o(7)?,
            "kind": r.get::<_, String>(8)?, "title": r.get::<_, String>(9)?, "status": r.get::<_, String>(10)?,
            "model": o(11)?, "effort": o(12)?, "branch": o(13)?, "worktree": o(14)?, "pr": o(15)?}))
    })?;
    Ok(Value::Array(rows.collect::<Result<_, _>>()?))
}

pub fn show(c: &Connection, id: i64) -> RouteRes {
    let issue = c
        .query_row(
            "SELECT kind, title, status, count, first_seen, last_seen, resolution, acknowledgement FROM issues WHERE id=?1",
            [id],
            |r| {
                Ok(json!({"id": id, "kind": r.get::<_, String>(0)?, "title": r.get::<_, String>(1)?,
                    "status": r.get::<_, String>(2)?, "count": r.get::<_, i64>(3)?, "first_seen": r.get::<_, i64>(4)?,
                    "last_seen": r.get::<_, i64>(5)?, "resolution": r.get::<_, Option<String>>(6)?, "acknowledgement": r.get::<_, Option<String>>(7)?}))
            },
        )
        .optional()
        .map_err(bad)?
        .ok_or((404, "no such issue".to_string()))?;
    let mut st = c
        .prepare("SELECT at, host, agent, thread, cwd, repo, detail, workaround, model, effort, branch, worktree, pr FROM occurrences WHERE issue_id=?1 ORDER BY at DESC LIMIT 50")
        .map_err(bad)?;
    let occ = st
        .query_map([id], |r| {
            Ok(json!({"at": r.get::<_, i64>(0)?, "host": r.get::<_, Option<String>>(1)?, "agent": r.get::<_, Option<String>>(2)?,
                "thread": r.get::<_, Option<String>>(3)?, "cwd": r.get::<_, Option<String>>(4)?, "repo": r.get::<_, Option<String>>(5)?,
                "detail": r.get::<_, Option<String>>(6)?, "workaround": r.get::<_, Option<String>>(7)?,
                "model": r.get::<_, Option<String>>(8)?, "effort": r.get::<_, Option<String>>(9)?, "branch": r.get::<_, Option<String>>(10)?,
                "worktree": r.get::<_, Option<String>>(11)?, "pr": r.get::<_, Option<String>>(12)?}))
        })
        .map_err(bad)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(bad)?;
    let mut issue = issue;
    issue["occurrences"] = Value::Array(occ);
    Ok(issue)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acknowledged_issue_is_searchable_and_reopens_on_recurrence() {
        let c = open(":memory:").unwrap();
        let occurrence = json!({"title":"Android launcher stalled","kind":"setup"});
        let id = report(&c, &occurrence).unwrap()["id"].as_i64().unwrap();
        acknowledge(&c, id, "Checking launcher ownership").unwrap();
        assert_eq!(list(&c, &Filter::default()).unwrap(), json!([]));
        assert_eq!(list(&c, &Filter { status: Some("all".into()), search: Some("ownership".into()), ..Default::default() }).unwrap()[0]["id"], id);
        assert_eq!(show(&c, id).unwrap()["status"], "acknowledged");
        assert_eq!(report(&c, &occurrence).unwrap()["id"], id);
        let reopened = show(&c, id).unwrap();
        assert_eq!(reopened["status"], "open");
        assert_eq!(reopened["count"], 2);
        assert_eq!(reopened["acknowledgement"], "Checking launcher ownership");
    }

    #[test]
    fn same_problem_dedupes_and_resolved_reopens_fresh() {
        let c = open(":memory:").unwrap();
        let a = report(
            &c,
            &json!({"title": "disk full 97% on /", "kind": "disk", "host": "gpu"}),
        )
        .unwrap();
        let b = report(
            &c,
            &json!({"title": "Disk full 99% on /", "kind": "disk", "host": "homebot"}),
        )
        .unwrap();
        assert_eq!(a["id"], b["id"]);
        assert_eq!(b["count"], 2);
        assert_eq!(b["new"], false);
        let l = list(&c, &Filter { host: Some("homebot".into()), ..Default::default() }).unwrap();
        assert_eq!(l.as_array().unwrap().len(), 1);
        assert_eq!(l[0]["hosts"], "gpu,homebot");
        c.execute("UPDATE issues SET status='resolved'", [])
            .unwrap();
        let d = report(&c, &json!({"title": "disk full 90% on /", "kind": "disk"})).unwrap();
        assert_ne!(d["id"], a["id"]);
        assert_eq!(
            show(&c, a["id"].as_i64().unwrap()).unwrap()["occurrences"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let feed = log(&c, None, 10).unwrap();
        assert_eq!(feed.as_array().unwrap().len(), 3);
        assert_eq!(log(&c, Some("gpu"), 10).unwrap()[0]["host"], "gpu");
    }

    #[test]
    fn similar_reports_match_only_a_unique_open_issue() {
        let c = open(":memory:").unwrap();
        let first = report(
            &c,
            &json!({"kind":"network", "title":"cargo registry download timeout"}),
        )
        .unwrap();
        let second = report(
            &c,
            &json!({"kind":"network", "title":"cargo registry download timed out"}),
        )
        .unwrap();
        assert_eq!(first["id"], second["id"]);
        let other = report(
            &c,
            &json!({"kind":"network", "title":"cargo registry authentication denied"}),
        )
        .unwrap();
        assert_ne!(first["id"], other["id"]);
        let different_kind = report(
            &c,
            &json!({"kind":"tool", "title":"cargo registry download timed out"}),
        )
        .unwrap();
        assert_ne!(first["id"], different_kind["id"]);
    }

    #[test]
    fn suggestions_stay_apart_from_problems_and_merge_per_repo() {
        let c = open(":memory:").unwrap();
        let idea = |repo: &str| json!({"kind":"suggestion", "title":"Cache the persona seed between runs", "repo":repo});
        let first = report(&c, &idea("acme/app")).unwrap();
        assert_eq!(report(&c, &idea("acme/app")).unwrap()["id"], first["id"]);
        let reworded = json!({"kind":"suggestion", "title":"cache persona seed between the runs", "repo":"acme/app"});
        assert_eq!(report(&c, &reworded).unwrap()["id"], first["id"]);
        assert_ne!(report(&c, &idea("acme/other")).unwrap()["id"], first["id"]);
        let problem = report(&c, &json!({"kind":"tool", "title":"Cache the persona seed between runs", "repo":"acme/app"})).unwrap();

        let problems = list(&c, &Filter { status: Some("all".into()), ..Default::default() }).unwrap();
        assert_eq!(problems.as_array().unwrap().len(), 1);
        assert_eq!(problems[0]["id"], problem["id"]);
        assert_eq!(log(&c, None, 10).unwrap().as_array().unwrap().len(), 1);
        for repo in ["acme/app", "App"] {
            let ideas = list(&c, &Filter { suggestions: true, repo: Some(repo.into()), ..Default::default() }).unwrap();
            assert_eq!(ideas.as_array().unwrap().len(), 1);
            assert_eq!(ideas[0]["id"], first["id"]);
            assert_eq!(ideas[0]["repos"], "acme/app");
        }
    }

    #[test]
    fn repeated_suggestion_keeps_its_decision() {
        let c = open(":memory:").unwrap();
        let idea = json!({"kind":"suggestion", "title":"Split the settings page"});
        let id = report(&c, &idea).unwrap()["id"].as_i64().unwrap();
        judge(&c, id, "declined", Some("Rewrite planned")).unwrap();
        let again = report(&c, &idea).unwrap();
        assert_eq!((&again["id"], &again["count"], &again["status"]), (&json!(id), &json!(2), &json!("declined")));
        assert_eq!(list(&c, &Filter { suggestions: true, ..Default::default() }).unwrap(), json!([]));
        assert_eq!(show(&c, id).unwrap()["acknowledgement"], "Rewrite planned");
        judge(&c, id, "accepted", None).unwrap();
        assert_eq!(report(&c, &idea).unwrap()["status"], "accepted");
        assert!(acknowledge(&c, id, "not a problem").is_err());

        let problem = report(&c, &json!({"kind":"tool", "title":"missing compiler"})).unwrap();
        assert!(judge(&c, problem["id"].as_i64().unwrap(), "accepted", None).is_err());
    }

    #[test]
    fn viewer_access_is_limited_to_viewer_routes_and_header() {
        assert!(viewer_allowed(&Method::Get, "/ui/issues", true));
        assert!(!viewer_allowed(&Method::Post, "/ui/issues/1/resolve", true));
        assert!(!viewer_allowed(&Method::Get, "/ui/issues", false));
        assert!(!viewer_allowed(&Method::Post, "/ui/report", true));
        assert!(!viewer_allowed(&Method::Get, "/issues", true));
    }

    #[test]
    fn decode_query() {
        assert_eq!(decode("a%20b+c%2F"), "a b c/");
        assert_eq!(decode("100%"), "100%");
    }

    #[test]
    fn optional_runtime_and_checkout_attribution_is_returned() {
        let c = open(":memory:").unwrap();
        let report = report(&c, &json!({"title":"missing compiler", "kind":"tool", "model":"gpt-6-luna", "effort":"low",
            "branch":"feat/fix", "worktree":"/work/fix", "pr":"https://github.com/acme/repo/pull/42"})).unwrap();
        let log = log(&c, None, 10).unwrap();
        assert_eq!(log[0]["model"], "gpt-6-luna");
        assert_eq!(log[0]["effort"], "low");
        assert_eq!(log[0]["branch"], "feat/fix");
        assert_eq!(log[0]["worktree"], "/work/fix");
        assert_eq!(log[0]["pr"], "https://github.com/acme/repo/pull/42");
        assert_eq!(
            show(&c, report["id"].as_i64().unwrap()).unwrap()["occurrences"][0]["model"],
            "gpt-6-luna"
        );
    }

    #[test]
    fn opening_legacy_database_adds_optional_columns() {
        let db = std::env::temp_dir().join(format!("snag-legacy-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&db);
        let c = Connection::open(&db).unwrap();
        c.execute_batch("CREATE TABLE issues(id INTEGER PRIMARY KEY, fingerprint TEXT NOT NULL, kind TEXT NOT NULL, title TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'open', count INTEGER NOT NULL DEFAULT 1, first_seen INTEGER NOT NULL, last_seen INTEGER NOT NULL, resolved_at INTEGER, resolution TEXT); CREATE TABLE occurrences(id INTEGER PRIMARY KEY, issue_id INTEGER NOT NULL REFERENCES issues(id), at INTEGER NOT NULL, host TEXT, agent TEXT, thread TEXT, cwd TEXT, repo TEXT, detail TEXT, workaround TEXT);").unwrap();
        drop(c);
        let c = open(db.to_str().unwrap()).unwrap();
        assert!(report(&c, &json!({"title":"old row client", "kind":"other"})).is_ok());
        drop(c);
        let _ = std::fs::remove_file(db);
    }
}
