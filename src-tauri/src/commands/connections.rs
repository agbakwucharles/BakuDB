use crate::{
    secrets::SecretKind,
    state::St,
    store::{Favorite, Group, Saved},
};
use bakudb_core::{
    codegen,
    config::{Profile, Secret},
    error::{Error, Kind, Result},
    manager::Secrets,
    model::{Engine, ServerInfo},
    mongo::{MongoDb, MongoInfo},
    redis_db::{RedisDb, RedisInfo},
};
use serde::Serialize;
use std::{sync::Arc, time::Instant};

#[derive(Serialize)]
pub struct Profiles {
    profiles: Vec<Saved>,
    groups: Vec<Group>,
    favorites: Vec<Favorite>,
}

#[tauri::command]
pub async fn profiles_list(app: St<'_>) -> Result<Profiles> {
    Ok(Profiles { profiles: app.store.profiles()?, groups: app.store.groups()?, favorites: app.store.favorites()? })
}

/// A credential that is missing stays as it is. An empty one is deleted.
#[tauri::command]
pub async fn profile_save(app: St<'_>, profile: Profile, password: Option<Secret>, ssh_secret: Option<Secret>) -> Result<Saved> {
    let mut p = profile.check()?;
    let new = p.id.is_empty();
    if new {
        p.id = uuid::Uuid::new_v4().to_string();
    }
    app.store.save_profile(&p)?;
    let secrets = async {
        app.save_secret(&p.id, SecretKind::Password, password).await?;
        app.save_secret(&p.id, SecretKind::Ssh, ssh_secret).await
    };
    if let Err(e) = secrets.await {
        if new {
            // Otherwise saving again would create a second one.
            app.store.delete_profile(&p.id)?;
        }
        return Err(e.hint("Leave the password empty to save the connection without it. BakuDB then asks when it connects."));
    }
    app.store.profile(&p.id)
}

#[tauri::command]
pub async fn profile_duplicate(app: St<'_>, id: String) -> Result<Saved> {
    let old = app.store.profile(&id)?;
    let secrets = app.saved_secrets(&id).await?;
    let p = Profile { id: uuid::Uuid::new_v4().to_string(), name: format!("{} (copy)", old.profile.name), favorite: false, ..old.profile };
    app.store.save_profile(&p)?;
    app.save_secret(&p.id, SecretKind::Password, secrets.password).await?;
    app.save_secret(&p.id, SecretKind::Ssh, secrets.ssh).await?;
    app.store.profile(&p.id)
}

#[tauri::command]
pub async fn profile_delete(app: St<'_>, id: String) -> Result<()> {
    let p = app.store.profile(&id)?;
    app.close(&id).await;
    // The credentials go first, so none is left behind without its profile.
    app.save_secret(&id, SecretKind::Password, p.has_password.then(Secret::default)).await?;
    app.save_secret(&id, SecretKind::Ssh, p.has_ssh_secret.then(Secret::default)).await?;
    app.store.delete_profile(&id)
}

#[tauri::command]
pub async fn group_save(app: St<'_>, id: Option<String>, name: String) -> Result<String> {
    let id = id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    app.store.save_group(&id, &name)?;
    Ok(id)
}

#[tauri::command]
pub async fn group_delete(app: St<'_>, id: String) -> Result<()> {
    app.store.delete_group(&id)
}

#[tauri::command]
pub async fn favorite_set(app: St<'_>, favorite: Favorite, on: bool) -> Result<()> {
    app.store.set_favorite(&favorite, on)
}

#[derive(Serialize)]
pub struct Parsed {
    profile: Profile,
    password: Option<Secret>,
}

#[tauri::command]
pub async fn url_parse(url: Secret) -> Result<Parsed> {
    let (profile, password) = Profile::from_url(&url)?;
    Ok(Parsed { profile, password })
}

