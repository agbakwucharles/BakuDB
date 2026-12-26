//! Tunnels: a real sshd with keys and an agent, and a small server that takes passwords.
#![cfg(unix)]
mod common;
use bakudb_core::{
    config::{Profile, SshAuth, SshConfig},
    error::Kind,
    manager::Secrets,
};
use common::*;
use russh::{
    Channel, MethodKind, MethodSet,
    server::{self, Auth, ChannelOpenHandle, Msg, Response, Session},
};
use std::{path::Path, process::Command, sync::Arc, time::Duration};

/// The agent is found through the environment, which is only safe to change while there is one thread.
/// So this program has a single test.
#[test]
fn tunnels() {
    let dir = temp();
    let socket = dir.join("agent");
    // The agent ends with the command it runs, and that ends with this process.
    let mut agent = Command::new("ssh-agent")
        .arg("-a")
        .arg(&socket)
        .args(["sh", "-c", "cat >/dev/null"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    for _ in 0..200 {
        if socket.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(socket.exists());
    unsafe { std::env::set_var("SSH_AUTH_SOCK", &socket) };
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        through_sshd(&socket).await;
        with_passwords().await;
    });
    drop(agent.stdin.take());
    agent.wait().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// A real sshd, as the current user, on loopback, with keys made for this test
async fn through_sshd(agent: &Path) {
    let Some((t, _s)) = pg_database("tunnel").await else { return };
    let sshd = Path::new("/usr/sbin/sshd");
    if !sshd.exists() {
        eprintln!("SKIPPED: no sshd");
        return;
    }
    let (dir, port) = (temp(), free_port());
    let keygen = |name: &str, pass: &str| {
        assert!(Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", pass, "-f"]).arg(dir.join(name)).status().unwrap().success());
    };
    keygen("host", "");
    keygen("plain", "");
    keygen("locked", "open sesame");
    let public = |n: &str| std::fs::read_to_string(dir.join(format!("{n}.pub"))).unwrap();
    std::fs::write(dir.join("authorized"), public("plain") + &public("locked")).unwrap();
    std::fs::write(
        dir.join("conf"),
        format!("Port {port}\nListenAddress 127.0.0.1\nHostKey {0}/host\nAuthorizedKeysFile {0}/authorized\nStrictModes no\nUsePAM no\nPidFile none\nPasswordAuthentication no\nKbdInteractiveAuthentication no\n", dir.display()),
    )
    .unwrap();
    supervise(&dir, sshd, &["-D".into(), "-e".into(), "-f".into(), dir.join("conf").display().to_string()], port);

    let user = String::from_utf8(Command::new("id").arg("-un").output().unwrap().stdout).unwrap().trim().to_string();
    let ssh = |key: &str| {
        Some(SshConfig {
            host: "127.0.0.1".into(),
            port,
            username: user.clone(),
            auth: SshAuth::Key,
            key_file: Some(dir.join(key).display().to_string()),
        })
    };
    let p = |key: &str| Profile { ssh: ssh(key), ..t.profile.clone() };
    let m = manager(&dir);
    let sec = |s: Option<&str>| Secrets { password: t.password.clone(), ssh: s.map(|s| s.to_string().into()) };
    let e = m.connect(p("plain"), sec(None)).await.err().unwrap();
    assert_eq!(e.kind, Kind::HostKey);
    let d = e.data.unwrap();
    assert_eq!(d["state"], "unknown");
    m.known.trust("127.0.0.1", port, d["key"].as_str().unwrap()).unwrap();
    let o = m.connect(p("plain"), sec(None)).await.unwrap();
    // TLS still checks the name of the real host.
    assert_eq!(o.info.encrypted, Some(true));
    assert_eq!(cell(&o.run(req("a", "select 41 + 1")).await.unwrap()), "42");
    assert_eq!(o.tunnel_alive(), Some(true));

    let e = m.test(p("locked"), sec(None)).await.unwrap_err();
    assert_eq!((e.kind, e.data.unwrap()["secret"].as_str()), (Kind::NeedsSecret, Some("ssh")));
    assert_eq!(m.test(p("locked"), sec(Some("wrong"))).await.unwrap_err().kind, Kind::Auth);
    m.test(p("locked"), sec(Some("open sesame"))).await.unwrap();

    // The agent first holds nothing, then a key the server does not know, then the right one.
    let by_agent = || Profile { ssh: ssh("").map(|s| SshConfig { auth: SshAuth::Agent, key_file: None, ..s }), ..t.profile.clone() };
    let add = |key: &str| {
        let s = Command::new("ssh-add").env("SSH_AUTH_SOCK", agent).arg("-q").arg(dir.join(key)).status().unwrap();
        assert!(s.success());
    };
    let e = m.test(by_agent(), sec(None)).await.unwrap_err();
    assert!(e.kind == Kind::Auth && e.message.contains("holds no keys"), "{e:?}");
    add("host");
    let e = m.test(by_agent(), sec(None)).await.unwrap_err();
    assert!(e.kind == Kind::Auth && e.message.contains("refused the login"), "{e:?}");
    add("plain");
    m.test(by_agent(), sec(None)).await.unwrap();

    // Another key for the same host is refused.
    std::fs::write(dir.join("known_hosts"), format!("[127.0.0.1]:{port} {}", public("plain"))).unwrap();
    let e = m.test(p("plain"), sec(None)).await.unwrap_err();
    assert_eq!((e.kind, e.data.unwrap()["state"].as_str()), (Kind::HostKey, Some("changed")));

    // The local port closes with the connection.
    let local = o.target().await.unwrap().tunnel.unwrap().port;
    assert!(std::net::TcpStream::connect(("127.0.0.1", local)).is_ok());
    m.disconnect("test").await;
    drop(o);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(std::net::TcpStream::connect(("127.0.0.1", local)).is_err());
}

/// Takes the password "tunnel", directly or as the answer to a prompt.
struct Passwords {
    prompt: bool,
}
impl server::Handler for Passwords {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if !self.prompt && user == "baku" && password == "tunnel" { Auth::Accept } else { Auth::reject() })
    }

    async fn auth_keyboard_interactive<'a>(&'a mut self, _: &str, _: &str, answer: Option<Response<'a>>) -> Result<Auth, Self::Error> {
        Ok(match answer.map(|mut a| a.next()) {
            _ if !self.prompt => Auth::reject(),
            None => Auth::Partial { name: "".into(), instructions: "".into(), prompts: vec![("Password: ".into(), false)].into() },
            Some(a) if a.as_deref() == Some(b"tunnel") => Auth::Accept,
            Some(_) => Auth::reject(),
        })
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        let mut to = tokio::net::TcpStream::connect((host, port as u16)).await?;
        reply.accept().await;
        tokio::spawn(async move { tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut to).await });
        Ok(())
    }
}

