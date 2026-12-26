//! SSH tunnels. A tunnel listens on a free loopback port and ends with the connection that uses it.

use crate::{
    config::{Secret, SshAuth, SshConfig, expand_home},
    error::{Error, Kind, Result},
};
use russh::{
    client::{self, AuthResult, KeyboardInteractiveAuthResponse as Kbd},
    keys::{
        Error as KeyError, HashAlg, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate,
        agent::{AgentIdentity, client::AgentClient},
        known_hosts::known_host_keys_path,
        load_secret_key, parse_public_key_base64,
    },
};
use serde::Serialize;
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{io::copy_bidirectional, net::TcpListener};
use tokio_util::sync::CancellationToken;

fn fail(m: impl Into<String>) -> Error {
    Error::new(Kind::Network, m)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum Verdict {
    Trusted,
    Unknown,
    Changed { expected: String },
    Revoked,
}

/// Host keys. BakuDB writes its own file and reads `~/.ssh/known_hosts` without changing it.
#[derive(Debug, Clone)]
pub struct KnownHosts {
    pub app_file: PathBuf,
    pub user_file: Option<PathBuf>,
}

pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

impl KnownHosts {
    pub fn check(&self, host: &str, port: u16, key: &PublicKey) -> Result<Verdict> {
        let (mut trusted, mut changed) = (false, None);
        for file in std::iter::once(&self.app_file).chain(&self.user_file) {
            let text = std::fs::read_to_string(file).unwrap_or_default();
            let revoked = text
                .lines()
                .filter(|l| l.starts_with("@revoked"))
                .filter_map(|l| parse_public_key_base64(l.split_whitespace().nth(3)?).ok())
                .any(|k| k.key_data() == key.key_data());
            if revoked {
                return Ok(Verdict::Revoked);
            }
            // A file that cannot be read must not turn into "unknown host".
            let recorded = known_host_keys_path(host, port, file)
                .map_err(|e| Error::new(Kind::HostKey, format!("Could not read host keys from {}: {e}", file.display())))?;
            for (_, known) in recorded {
                if known.key_data() == key.key_data() {
                    trusted = true;
                } else if known.algorithm() == key.algorithm() {
                    changed = Some(Verdict::Changed { expected: fingerprint(&known) });
                }
            }
        }
        Ok(if trusted { Verdict::Trusted } else { changed.unwrap_or(Verdict::Unknown) })
    }

    /// `key` is the public key in OpenSSH format, as shown to the user before.
    pub fn trust(&self, host: &str, port: u16, key: &str) -> Result<()> {
        let key = PublicKey::from_openssh(key).map_err(|e| Error::invalid(format!("Not a public key: {e}")))?;
        if self.check(host, port, &key)? != Verdict::Unknown {
            return Err(Error::new(Kind::HostKey, "This host already has a recorded key."));
        }
        if let Some(dir) = self.app_file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let label = if port == 22 { host.to_string() } else { format!("[{host}]:{port}") };
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&self.app_file)?;
        writeln!(f, "{label} {}", key.to_openssh().map_err(Error::internal)?)?;
        f.sync_all()?;
        Ok(())
    }
}

struct Handler {
    host: String,
    port: u16,
    known: KnownHosts,
    /// Why the key was refused
    refusal: Arc<Mutex<Option<Error>>>,
}

