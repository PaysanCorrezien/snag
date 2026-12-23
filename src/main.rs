mod attribution;
mod client;
mod server;
mod util;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "snag", version, about = "Record environment issues agents hit and improvements they suggest, in one central fleet log")]
struct Cli {
    #[arg(long, global = true, help = "Server URL (or SNAG_URL)")]
    url: Option<String>,
    #[arg(long, global = true, help = "API token (or SNAG_TOKEN / SNAG_TOKEN_FILE)")]
    token: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Report an issue you hit or worked around. Never fails: queues locally if the server is down.
    Report {
        title: String,
        #[arg(short, long, default_value = "other", help = "disk|tool|setup|data|network|auth|docs|other")]
        kind: String,
        #[arg(short, long, help = "What happened (error text, command)")]
        detail: Option<String>,
        #[arg(short, long, help = "How you worked around it")]
        workaround: Option<String>,
    },
    /// Suggest a project improvement you came across. Never fails: queues locally if the server is down.
    Suggest {
        title: String,
        #[arg(short, long, help = "Why it helps, and where in the code")]
        detail: Option<String>,
    },
    /// List open problems, or suggestions waiting for a decision, most recent first
    Ls(client::LsArgs),
    /// Feed of recent reports with the device, agent and thread each came from
    Log {
        #[arg(long)]
        host: Option<String>,
        #[arg(short = 'n', long, default_value_t = 30)]
        limit: u32,
        #[arg(long)]
        json: bool,
    },
    /// Show one issue with every occurrence
    Show {
        id: i64,
        #[arg(long)]
        json: bool,
    },
    /// Acknowledge an issue and keep it searchable
    Ack {
        id: i64,
        #[arg(short, long)]
        message: String,
    },
    /// Accept a suggestion as worth doing
    Accept {
        id: i64,
        #[arg(short, long, help = "Why")]
        message: Option<String>,
    },
    /// Decline a suggestion; repeats are counted on it without reopening it
    Decline {
        id: i64,
        #[arg(short, long, help = "Why")]
        message: Option<String>,
    },
    /// Mark an issue fixed, or a suggestion done
    Resolve {
        id: i64,
        #[arg(short, long)]
        message: Option<String>,
    },
    /// Save server URL and token for this machine
    Login { url: String, #[arg(long)] token: String },
    /// Run the central server
    Serve {
        #[arg(long, default_value = "127.0.0.1:8377")]
        listen: String,
        #[arg(long, default_value = "snag.db")]
        db: String,
    },
}

fn main() {
    let cli = Cli::parse();
    let res = match cli.cmd {
        Cmd::Serve { listen, db } => match util::resolve_token(cli.token) {
            Some(t) => server::serve(&listen, &db, &t),
            None => Err("serve needs --token, SNAG_TOKEN or SNAG_TOKEN_FILE".into()),
        },
        Cmd::Login { url, token } => client::login(&url, &token),
        Cmd::Report { title, kind, detail, workaround } => {
            client::report(cli.url, cli.token, title, kind, detail, workaround);
            Ok(())
        }
        Cmd::Suggest { title, detail } => {
            client::report(cli.url, cli.token, title, util::SUGGESTION.into(), detail, None);
            Ok(())
        }
        Cmd::Ls(args) => client::ls(cli.url, cli.token, args),
        Cmd::Log { host, limit, json } => client::log(cli.url, cli.token, host, limit, json),
        Cmd::Show { id, json } => client::show(cli.url, cli.token, id, json),
        Cmd::Ack { id, message } => client::acknowledge(cli.url, cli.token, id, message),
        Cmd::Accept { id, message } => client::judge(cli.url, cli.token, id, "accept", message),
        Cmd::Decline { id, message } => client::judge(cli.url, cli.token, id, "decline", message),
        Cmd::Resolve { id, message } => client::resolve(cli.url, cli.token, id, message),
    };
    if let Err(e) = res {
        eprintln!("snag: {e}");
        std::process::exit(1);
    }
}
