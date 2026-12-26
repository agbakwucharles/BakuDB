//! Connection profiles and database URLs.

use crate::{
    error::{Error, Result},
    model::Engine,
};
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use zeroize::Zeroizing;

pub type Secret = Zeroizing<String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TlsMode {
    /// Certificate and host name are checked.
    #[default]
    Verify,
    /// The certificate is checked, the host name is not.
    VerifyCa,
    /// Encrypted, but anyone could be on the other side.
    Require,
    /// Encrypted if the server offers it, without a check.
    Prefer,
    Disable,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TlsConfig {
    pub mode: TlsMode,
    pub ca_file: Option<String>,
    pub cert_file: Option<String>,
    pub key_file: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SshAuth {
    #[default]
    Agent,
    Key,
    Password,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SshConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: SshAuth,
    pub key_file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub engine: Engine,
    pub host: String,
    pub port: u16,
    /// Directory of a PostgreSQL socket, or the path of a MySQL or Redis socket
    pub socket: Option<String>,
    /// Database name, or its number in Redis
    pub database: String,
    pub username: String,
    /// SQLite database file
    pub file: String,
    pub tls: TlsConfig,
    pub ssh: Option<SshConfig>,
    pub read_only: bool,
    pub connect_timeout_secs: u64,
    /// 0 means no limit
    pub query_timeout_secs: u64,
    /// Limits browsing connections and, separately, editor tabs.
    pub max_connections: usize,
    /// MongoDB: authentication database and other URI options
    pub options: String,
    pub group_id: Option<String>,
    pub favorite: bool,
    /// `production` asks for more care in the interface.
    pub environment: String,
    pub notes: String,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            engine: Engine::Postgres,
            host: "localhost".into(),
            port: 5432,
            socket: None,
            database: String::new(),
            username: String::new(),
            file: String::new(),
            tls: TlsConfig::default(),
            ssh: None,
            read_only: false,
            connect_timeout_secs: 15,
            query_timeout_secs: 0,
            max_connections: 5,
            options: String::new(),
            group_id: None,
            favorite: false,
            environment: String::new(),
            notes: String::new(),
        }
    }
}

pub fn is_loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|a| a.is_loopback())
}

pub fn expand_home(path: &str) -> PathBuf {
    match path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        Some(rest) => std::env::home_dir().unwrap_or_default().join(rest),
        None => PathBuf::from(path),
    }
}

fn blank(s: &mut Option<String>) {
    if s.as_deref().is_some_and(|v| v.trim().is_empty()) {
        *s = None;
    }
}

impl Profile {
    /// Cleans up what the form sent and refuses what cannot work.
    pub fn check(mut self) -> Result<Self> {
        for s in [&mut self.socket, &mut self.tls.ca_file, &mut self.tls.cert_file, &mut self.tls.key_file, &mut self.group_id] {
            blank(s);
        }
        self.host = self.host.trim().trim_start_matches('[').trim_end_matches(']').to_string();
        self.name = self.name.trim().to_string();
        self.max_connections = self.max_connections.clamp(1, 20);
        self.connect_timeout_secs = self.connect_timeout_secs.clamp(1, 300);
        self.query_timeout_secs = self.query_timeout_secs.min(86_400);
        if self.engine == Engine::Sqlite {
            if self.file.trim().is_empty() {
                return Err(Error::invalid("Choose a database file."));
            }
            self.ssh = None;
        } else if self.socket.is_none() {
            if self.host.is_empty() || self.host.contains(|c: char| c.is_whitespace() || matches!(c, '/' | '@' | '?' | '#')) {
                return Err(Error::invalid("Enter a valid host name or IP address."));
            }
            // A record that names several servers has no port.
            if self.port == 0 && !self.is_srv() {
                return Err(Error::invalid("Enter a port between 1 and 65535."));
            }
        }
        if self.tls.cert_file.is_some() != self.tls.key_file.is_some() {
            return Err(Error::invalid("A client certificate needs both the certificate file and the key file."));
        }
        if let Some(ssh) = &mut self.ssh {
            blank(&mut ssh.key_file);
            ssh.host = ssh.host.trim().to_string();
            if self.socket.is_some() {
                return Err(Error::invalid("A socket on this computer cannot be reached through an SSH tunnel."));
            }
            if ssh.host.is_empty() || ssh.username.trim().is_empty() || ssh.port == 0 {
                return Err(Error::invalid("The SSH tunnel needs a host, a port and a user name."));
            }
            if ssh.auth == SshAuth::Key && ssh.key_file.is_none() {
                return Err(Error::invalid("Choose the private key for the SSH tunnel."));
            }
        }
        if self.name.is_empty() {
            self.name = self.target();
        }
        Ok(self)
    }

    pub fn is_srv(&self) -> bool {
        self.engine == Engine::Mongodb && self.options.split('&').any(|o| o == "srv=true")
    }