impl client::Handler for Handler {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            *self.refusal.lock().unwrap() =
                Some(Error::new(Kind::HostKey, "SSH host certificates are not supported. Use a server with a plain host key."));
            return Ok(false);
        };
        let verdict = self.known.check(&self.host, self.port, key);
        let print = fingerprint(key);
        let data = |state: &str| {
            serde_json::json!({ "host": self.host, "port": self.port, "fingerprint": print, "keyType": key.algorithm().to_string(),
                "key": key.to_openssh().unwrap_or_default(), "state": state })
        };
        let refusal = match verdict {
            Ok(Verdict::Trusted) => return Ok(true),
            Ok(Verdict::Unknown) => Error::new(Kind::HostKey, format!("The identity of {} is not known yet.", self.host)).data(data("unknown")),
            Ok(Verdict::Changed { expected }) => Error::new(
                Kind::HostKey,
                format!("The host key of {} changed. Expected {expected}, but the server sent {print}.", self.host),
            )
            .hint("Someone may be intercepting the connection, or the server was reinstalled. Check with its administrator before removing the old key.")
            .data(data("changed")),
            Ok(Verdict::Revoked) => Error::new(Kind::HostKey, "This host key was revoked.").data(data("revoked")),
            Err(e) => e,
        };
        *self.refusal.lock().unwrap() = Some(refusal);
        Ok(false)
    }
}

/// Forwards a loopback port until it is dropped.
#[derive(Debug)]
pub struct Tunnel {
    pub port: u16,
    stop: CancellationToken,
    alive: CancellationToken,
}

impl Tunnel {
    pub fn is_alive(&self) -> bool {
        !self.alive.is_cancelled()
    }
}
impl Drop for Tunnel {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

type Handle = client::Handle<Handler>;

pub async fn open(c: &SshConfig, secret: Option<&Secret>, known: &KnownHosts, target: (&str, u16), timeout: Duration) -> Result<Tunnel> {
    let refusal = Arc::new(Mutex::new(None));
    let handler = Handler { host: c.host.clone(), port: c.port, known: known.clone(), refusal: refusal.clone() };
    let mut config = client::Config::default();
    config.keepalive_interval = Some(Duration::from_secs(30));
    config.keepalive_max = 3;
    let connect = client::connect(Arc::new(config), (c.host.as_str(), c.port), handler);
    let mut handle = match tokio::time::timeout(timeout, connect).await {
        Err(_) => return Err(Error::new(Kind::Timeout, format!("The SSH server {} did not answer in time.", c.host))),
        Ok(Err(e)) => {
            let refused = refusal.lock().unwrap().take();
            return Err(refused.unwrap_or_else(|| fail(format!("Could not reach the SSH server {}:{}: {e}", c.host, c.port))));
        }
        Ok(Ok(h)) => h,
    };
    tokio::time::timeout(timeout.max(Duration::from_secs(20)), authenticate(&mut handle, c, secret))
        .await
        .map_err(|_| Error::new(Kind::Timeout, "The SSH login took too long."))??;
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let (stop, alive) = (CancellationToken::new(), CancellationToken::new());
    let (host, target_port) = (target.0.to_string(), target.1);
    tokio::spawn({
        let (stop, alive) = (stop.clone(), alive.clone());
        async move {
            let mut check = tokio::time::interval(Duration::from_secs(2));
            loop {
                tokio::select! {
                    () = stop.cancelled() => break,
                    _ = check.tick() => if handle.is_closed() { break },
                    accepted = listener.accept() => {
                        let Ok((mut socket, from)) = accepted else { continue };
                        let _ = socket.set_nodelay(true);
                        let opened = handle.channel_open_direct_tcpip(host.clone(), target_port.into(), "127.0.0.1", from.port().into()).await;
                        match opened {
                            Ok(channel) => {
                                let stop = stop.clone();
                                tokio::spawn(async move {
                                    let mut stream = channel.into_stream();
                                    tokio::select! {
                                        () = stop.cancelled() => {}
                                        _ = copy_bidirectional(&mut socket, &mut stream) => {}
                                    }
                                });
                            }
                            Err(e) => log::warn!("The SSH server refused to forward to the database: {e}"),
                        }
                    }
                }
            }
            alive.cancel();
            let _ = handle.disconnect(russh::Disconnect::ByApplication, "", "").await;
        }
    });
    Ok(Tunnel { port, stop, alive })
}

fn need(what: &str, message: String) -> Error {
    Error::new(Kind::NeedsSecret, message).data(serde_json::json!({ "secret": what }))
}
fn denied(m: impl Into<String>) -> Error {
    Error::new(Kind::Auth, m)
}

async fn authenticate(h: &mut Handle, c: &SshConfig, secret: Option<&Secret>) -> Result<()> {
    let user = c.username.trim();
    let ssh = |e: russh::Error| fail(format!("The SSH login failed: {e}"));
    let ok = match c.auth {
        SshAuth::Password => {
            let Some(pw) = secret else { return Err(need("ssh", format!("Enter the SSH password for {user}@{}", c.host))) };
            match h.authenticate_password(user, pw.as_str()).await.map_err(ssh)? {
                AuthResult::Success => true,
                AuthResult::Failure { .. } => keyboard(h, user, pw).await.map_err(ssh)?,
            }
        }
        SshAuth::Key => {
            let path = expand_home(c.key_file.as_deref().unwrap_or_default());
            let key = load_key(&path, secret).await?;
            let hash = h.best_supported_rsa_hash().await.map_err(ssh)?.flatten();
            h.authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash)).await.map_err(ssh)?.success()
        }
        SshAuth::Agent => agent(h, user).await?,
    };
    if ok { Ok(()) } else { Err(denied(format!("The SSH server {} refused the login for {user}.", c.host))) }
}

