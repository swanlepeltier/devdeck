// SPDX-License-Identifier: AGPL-3.0-only
mod forge;
mod runtime;
mod secrets;
#[cfg(test)]
mod tests;
mod workspace;
use anyhow::{Context, Result, bail, ensure};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path as Route, Request, State, WebSocketUpgrade, ws::Message},
    http::{HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rust_embed::RustEmbed;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use subtle::ConstantTimeEq;
use workspace::Workspace;
#[derive(RustEmbed)]
#[folder = "../../frontend/dist/"]
struct Assets;

struct StateData {
    home: PathBuf,
    host: String,
    token: String,
    ws: Mutex<Workspace>,
    runtime: runtime::Runtime,
}
type Shared = Arc<StateData>;
fn atomic(file: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = file.with_extension(format!("{}.tmp", random()?));
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    fs::rename(tmp, file)?;
    Ok(())
}
fn random() -> Result<String> {
    let mut buf = [0u8; 32];
    getrandom::fill(&mut buf).map_err(|_| anyhow::anyhow!("OS entropy unavailable"))?;
    Ok(workspace::digest(buf))
}
fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str().context("Missing request field")
}
impl StateData {
    fn new(home: PathBuf, port: u16, token: String) -> Result<Shared> {
        let path = home.join("workspace.json");
        let mut w: Workspace = if path.try_exists()? {
            serde_json::from_slice(&fs::read(&path)?)?
        } else {
            Workspace::default()
        };
        if let Some(r) = env::var_os("DEVDECK_ROOT").filter(|_| !path.exists()) {
            w.roots.push(fs::canonicalize(r)?)
        }
        Ok(Arc::new(Self {
            runtime: runtime::Runtime::load(&home)?,
            home,
            host: format!("127.0.0.1:{port}"),
            token,
            ws: Mutex::new(w),
        }))
    }
    fn action(&self, op: &str, v: Value) -> Result<Value> {
        if matches!(op, "keys" | "reveal" | "set") {
            return secrets::dispatch(self, op, &v);
        }
        if matches!(
            op,
            "prepare" | "plan" | "start" | "stop" | "stopAll" | "runtime" | "cleanup"
        ) {
            return runtime::dispatch(self, op, &v);
        }
        if matches!(
            op,
            "github" | "repos" | "clone" | "prs" | "branches" | "diff" | "merge" | "close"
        ) {
            if env::var("DEVDECK_OFFLINE").is_ok_and(|s| s == "1")
                && op != "branches"
                && !(op == "diff" && v["branch"].is_string())
            {
                if op == "github" {
                    return Ok(json!(false));
                }
                bail!("Offline mode is enabled")
            }
            return forge::dispatch(self, op, &v);
        }
        let mut w = self
            .ws
            .lock()
            .map_err(|_| anyhow::anyhow!("Workspace unavailable"))?;
        match op {
            "scan" => {
                let projects = w.scan();
                Ok(
                    json!({"projects":projects,"roots":w.roots,"layout":w.layout,"version":env!("CARGO_PKG_VERSION")}),
                )
            }
            "roots" | "layout" => {
                let mut next = w.clone();
                if op == "roots" {
                    let roots: Vec<PathBuf> = serde_json::from_value(v["roots"].clone())?;
                    ensure!(roots.len() <= 64, "Too many roots");
                    next.roots.clear();
                    for r in roots {
                        ensure!(
                            r.is_absolute() && r.is_dir(),
                            "Choose an existing absolute directory"
                        );
                        let path = r.canonicalize()?;
                        ensure!(
                            path.parent().is_some() && !self.home.starts_with(&path)
                                || path == env::var_os("HOME").unwrap_or_default(),
                            "Choose a projects directory, not the system or configuration root"
                        );
                        if !next.roots.contains(&path) {
                            next.roots.push(path);
                        }
                    }
                } else {
                    next.layout = v["layout"].clone();
                }
                atomic(
                    &self.home.join("workspace.json"),
                    &serde_json::to_vec_pretty(&next)?,
                )?;
                *w = next;
                Ok(json!({}))
            }
            "generate" => {
                let root = w.resolve(field(&v, "key")?)?;
                devdeck_core::generate(&root)?;
                Ok(json!({}))
            }
            "project" => Ok(json!({"path":w.resolve(field(&v,"key")?)?})),
            _ => bail!("Unknown operation"),
        }
    }
}
async fn api(
    State(s): State<Shared>,
    Route(op): Route<String>,
    Json(body): Json<Value>,
) -> Response {
    match tokio::task::spawn_blocking(move || s.action(&op, body)).await {
        Ok(Ok(result)) => Json(result).into_response(),
        Ok(Err(e)) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":e.to_string()})),
        )
            .into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
async fn events(State(s): State<Shared>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.protocols(["devdeck"]).on_upgrade(move|mut socket|async move{
 let mut tick=tokio::time::interval(Duration::from_millis(350));let mut prev=String::new();let mut id=None;loop{tokio::select!{
 _=tick.tick()=>{let manager=&s.runtime.manager;let logs=id.and_then(|i|manager.logs(i).ok());let msg=json!({"jobs":manager.list(),"id":id,"logs":logs}).to_string();if msg!=prev{prev=msg.clone();if socket.send(Message::Text(msg.into())).await.is_err(){break}}},
 m=socket.recv()=>match m{Some(Ok(Message::Text(t))) if t.len()<24=>{id=t.parse::<u64>().ok();prev.clear()},Some(Ok(Message::Pong(_)))=>{},_=>break}
 }} })
}
async fn assets(req: Request) -> Response {
    let key = req.uri().path().trim_start_matches('/');
    let key = if key.is_empty() { "index.html" } else { key };
    match Assets::get(key) {
        Some(file) => Response::builder()
            .header(
                "content-type",
                mime_guess::from_path(key).first_or_octet_stream().as_ref(),
            )
            .body(Body::from(file.data.into_owned()))
            .unwrap(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
async fn guard(State(s): State<Shared>, req: Request, next: Next) -> Response {
    let h = req.headers();
    let header = |k: &str| h.get(k).and_then(|x| x.to_str().ok()).unwrap_or("");
    let ws = req.uri().path() == "/events";
    let private = ws || req.uri().path().starts_with("/api/");
    let origin = format!("http://{}", s.host);
    let mut response = if header("host") != s.host
        || h.get_all("host").iter().count() != 1
        || (private || h.contains_key("origin"))
            && (header("origin") != origin || h.get_all("origin").iter().count() != 1)
    {
        StatusCode::FORBIDDEN.into_response()
    } else {
        let token = if ws {
            header("sec-websocket-protocol")
                .split(',')
                .map(str::trim)
                .find_map(|x| x.strip_prefix("auth."))
                .unwrap_or("")
        } else {
            header("authorization")
                .strip_prefix("Bearer ")
                .unwrap_or("")
        };
        if private && !bool::from(token.as_bytes().ct_eq(s.token.as_bytes())) {
            StatusCode::UNAUTHORIZED.into_response()
        } else {
            next.run(req).await
        }
    };
    let hdr = response.headers_mut();
    for (k, val) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
    ] {
        hdr.insert(k, HeaderValue::from_static(val));
    }
    hdr.insert("content-security-policy",format!("default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self' ws://{}; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; object-src 'none'",s.host).parse().unwrap());
    response
}
fn app(s: Shared) -> Router {
    Router::new()
        .route("/api/{op}", post(api))
        .route("/events", get(events))
        .fallback(get(assets))
        .layer(middleware::from_fn_with_state(s.clone(), guard))
        .with_state(s)
}
#[tokio::main]
async fn main() -> Result<()> {
    let home = env::var_os("DEVDECK_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("HOME").expect("Set HOME")).join(".config/devdeck")
        });
    if env::args().nth(1).as_deref() == Some("token") {
        println!("{}", fs::read_to_string(home.join("session"))?);
        return Ok(());
    }
    let port = env::var("DEVDECK_PORT")
        .unwrap_or_else(|_| "7340".into())
        .parse::<u16>()?;
    ensure!(port > 0, "Invalid port");
    fs::create_dir_all(&home)?;
    ensure!(
        home.symlink_metadata()?.is_dir(),
        "Invalid configuration directory"
    );
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700))?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(home.join("instance.lock"))?;
    lock.try_lock().context("DevDeck already running")?;
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    let home = home.canonicalize()?;
    let state = StateData::new(home.clone(), port, random()?)?;
    atomic(&home.join("session"), state.token.as_bytes())?;
    println!(
        "DevDeck http://{} (run devdeck token in another terminal to unlock)",
        state.host
    );
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    axum::serve(listener, app(state.clone()))
        .with_graceful_shutdown(async move {
            tokio::select! {_=term.recv()=>{},_=tokio::signal::ctrl_c()=>{}}
        })
        .await?;
    state.runtime.manager.shutdown();
    fs::remove_file(home.join("session"))?;
    Ok(())
}