    /// Where it leads to, without the user name
    pub fn target(&self) -> String {
        if self.engine == Engine::Sqlite {
            return PathBuf::from(&self.file).file_name().map_or(self.file.clone(), |n| n.to_string_lossy().into_owned());
        }
        let host = self.socket.clone().unwrap_or_else(|| self.host.clone());
        if self.database.is_empty() { host } else { format!("{}@{host}", self.database) }
    }

    /// Reads the URLs that database providers hand out. The password is returned separately.
    pub fn from_url(input: &str) -> Result<(Self, Option<Secret>)> {
        let input = input.trim().trim_matches(['"', '\'']);
        let bad = |m: &str| Error::invalid(format!("This is not a usable database URL. {m}"));
        let (scheme, rest) = input.split_once(':').ok_or_else(|| bad("It should start with, for example, postgresql://"))?;
        let mut p = Profile::default();
        let mut srv = false;
        let mut force_tls = false;
        p.engine = match scheme.to_ascii_lowercase().as_str() {
            "postgres" | "postgresql" => Engine::Postgres,
            "mysql" => Engine::Mysql,
            "mariadb" => Engine::Mariadb,
            "redis" => Engine::Redis,
            "rediss" => {
                force_tls = true;
                Engine::Redis
            }
            "mongodb" => Engine::Mongodb,
            "mongodb+srv" => {
                (srv, force_tls) = (true, true);
                Engine::Mongodb
            }
            "sqlite" | "file" => {
                let path = rest.strip_prefix("//").unwrap_or(rest).split('?').next().unwrap_or("");
                p.engine = Engine::Sqlite;
                p.file = percent_decode_str(path).decode_utf8_lossy().into_owned();
                p.tls.mode = TlsMode::Disable;
                return p.check().map(|p| (p, None));
            }
            other => return Err(bad(&format!("“{other}” is not a supported database."))),
        };
        p.port = p.engine.default_port();
        let rest = rest.strip_prefix("//").ok_or_else(|| bad("The part after the colon should start with //"))?;
        let (main, query) = rest.split_once('?').unwrap_or((rest, ""));
        // Passwords pasted without encoding may contain @ or /, so the last @ is the separator.
        let (user_info, host_path) = main.rsplit_once('@').map_or((None, main), |(u, h)| (Some(u), h));
        let (hosts, path) = host_path.split_once('/').unwrap_or((host_path, ""));
        let decode = |s: &str| percent_decode_str(s).decode_utf8_lossy().into_owned();
        let mut password = None;
        if let Some(u) = user_info {
            let (name, pass) = u.split_once(':').map_or((u, None), |(a, b)| (a, Some(b)));
            p.username = decode(name);
            password = pass.filter(|p| !p.is_empty()).map(|p| Zeroizing::new(decode(p)));
        }
        if hosts.contains(',') {
            return Err(bad("Several hosts in one URL are not supported. Use the address of one server."));
        }
        let (host, port) = match hosts.strip_prefix('[').and_then(|h| h.split_once(']')) {
            Some((h, rest)) => (h.to_string(), rest.strip_prefix(':')),
            None => hosts.split_once(':').map_or((hosts.to_string(), None), |(h, p)| (h.to_string(), Some(p))),
        };
        p.host = if host.is_empty() { "localhost".into() } else { decode(&host) };
        if let Some(port) = port.filter(|p| !p.is_empty()) {
            p.port = port.parse().map_err(|_| bad("The port is not a number."))?;
        }
        p.database = decode(path);
        if p.engine == Engine::Postgres && p.host.starts_with('/') {
            p.socket = Some(std::mem::replace(&mut p.host, "localhost".into()));
        }
        p.tls.mode = if force_tls || !is_loopback(&p.host) { TlsMode::Verify } else { TlsMode::Prefer };
        let mut options = Vec::new();
        for pair in query.split('&').filter(|q| !q.is_empty()) {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            let v = decode(v);
            match k.to_ascii_lowercase().as_str() {
                "sslmode" | "ssl-mode" | "ssl_mode" => {
                    p.tls.mode = match v.to_ascii_lowercase().as_str() {
                        "disable" | "disabled" => TlsMode::Disable,
                        "allow" | "prefer" | "preferred" => p.tls.mode,
                        "verify-ca" | "verify_ca" => TlsMode::VerifyCa,
                        // Providers write `require` for servers with a valid certificate. Checking it is the safe reading.
                        _ => TlsMode::Verify,
                    }
                }
                "tls" | "ssl" | "ssl-accept" => p.tls.mode = if v == "false" { TlsMode::Disable } else { TlsMode::Verify },
                "sslrootcert" | "tlscafile" if v != "system" => p.tls.ca_file = Some(v),
                "sslcert" => p.tls.cert_file = Some(v),
                "sslkey" => p.tls.key_file = Some(v),
                "host" if p.engine == Engine::Postgres && v.starts_with('/') => p.socket = Some(v),
                "socket" => p.socket = Some(v),
                "user" => p.username = v,
                "password" => password = Some(Zeroizing::new(v)),
                "connect_timeout" => p.connect_timeout_secs = v.parse().unwrap_or(15),
                _ if p.engine == Engine::Mongodb => options.push(pair.to_string()),
                _ => {}
            }
        }
        if srv {
            p.port = 0;
            options.push("srv=true".into());
        }
        p.options = options.join("&");
        p.check().map(|p| (p, password))
    }