/// Some servers ask for the password through prompts.
async fn keyboard(h: &mut Handle, user: &str, pw: &Secret) -> Result<bool, russh::Error> {
    let mut step = h.authenticate_keyboard_interactive_start(user, None).await?;
    for _ in 0..3 {
        match step {
            Kbd::Success => return Ok(true),
            Kbd::Failure { .. } => return Ok(false),
            Kbd::InfoRequest { prompts, .. } => {
                // Only a single hidden prompt is a password. Anything else needs a person.
                let answers = match prompts.as_slice() {
                    [] => vec![],
                    [p] if !p.echo => vec![pw.to_string()],
                    _ => return Ok(false),
                };
                step = h.authenticate_keyboard_interactive_respond(answers).await?;
            }
        }
    }
    Ok(false)
}

async fn load_key(path: &Path, secret: Option<&Secret>) -> Result<russh::keys::PrivateKey> {
    let (p, s, shown) = (path.to_path_buf(), secret.cloned(), path.display().to_string());
    // Deriving a key from a passphrase is slow on purpose.
    let loaded = tokio::task::spawn_blocking(move || match load_secret_key(&p, None) {
        Err(KeyError::KeyIsEncrypted) => match s {
            Some(s) => load_secret_key(&p, Some(s.as_str())).map_err(|_| Some(denied("The key passphrase is wrong."))),
            None => Err(None),
        },
        Ok(k) => Ok(k),
        Err(e) => Err(Some(denied(format!("Could not use the private key {}: {e}", p.display())))),
    });
    loaded.await?.map_err(|e| e.unwrap_or_else(|| need("ssh", format!("Enter the passphrase for {shown}"))))
}

async fn agent(h: &mut Handle, user: &str) -> Result<bool> {
    let none = |e: &dyn std::fmt::Display| denied(format!("No SSH agent is available: {e}"));
    #[cfg(unix)]
    let mut agent = AgentClient::connect_env().await.map_err(|e| none(&e))?;
    #[cfg(windows)]
    let mut agent = AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await.map_err(|e| none(&e))?;
    let keys = agent.request_identities().await.map_err(|e| none(&e))?;
    if keys.is_empty() {
        return Err(denied("The SSH agent holds no keys. Add one with ssh-add."));
    }
    let hash = h.best_supported_rsa_hash().await.map_err(|e| fail(e.to_string()))?.flatten();
    for id in keys {
        let AgentIdentity::PublicKey { key, .. } = id else { continue };
        let hash = if key.algorithm().is_rsa() { hash } else { None };
        match h.authenticate_publickey_with(user, key, hash, &mut agent).await {
            Ok(AuthResult::Success) => return Ok(true),
            Ok(AuthResult::Failure { .. }) => {}
            Err(e) => log::warn!("The SSH agent could not sign: {e}"),
        }
    }
    Ok(false)
}
