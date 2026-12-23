use std::path::PathBuf;

pub type Res<T = ()> = Result<T, String>;

/// Entries of this kind are ideas to judge; every other kind is a problem.
pub const SUGGESTION: &str = "suggestion";

pub fn config_dir() -> PathBuf {
    let home = || std::env::var("HOME").map(PathBuf::from).unwrap_or_default();
    if cfg!(windows) {
        PathBuf::from(std::env::var("APPDATA").unwrap_or_default()).join("snag")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/snag")
    } else {
        std::env::var("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|_| home().join(".config")).join("snag")
    }
}

fn env_or_file(name: &str) -> Option<String> {
    if let Ok(v) = std::env::var(name) {
        return Some(v);
    }
    let p = std::env::var(format!("{name}_FILE")).ok()?;
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

fn config() -> serde_json::Value {
    std::fs::read_to_string(config_dir().join("config.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn resolve_token(flag: Option<String>) -> Option<String> {
    flag.or_else(|| env_or_file("SNAG_TOKEN")).or_else(|| config()["token"].as_str().map(String::from))
}

pub fn resolve_url(flag: Option<String>) -> Option<String> {
    flag.or_else(|| env_or_file("SNAG_URL"))
        .or_else(|| config()["url"].as_str().map(String::from))
        .map(|u| u.trim_end_matches('/').to_string())
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub fn ago(ts: i64) -> String {
    let s = (now() - ts).max(0);
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m", s / 60),
        3600..=86399 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

/// Same kind + same title modulo case, numbers and spacing = same issue.
pub fn fingerprint(kind: &str, title: &str) -> String {
    let mut out = format!("{}:", kind.to_lowercase());
    let mut last_space = true;
    let mut last_digit = false;
    for c in title.to_lowercase().chars() {
        if c.is_ascii_digit() {
            if !last_digit {
                out.push('#');
            }
            last_digit = true;
            last_space = false;
            continue;
        }
        last_digit = false;
        if c.is_whitespace() || c.is_ascii_punctuation() {
            if !last_space {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(c);
            last_space = false;
        }
    }
    out.trim_end().to_string()
}

pub fn similar_title(a: &str, b: &str) -> bool {
    fn words(s: &str) -> std::collections::BTreeSet<String> {
        let normalized = fingerprint("", &s.to_lowercase().replace("timed out", "timeout"));
        normalized.split_whitespace().filter(|w| w.len() > 2 && !matches!(*w,
            "the" | "and" | "for" | "with" | "from" | "this" | "that" | "when" | "was" | "are" | "failed" | "failure" | "error"))
            .map(|w| w.to_string()).collect()
    }
    let (a, b) = (words(a), words(b));
    let common = a.intersection(&b).count();
    common >= 3 && common * 5 >= a.len().max(b.len()) * 4
}

const SECRET_PREFIXES: &[&str] = &[
    "ghp_", "gho_", "ghs_", "ghu_", "github_pat_", "sk-", "xoxb-", "xoxp-", "AKIA", "AIza", "glpat-", "eyJ",
];
const SECRET_KEYS: &[&str] = &["token", "secret", "password", "passwd", "apikey", "api_key", "authorization"];

/// Best-effort masking of credentials before anything leaves the machine.
pub fn redact(s: &str) -> String {
    let mut out = Vec::new();
    let mut mask_next = false;
    for word in s.split(' ') {
        let lower = word.to_lowercase();
        if mask_next {
            out.push("[redacted]".to_string());
            mask_next = false;
            continue;
        }
        if lower == "bearer" || lower == "basic" {
            out.push(word.to_string());
            mask_next = true;
            continue;
        }
        if let Some((k, v)) = word.split_once(['=', ':']) {
            if !v.is_empty() && SECRET_KEYS.iter().any(|s| k.to_lowercase().contains(s)) {
                out.push(format!("{k}=[redacted]"));
                continue;
            }
        }
        let bare = word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-');
        if SECRET_PREFIXES.iter().any(|p| bare.starts_with(p) && bare.len() >= p.len() + 12) {
            out.push(word.replace(bare, "[redacted]"));
            continue;
        }
        out.push(word.to_string());
    }
    out.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_ignores_numbers_case_punctuation() {
        assert_eq!(fingerprint("disk", "Disk full: 98% on /nix"), fingerprint("DISK", "disk full  99% on /nix!"));
        assert_ne!(fingerprint("disk", "disk full"), fingerprint("tool", "disk full"));
    }

    #[test]
    fn similarity_requires_substantial_shared_terms() {
        assert!(similar_title("cargo registry download timeout", "cargo registry download timed out"));
        assert!(!similar_title("cargo registry download timeout", "cargo registry authentication denied"));
        assert!(!similar_title("disk full", "disk full on gpu"));
    }

    #[test]
    fn redact_masks_secrets() {
        let r = redact("curl -H Authorization: Bearer abc123 token=hunter2 ghp_aaaaaaaaaaaaaaaaaaaa ok");
        assert!(!r.contains("abc123") && !r.contains("hunter2") && !r.contains("ghp_aaaa"), "{r}");
        assert!(r.ends_with("ok"));
    }
}
