//! Environment configuration for seer.

use anyhow::{bail, Result};

pub const DEFAULT_PORT: u16 = 8797;
pub const DEFAULT_PUBLIC_BASE_URL: &str = "http://192.0.2.10:8797";
pub const DEFAULT_DOCKER_PROXY_URL: &str = "http://dockerproxy:2375";
pub const DEFAULT_MAX_LINES_HARD: u64 = 2000;
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 262_144;
pub const DEFAULT_PROXY_TIMEOUT_SECONDS: u64 = 10;

#[derive(Debug, Clone)]
pub struct Config {
    pub port: u16,
    pub bind: String,
    pub public_base_url: String,
    pub token: String,
    pub docker_proxy_url: String,
    pub max_lines_hard: u64,
    pub max_output_bytes: usize,
    pub proxy_timeout_seconds: u64,
}

impl Config {
    /// Read configuration from the environment. Fails closed without a token.
    pub fn from_env() -> Result<Self> {
        let port = agent_infra_kit::cli::port(DEFAULT_PORT);
        let bind = format!("{}:{}", agent_infra_kit::cli::bind_host(), port);
        let public_base_url = agent_infra_kit::cli::public_base_url(DEFAULT_PUBLIC_BASE_URL);
        let token = agent_infra_kit::token::load_token()?;
        let docker_proxy_url = env_string("DOCKER_PROXY_URL", DEFAULT_DOCKER_PROXY_URL);
        validate_proxy_url(&docker_proxy_url)?;
        let max_lines_hard = agent_infra_kit::cli::env_or("MAX_LINES_HARD", DEFAULT_MAX_LINES_HARD);
        let max_output_bytes =
            agent_infra_kit::cli::env_or("MAX_OUTPUT_BYTES", DEFAULT_MAX_OUTPUT_BYTES);
        let proxy_timeout_seconds =
            agent_infra_kit::cli::env_or("PROXY_TIMEOUT_SECONDS", DEFAULT_PROXY_TIMEOUT_SECONDS);
        Ok(Self {
            port,
            bind,
            public_base_url,
            token,
            docker_proxy_url,
            max_lines_hard,
            max_output_bytes,
            proxy_timeout_seconds,
        })
    }
}

fn env_string(key: &str, default: &str) -> String {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default.to_string())
}

/// The Docker proxy URL must be `http://` or `https://` with a host. Anything else
/// (unix sockets, file paths, `ftp://`, a bare host) is rejected at startup.
pub fn validate_proxy_url(url: &str) -> Result<()> {
    let trimmed = url.trim();
    let rest = if let Some(rest) = trimmed.strip_prefix("http://") {
        rest
    } else if let Some(rest) = trimmed.strip_prefix("https://") {
        rest
    } else {
        bail!("DOCKER_PROXY_URL must be an http:// or https:// URL with a host: {trimmed}");
    };
    let authority = rest.split('/').next().unwrap_or("");
    let host = authority.split(':').next().unwrap_or("");
    if host.is_empty() {
        bail!("DOCKER_PROXY_URL has no host: {trimmed}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_http_and_https_with_host() {
        assert!(validate_proxy_url("http://dockerproxy:2375").is_ok());
        assert!(validate_proxy_url("http://127.0.0.1:2375").is_ok());
        assert!(validate_proxy_url("https://dockerproxy:2376").is_ok());
        assert!(validate_proxy_url("http://dockerproxy").is_ok());
    }

    #[test]
    fn rejects_other_schemes_and_missing_host() {
        assert!(validate_proxy_url("unix:///var/run/docker.sock").is_err());
        assert!(validate_proxy_url("ftp://dockerproxy:2375").is_err());
        assert!(validate_proxy_url("dockerproxy:2375").is_err());
        assert!(validate_proxy_url("http://").is_err());
        assert!(validate_proxy_url("http:///containers").is_err());
        assert!(validate_proxy_url("").is_err());
    }
}