async fn with_passwords() {
    let Some((t, _s)) = pg_database("tunnel_password").await else { return };
    let dir = temp();
    let made = Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-f"]).arg(dir.join("host")).status().unwrap();
    assert!(made.success());
    for prompt in [false, true] {
        let mut config = server::Config::default();
        config.keys = vec![russh::keys::load_secret_key(dir.join("host"), None).unwrap()];
        config.methods = MethodSet::from([MethodKind::Password, MethodKind::KeyboardInteractive].as_slice());
        config.auth_rejection_time = Duration::from_millis(10);
        let config = Arc::new(config);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let config = config.clone();
                tokio::spawn(async move { server::run_stream(config, stream, Passwords { prompt }).await?.await });
            }
        });
        let ssh = SshConfig { host: "127.0.0.1".into(), port, username: "baku".into(), auth: SshAuth::Password, key_file: None };
        let p = Profile { ssh: Some(ssh), ..t.profile.clone() };
        let m = manager(&dir);
        let sec = |s: Option<&str>| Secrets { password: t.password.clone(), ssh: s.map(|s| s.to_string().into()) };

        let e = m.test(p.clone(), sec(Some("tunnel"))).await.unwrap_err();
        assert_eq!(e.kind, Kind::HostKey);
        m.known.trust("127.0.0.1", port, e.data.unwrap()["key"].as_str().unwrap()).unwrap();
        assert_eq!(m.test(p.clone(), sec(None)).await.unwrap_err().kind, Kind::NeedsSecret);
        let e = m.test(p.clone(), sec(Some("wrong"))).await.unwrap_err();
        assert_eq!(e.kind, Kind::Auth);
        assert!(!format!("{e:?}").contains("wrong"), "{e:?}");
        let o = m.connect(p, sec(Some("tunnel"))).await.unwrap();
        assert_eq!(cell(&o.run(req("a", "select 41 + 1")).await.unwrap()), "42");
        m.disconnect("test").await;
    }
    std::fs::remove_dir_all(dir).unwrap();
}
