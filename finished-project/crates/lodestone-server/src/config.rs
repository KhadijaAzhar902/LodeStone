//! Settings from environment variables.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use lodestone_core::Fsync;

#[derive(Debug, Clone, PartialEq)]
pub enum Role {
    /// Accepts reads and writes; followers copy its log.
    Leader,
    /// Read-only copy of a leader, kept up to date by pulling its log.
    Follower { leader: String },
    /// Stateless front for several shards: spreads points by id and merges search results.
    Router { shards: Vec<String> },
}

#[derive(Debug, Clone)]
pub struct Config {
    pub listen: SocketAddr,
    pub data_dir: PathBuf,
    pub role: Role,
    pub fsync: Fsync,
    pub fsync_interval: Duration,
    pub snapshot_wal_bytes: u64,
    pub replication_interval: Duration,
    pub api_key: Option<String>,
    pub max_body_bytes: usize,
    pub log_json: bool,
}

fn parse<T: std::str::FromStr>(vars: &HashMap<String, String>, key: &str, default: T) -> Result<T, String> {
    match vars.get(key).map(|v| v.trim()).filter(|v| !v.is_empty()) {
        None => Ok(default),
        Some(v) => v.parse().map_err(|_| format!("{key}={v:?} is not valid")),
    }
}

fn url(key: &str, v: &str) -> Result<String, String> {
    let v = v.trim().trim_end_matches('/');
    if v.starts_with("http://") || v.starts_with("https://") {
        Ok(v.to_string())
    } else {
        Err(format!("{key}: {v:?} must start with http:// or https://"))
    }
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        Self::from_vars(&std::env::vars().collect())
    }

    pub fn from_vars(vars: &HashMap<String, String>) -> Result<Self, String> {
        let get = |k: &str| vars.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());
        let role = match get("LODESTONE_ROLE").unwrap_or("leader") {
            "leader" => Role::Leader,
            "follower" => {
                let leader = get("LODESTONE_LEADER_URL")
                    .ok_or("LODESTONE_ROLE=follower needs LODESTONE_LEADER_URL")?;
                Role::Follower { leader: url("LODESTONE_LEADER_URL", leader)? }
            }
            "router" => {
                let list = get("LODESTONE_SHARDS").ok_or("LODESTONE_ROLE=router needs LODESTONE_SHARDS")?;
                let shards = list
                    .split(',')
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| url("LODESTONE_SHARDS", s))
                    .collect::<Result<Vec<_>, _>>()?;
                if shards.is_empty() {
                    return Err("LODESTONE_SHARDS lists no shards".into());
                }
                Role::Router { shards }
            }
            other => return Err(format!("LODESTONE_ROLE={other:?}: use leader, follower or router")),
        };
        let fsync = match get("LODESTONE_FSYNC").unwrap_or("always") {
            "always" => Fsync::Always,
            "periodic" => Fsync::Periodic,
            other => return Err(format!("LODESTONE_FSYNC={other:?}: use always or periodic")),
        };
        let log_json = match get("LODESTONE_LOG_FORMAT").unwrap_or("text") {
            "text" => false,
            "json" => true,
            other => return Err(format!("LODESTONE_LOG_FORMAT={other:?}: use text or json")),
        };
        let interval = |key: &str, default_ms: u64| -> Result<Duration, String> {
            let ms: u64 = parse(vars, key, default_ms)?;
            if ms == 0 {
                return Err(format!("{key} must be more than 0"));
            }
            Ok(Duration::from_millis(ms))
        };
        Ok(Self {
            listen: parse(vars, "LODESTONE_LISTEN", SocketAddr::from(([0, 0, 0, 0], 7700)))?,
            data_dir: PathBuf::from(get("LODESTONE_DATA_DIR").unwrap_or("./data")),
            role,
            fsync,
            fsync_interval: interval("LODESTONE_FSYNC_INTERVAL_MS", 200)?,
            snapshot_wal_bytes: parse::<u64>(vars, "LODESTONE_SNAPSHOT_WAL_MB", 64)?.max(1) << 20,
            replication_interval: interval("LODESTONE_REPLICATION_INTERVAL_MS", 250)?,
            api_key: get("LODESTONE_API_KEY").map(str::to_string),
            max_body_bytes: parse::<usize>(vars, "LODESTONE_MAX_BODY_MB", 64)?.max(1) << 20,
            log_json,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn defaults() {
        let c = Config::from_vars(&vars(&[])).unwrap();
        assert_eq!(c.listen.port(), 7700);
        assert_eq!(c.role, Role::Leader);
        assert_eq!(c.fsync, Fsync::Always);
        assert_eq!(c.snapshot_wal_bytes, 64 << 20);
        assert!(c.api_key.is_none());
    }

    #[test]
    fn roles() {
        let c = Config::from_vars(&vars(&[
            ("LODESTONE_ROLE", "follower"),
            ("LODESTONE_LEADER_URL", "http://leader:7700/"),
        ]))
        .unwrap();
        assert_eq!(c.role, Role::Follower { leader: "http://leader:7700".into() });
        let c = Config::from_vars(&vars(&[
            ("LODESTONE_ROLE", "router"),
            ("LODESTONE_SHARDS", "http://a, http://b,"),
        ]))
        .unwrap();
        assert_eq!(c.role, Role::Router { shards: vec!["http://a".into(), "http://b".into()] });
    }

    #[test]
    fn errors_name_the_variable() {
        for (pairs, expected) in [
            (vec![("LODESTONE_ROLE", "follower")], "LODESTONE_LEADER_URL"),
            (vec![("LODESTONE_ROLE", "router"), ("LODESTONE_SHARDS", "a:1")], "http://"),
            (vec![("LODESTONE_ROLE", "boss")], "LODESTONE_ROLE"),
            (vec![("LODESTONE_FSYNC", "never")], "LODESTONE_FSYNC"),
            (vec![("LODESTONE_LISTEN", "nowhere")], "LODESTONE_LISTEN"),
            (vec![("LODESTONE_LOG_FORMAT", "xml")], "LODESTONE_LOG_FORMAT"),
            (vec![("LODESTONE_FSYNC_INTERVAL_MS", "0")], "more than 0"),
        ] {
            let e = Config::from_vars(&vars(&pairs)).unwrap_err();
            assert!(e.contains(expected), "{e}");
        }
    }
}
