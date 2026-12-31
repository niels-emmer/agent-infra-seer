use anyhow::{anyhow, Result};
use clap::{Parser, Subcommand};
use seer::app::{build_router, build_state};
use seer::config::Config;
use std::time::Duration;

#[derive(Parser)]
#[command(
    name = "seer",
    version,
    about = "Read-only container log query for agents — tail, grep and search Docker logs"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the HTTP + MCP server (default).
    Serve,
    /// Probe the local health endpoint (container healthcheck).
    Healthcheck,
    /// Print the version.
    Version,
    /// List containers whose logs seer can read.
    List {
        #[arg(long)]
        include_stopped: bool,
        #[arg(long)]
        base_url: Option<String>,
    },
    /// Tail a container's logs.
    Tail {
        container: String,
        #[arg(long)]
        lines: Option<u64>,
        #[arg(long)]
        since: Option<u64>,
        #[arg(long)]
        grep: Option<String>,
        #[arg(long)]
        no_ignore_case: bool,
        #[arg(long)]
        base_url: Option<String>,
    },
    /// Regex-search a container's logs.
    Search {
        container: String,
        pattern: String,
        #[arg(long)]
        since: Option<u64>,
        #[arg(long)]
        limit: Option<u64>,
        #[arg(long)]
        no_ignore_case: bool,
        #[arg(long)]
        base_url: Option<String>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    agent_infra_kit::cli::init_logging("seer=info,tower_http=warn");
    let cli = Cli::parse();
    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => serve(Config::from_env()?).await,
        Command::Healthcheck => {
            let port = agent_infra_kit::cli::port(seer::config::DEFAULT_PORT);
            agent_infra_kit::cli::healthcheck(port)
        }
        Command::Version => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Command::List {
            include_stopped,
            base_url,
        } => api_call(
            "GET",
            &format!(
                "{}/v1/sources?include_stopped={}",
                base(base_url),
                include_stopped
            ),
        ),
        Command::Tail {
            container,
            lines,
            since,
            grep,
            no_ignore_case,
            base_url,
        } => {
            let mut query = vec![format!("container={}", percent_encode(&container))];
            if let Some(lines) = lines {
                query.push(format!("lines={lines}"));
            }
            if let Some(since) = since {
                query.push(format!("since_seconds={since}"));
            }
            if let Some(grep) = grep {
                query.push(format!("grep={}", percent_encode(&grep)));
            }
            if no_ignore_case {
                query.push("ignore_case=false".to_string());
            }
            api_call(
                "GET",
                &format!("{}/v1/logs?{}", base(base_url), query.join("&")),
            )
        }
        Command::Search {
            container,
            pattern,
            since,
            limit,
            no_ignore_case,
            base_url,
        } => {
            let mut query = vec![
                format!("container={}", percent_encode(&container)),
                format!("pattern={}", percent_encode(&pattern)),
            ];
            if let Some(since) = since {
                query.push(format!("since_seconds={since}"));
            }
            if let Some(limit) = limit {
                query.push(format!("limit={limit}"));
            }
            if no_ignore_case {
                query.push("ignore_case=false".to_string());
            }
            api_call(
                "GET",
                &format!("{}/v1/search?{}", base(base_url), query.join("&")),
            )
        }
    }
}

fn base(flag: Option<String>) -> String {
    flag.or_else(|| std::env::var("SEER_BASE_URL").ok())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            format!(
                "http://127.0.0.1:{}",
                agent_infra_kit::cli::port(seer::config::DEFAULT_PORT)
            )
        })
}

fn api_call(method: &str, url: &str) -> Result<()> {
    let token = agent_infra_kit::token::load_token()?;
    let resp = agent_infra_kit::simple_http::request(method, url, Some(&token), None)
        .map_err(|e| anyhow!("request failed: {e}"))?;
    println!(
        "{}",
        serde_json::to_string_pretty(&resp.body).unwrap_or(resp.text.clone())
    );
    if !(200..300).contains(&resp.status) {
        anyhow::bail!("HTTP {}", resp.status);
    }
    Ok(())
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

async fn serve(cfg: Config) -> Result<()> {
    let state = build_state(
        cfg.docker_proxy_url.clone(),
        cfg.token.clone(),
        &cfg.public_base_url,
        cfg.max_lines_hard,
        cfg.max_output_bytes,
        Duration::from_secs(cfg.proxy_timeout_seconds),
    );
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind(&cfg.bind).await?;
    tracing::info!(bind = %cfg.bind, proxy = %cfg.docker_proxy_url, "seer listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(agent_infra_kit::http::shutdown_signal())
        .await?;
    Ok(())
}