    /// A URL with a placeholder instead of the password
    pub fn url_template(&self) -> String {
        use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
        let enc =
            |s: &str| utf8_percent_encode(s, NON_ALPHANUMERIC).to_string().replace("%2D", "-").replace("%5F", "_").replace("%2E", ".");
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        let user = if self.username.is_empty() { String::new() } else { format!("{}:<password>@", enc(&self.username)) };
        let mode = |disable: &str, prefer: &str, require: &str, ca: &str, full: &str| match self.tls.mode {
            TlsMode::Disable => disable.to_string(),
            TlsMode::Prefer => prefer.to_string(),
            TlsMode::Require => require.to_string(),
            TlsMode::VerifyCa => ca.to_string(),
            TlsMode::Verify => full.to_string(),
        };
        match self.engine {
            Engine::Sqlite => format!("sqlite:{}", self.file),
            Engine::Postgres => format!(
                "postgresql://{user}{host}:{}/{}?sslmode={}",
                self.port,
                enc(&self.database),
                mode("disable", "prefer", "require", "verify-ca", "verify-full")
            ),
            Engine::Mysql | Engine::Mariadb => format!(
                "mysql://{user}{host}:{}/{}?ssl-mode={}",
                self.port,
                enc(&self.database),
                mode("DISABLED", "PREFERRED", "REQUIRED", "VERIFY_CA", "VERIFY_IDENTITY")
            ),
            Engine::Redis => {
                let scheme = if matches!(self.tls.mode, TlsMode::Disable | TlsMode::Prefer) { "redis" } else { "rediss" };
                let user = if self.username.is_empty() { ":<password>@".into() } else { user };
                format!("{scheme}://{user}{host}:{}/{}", self.port, self.database)
            }
            Engine::Mongodb if self.is_srv() => format!("mongodb+srv://{user}{host}/{}", enc(&self.database)),
            Engine::Mongodb => format!("mongodb://{user}{host}:{}/{}", self.port, enc(&self.database)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_urls() {
        let (p, pw) = Profile::from_url("postgresql://postgres.abc:p%40ss%2Fw@aws-0-eu.pooler.supabase.com:6543/postgres").unwrap();
        assert_eq!((p.host.as_str(), p.port, p.username.as_str()), ("aws-0-eu.pooler.supabase.com", 6543, "postgres.abc"));
        assert_eq!(pw.unwrap().as_str(), "p@ss/w");
        assert_eq!(p.tls.mode, TlsMode::Verify);
        let (p, _) = Profile::from_url("'postgres://u:p@ep-x.neon.tech/neondb?sslmode=require&channel_binding=require'").unwrap();
        assert_eq!((p.database.as_str(), p.port, p.tls.mode), ("neondb", 5432, TlsMode::Verify));
        // A raw @ in a password
        let (p, pw) = Profile::from_url("mysql://root:a@b@db.example.com/app").unwrap();
        assert_eq!((p.host.as_str(), pw.unwrap().as_str()), ("db.example.com", "a@b"));
        let (p, _) = Profile::from_url("postgres://localhost/x").unwrap();
        assert_eq!(p.tls.mode, TlsMode::Prefer);
        let (p, _) = Profile::from_url("postgres://u@%2Fvar%2Frun/x").unwrap();
        assert_eq!(p.socket.as_deref(), Some("/var/run"));
        let (p, _) = Profile::from_url("mongodb+srv://u:p@c.mongodb.net/app?retryWrites=true").unwrap();
        assert!(p.is_srv() && p.options.contains("retryWrites=true"));
        let (p, _) = Profile::from_url("postgres://u@[::1]:5433/x").unwrap();
        assert_eq!((p.host.as_str(), p.port), ("::1", 5433));
        assert_eq!(Profile::from_url("sqlite:///tmp/a%20b.db").unwrap().0.file, "/tmp/a b.db");
        for bad in ["", "hello", "ftp://x/y", "postgres://a,b/x", "postgres://h:99999/x"] {
            assert!(Profile::from_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn templates_never_contain_the_password() {
        let (p, _) = Profile::from_url("postgres://us:secret@h.example/db").unwrap();
        assert_eq!(p.url_template(), "postgresql://us:<password>@h.example:5432/db?sslmode=verify-full");
    }
}