/// Connection settings for other tools, with a placeholder for the password
#[tauri::command]
pub async fn connection_templates(app: St<'_>, id: String) -> Result<Vec<(&'static str, String)>> {
    let p = app.open.lock().unwrap().get(&id).cloned();
    let p = match p {
        Some(p) => p,
        None => app.store.profile(&id)?.profile,
    };
    Ok(codegen::connection_templates(&p))
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Info {
    Sql(ServerInfo),
    Redis(RedisInfo),
    Mongodb(MongoInfo),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tested {
    info: Info,
    ms: f64,
}

async fn merged(app: &St<'_>, id: &str, password: Option<Secret>, ssh: Option<Secret>) -> Result<Secrets> {
    let saved = match app.saved_secrets(id).await {
        _ if password.is_some() && ssh.is_some() => Secrets::default(),
        // The user can still type the password.
        Err(e) if e.kind == Kind::Credentials => {
            log::warn!("{}", e.message);
            Secrets::default()
        }
        saved => saved?,
    };
    let pick = |given: Option<Secret>, saved| match given {
        Some(g) if g.is_empty() => None,
        Some(g) => Some(g),
        None => saved,
    };
    Ok(Secrets { password: pick(password, saved.password), ssh: pick(ssh, saved.ssh) })
}

/// Connects with the values of the form, without saving anything.
#[tauri::command]
pub async fn connection_test(app: St<'_>, profile: Profile, password: Option<Secret>, ssh_secret: Option<Secret>) -> Result<Tested> {
    let secrets = merged(&app, &profile.id, password, ssh_secret).await?;
    let p = profile.check()?;
    let start = Instant::now();
    let info = match p.engine {
        Engine::Redis => Info::Redis(RedisDb::connect(p, secrets, app.sql.known.clone()).await?.1),
        Engine::Mongodb => Info::Mongodb(MongoDb::connect(p, secrets, app.sql.known.clone()).await?.1),
        _ => Info::Sql(app.sql.test(p, secrets).await?.0),
    };
    Ok(Tested { info, ms: start.elapsed().as_secs_f64() * 1000.0 })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Opened {
    profile: Profile,
    info: Info,
    /// Set if the connection works but the password could not be saved
    warning: Option<String>,
}

/// Opens a saved profile by `id`, or the given `profile` without saving it.
#[tauri::command]
pub async fn connection_open(
    app: St<'_>,
    id: Option<String>,
    profile: Option<Profile>,
    password: Option<Secret>,
    ssh_secret: Option<Secret>,
    remember: bool,
) -> Result<Opened> {
    let p = match (id, profile) {
        (Some(id), _) => app.store.profile(&id)?.profile,
        (None, Some(mut p)) => {
            if p.id.is_empty() {
                p.id = format!("quick-{}", uuid::Uuid::new_v4());
            }
            p.check()?
        }
        _ => return Err(Error::invalid("Nothing to connect to.")),
    };
    let secrets = merged(&app, &p.id, password.clone(), ssh_secret.clone()).await?;
    let known = app.sql.known.clone();
    // A failed attempt keeps the old connection, a successful one replaces it.
    let info = match p.engine {
        Engine::Redis => {
            let (db, info) = RedisDb::connect(p.clone(), secrets, known).await?;
            app.close(&p.id).await;
            app.redis.lock().unwrap().insert(p.id.clone(), Arc::new(db));
            Info::Redis(info)
        }
        Engine::Mongodb => {
            let (db, info) = MongoDb::connect(p.clone(), secrets, known).await?;
            app.close(&p.id).await;
            app.mongo.lock().unwrap().insert(p.id.clone(), Arc::new(db));
            Info::Mongodb(info)
        }
        _ => {
            if app.sql.get(&p.id).is_ok() {
                app.sql.test(p.clone(), secrets.clone()).await?;
                app.close(&p.id).await;
            }
            Info::Sql(app.sql.connect(p.clone(), secrets).await?.info.clone())
        }
    };
    app.open.lock().unwrap().insert(p.id.clone(), p.clone());
    app.store.touch(&p.id)?;
    log::info!("Connected to a {} database", p.engine.label());
    let mut warning = None;
    if remember && app.store.profile(&p.id).is_ok() {
        for (kind, v) in [(SecretKind::Password, password), (SecretKind::Ssh, ssh_secret)] {
            if let Err(e) = app.save_secret(&p.id, kind, v.filter(|v| !v.is_empty())).await {
                warning = Some(format!("You are connected, but the password was not saved. {}", e.message));
            }
        }
    }
    Ok(Opened { profile: p, info, warning })
}

#[tauri::command]
pub async fn connection_close(app: St<'_>, id: String) -> Result<()> {
    app.close(&id).await;
    Ok(())
}

/// Records a host key after the user confirmed its fingerprint.
#[tauri::command]
pub async fn host_trust(app: St<'_>, host: String, port: u16, key: String) -> Result<()> {
    app.sql.known.trust(&host, port, &key)
}

/// Transactions that would be rolled back if the app closed now
#[tauri::command]
pub async fn open_transactions(app: St<'_>) -> Result<usize> {
    Ok(app.sql.list().iter().map(|o| o.open_transactions()).sum())
}

/// `false` means that the tunnel broke. It is opened again when it is needed.
#[tauri::command]
pub async fn connection_state(app: St<'_>, id: String) -> Result<Option<bool>> {
    if !app.open.lock().unwrap().contains_key(&id) {
        return Err(Error::new(Kind::ConnectionLost, "This connection is not open."));
    }
    Ok(app.sql.get(&id).ok().and_then(|o| o.tunnel_alive()))
}
