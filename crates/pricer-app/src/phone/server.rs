//! The phone page's web server: a handful of addresses, on 127.0.0.1 only.
//!
//! hyper reads the requests (it is in the app already, under reqwest): text
//! from a network is no place for a parser of our own.

use std::convert::Infallible;
use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use pricer_core::long_search::LongState;
use serde::Deserialize;
use serde_json::json;

use super::view::Asked;
use super::{Desk, Press};
use crate::long_search;

const PAGE: &str = include_str!("page.html");
const STYLE: &str = include_str!("page.css");
const SCRIPT: &str = include_str!("page.js");
/// The game's pictures the page uses, as the cache's `ui/art/` calls them.
/// Only these are served, so an address can't name any other file.
const ART: [&str; 16] = [
    "title.normal.left",
    "title.normal.middle",
    "title.normal.right",
    "button.normal.left",
    "button.normal.middle",
    "button.normal.right",
    "button-green.normal.left",
    "button-green.normal.middle",
    "button-green.normal.right",
    "icon-button.normal",
    "icon-expand.normal",
    "icon-reroll.normal",
    "icon-statistics.normal",
    "icon-bag.normal",
    "icon-level-up.normal",
    "coin.normal",
];
/// Enough for one phone and its reloads; more wait.
const CONNECTIONS: usize = 32;
/// A press is a few words.
const BODY_LIMIT: usize = 4096;
const COOKIE: &str = "poe2_phone";
/// A phone stays signed in for a year, or until the PC forgets it.
const COOKIE_LASTS: u32 = 365 * 24 * 3600;
/// What the browser may do with the page: load its own files and talk to its
/// own server, nothing else. Listings' names are strangers' words; were one
/// ever drawn as a page's code, it couldn't run or send anything anywhere.
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
     font-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; \
     frame-ancestors 'none'";

type Answer = Response<Full<Bytes>>;

/// The desk, and what was asked for from the phone and takes a while.
struct Counter {
    desk: Desk,
    asked: Mutex<Asked>,
}

impl std::ops::Deref for Counter {
    type Target = Desk;
    fn deref(&self) -> &Desk {
        &self.desk
    }
}

pub async fn serve(listener: std::net::TcpListener, desk: Desk) {
    let desk = Arc::new(Counter {
        desk,
        asked: Mutex::default(),
    });
    let listener = match tokio::net::TcpListener::from_std(listener) {
        Ok(l) => l,
        Err(e) => return tracing::error!(error = %e, "the phone page can't be served"),
    };
    let room = Arc::new(tokio::sync::Semaphore::new(CONNECTIONS));
    loop {
        let Ok(place) = Arc::clone(&room).acquire_owned().await else {
            return;
        };
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(e) => {
                // Out of handles, say: trying again at once would spin.
                tracing::warn!(error = %e, "the phone page missed a request");
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
        };
        let desk = Arc::clone(&desk);
        tokio::spawn(async move {
            let service = hyper::service::service_fn(move |req| {
                let desk = Arc::clone(&desk);
                async move { Ok::<_, Infallible>(answer(req, desk).await) }
            });
            // A connection that says nothing is dropped, or idle ones would
            // use up the room.
            let _ = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(60))
                .serve_connection(TokioIo::new(stream), service)
                .await;
            drop(place);
        });
    }
}

async fn answer(req: Request<Incoming>, desk: Arc<Counter>) -> Answer {
    // Tailscale marks what came through Funnel, its way of putting a page on
    // the open internet, and takes the mark off what a visitor sends. This
    // page is for the player's own devices, whatever Tailscale is told.
    if req.headers().contains_key("tailscale-funnel-request") {
        return failed(
            StatusCode::FORBIDDEN,
            "This page isn't served on the internet. Turn Tailscale Funnel off.",
        );
    }
    let path = req.uri().path().to_owned();
    match (req.method(), path.as_str()) {
        // Open to whoever reaches the server: the box for the code needs
        // them, and they say nothing of the player.
        (&Method::GET, "/") => file("text/html; charset=utf-8", PAGE),
        (&Method::GET, "/page.css") => file("text/css; charset=utf-8", STYLE),
        (&Method::GET, "/page.js") => file("text/javascript; charset=utf-8", SCRIPT),
        (&Method::GET, "/font.ttf") => {
            let font = crate::game_ui::font_file(&desk.cache_dir, crate::game_ui::FONTS[0]);
            from_disk("font/ttf", font).await
        }
        (&Method::GET, p) if p.starts_with("/art/") => {
            let name = p["/art/".len()..].strip_suffix(".png");
            match name.filter(|n| ART.contains(n)) {
                Some(name) => {
                    let file = crate::game_ui::piece_file(&desk.cache_dir, &format!("{name}.png"));
                    from_disk("image/png", file).await
                }
                None => not_found(),
            }
        }
        (&Method::POST, "/api/sign-in") => sign_in(req, &desk).await,
        (method, "/api/view" | "/api/do") => {
            let known = token(req.headers()).is_some_and(|t| desk.sign_in.lock().unwrap().knows(t));
            if !known {
                return failed(StatusCode::UNAUTHORIZED, "Sign in first.");
            }
            match (method, path.as_str()) {
                (&Method::GET, "/api/view") => view(desk).await,
                (&Method::POST, "/api/do") => press(req, desk).await,
                _ => not_found(),
            }
        }
        _ => not_found(),
    }
}

/// What the page shows, made from the files the app keeps. Off this thread:
/// a long search's file is some megabytes.
async fn view(desk: Arc<Counter>) -> Answer {
    let made = tokio::task::spawn_blocking(move || {
        let asked = desk.asked.lock().unwrap().clone();
        super::view::gather(&desk.cache_dir, &(desk.config)(), &asked)
    });
    match made.await {
        Ok(view) => json_answer(StatusCode::OK, &json!(view)),
        Err(e) => {
            tracing::error!(error = %e, "the phone page couldn't be made");
            failed(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Something went wrong on your PC.",
            )
        }
    }
}

/// A press, as the page sends it.
#[derive(Debug, Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case", deny_unknown_fields)]
enum Do {
    ReadShop,
    Sold { id: String },
    NotSold { id: String },
    Stop { id: String },
    Pause { id: String },
    Resume { id: String },
    Continue { id: String },
}

async fn press(req: Request<Incoming>, desk: Arc<Counter>) -> Answer {
    let what: Do = match body(req).await {
        Ok(what) => what,
        Err(answer) => return *answer,
    };
    let done = match what {
        Do::ReadShop => {
            let asked = overlay(&desk, Press::ReadShop).await;
            if asked.is_ok() {
                desk.asked.lock().unwrap().shop = long_search::now();
            }
            asked
        }
        Do::Sold { id } => overlay(&desk, Press::Sold { id, sold: true }).await,
        Do::NotSold { id } => overlay(&desk, Press::Sold { id, sold: false }).await,
        Do::Stop { id } => search(&desk, &id, true, |f, _| long_search::ask_stop(f)),
        Do::Pause { id } => search(&desk, &id, true, |f, _| long_search::ask_pause(f)),
        Do::Resume { id } => search(&desk, &id, true, |f, _| long_search::resume(f)),
        Do::Continue { id } => go_on(&desk, &id),
    };
    match done {
        Ok(()) => view(desk).await,
        Err(why) => failed(StatusCode::CONFLICT, &why),
    }
}

/// Starts a search again that stopped or whose program ended (the PC
/// restarted, say).
fn go_on(desk: &Counter, id: &str) -> Result<(), String> {
    // Held throughout, so that a second press waits and finds it started:
    // two of one search would write over each other's finds.
    let mut asked = desk.asked.lock().unwrap();
    let now = long_search::now();
    if asked.starting(id, now) {
        return Ok(());
    }
    search(desk, id, false, |file, state| {
        // Each takes up to half the processor and gigabytes of memory.
        let others = long_search::states(&desk.cache_dir);
        anyhow::ensure!(
            !others.iter().any(|(_, s)| long_search::runs(s, now)),
            "Another long search is running. Stop that one first."
        );
        let (config, cache) = (&desk.config_file, &desk.cache_dir);
        crate::long_control::start_again(config, cache, file, state, None).map(drop)
    })?;
    asked.started.insert(id.to_owned(), now);
    Ok(())
}

/// Something done to one of the long searches kept, which must be running or
/// not (`runs`) as when the button was drawn. `id` is looked for among them,
/// never made into a path.
fn search(
    desk: &Desk,
    id: &str,
    runs: bool,
    act: impl FnOnce(&Path, &LongState) -> anyhow::Result<()>,
) -> Result<(), String> {
    let kept = long_search::states(&desk.cache_dir);
    let (file, state) = kept
        .iter()
        .find(|(file, _)| super::view::search_id(file) == id)
        .ok_or("That search isn't there any more.")?;
    if long_search::runs(state, long_search::now()) != runs {
        return Err(if runs {
            "That search has ended meanwhile."
        } else {
            "That search is running already."
        }
        .into());
    }
    act(file, state).map_err(|e| format!("{e:#}"))
}

async fn overlay(desk: &Desk, press: Press) -> Result<(), String> {
    let (reply, said) = tokio::sync::oneshot::channel();
    (desk.overlay)(press, reply);
    match tokio::time::timeout(Duration::from_secs(10), said).await {
        Ok(Ok(done)) => done,
        _ => Err("The app on your PC didn't answer. Try again.".into()),
    }
}

async fn sign_in(req: Request<Incoming>, desk: &Desk) -> Answer {
    #[derive(Deserialize)]
    struct Typed {
        code: String,
    }
    let typed: Typed = match body(req).await {
        Ok(typed) => typed,
        Err(answer) => return *answer,
    };
    let entered = desk
        .sign_in
        .lock()
        .unwrap()
        .enter(&typed.code, long_search::now());
    match entered {
        Err(why) => {
            tracing::warn!("a wrong code was typed on the phone page");
            failed(StatusCode::FORBIDDEN, &why)
        }
        Ok(token) => {
            tracing::info!("a phone signed in to the phone page");
            let mut answer = json_answer(StatusCode::OK, &json!({}));
            // HttpOnly: no script can read it. Strict: no other site's page
            // can use it. Not `Secure`: inside Tailscale's encryption the
            // page itself is plain http, and the browser would drop it.
            let cookie = format!(
                "{COOKIE}={token}; Path=/; Max-Age={COOKIE_LASTS}; HttpOnly; SameSite=Strict"
            );
            answer.headers_mut().insert(
                header::SET_COOKIE,
                HeaderValue::from_str(&cookie).expect("letters and digits"),
            );
            answer
        }
    }
}

/// The token the phone sent.
fn token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find_map(|(name, value)| (name == COOKIE).then_some(value))
}

/// A POST's JSON. Only sent as JSON: a page of another site can make the
/// phone post a form, but not this type without asking this server first.
async fn body<T: serde::de::DeserializeOwned>(req: Request<Incoming>) -> Result<T, Box<Answer>> {
    let refused = |status, why| Err(Box::new(failed(status, why)));
    let json = req
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|t| t == "application/json");
    if !json {
        return refused(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Not from this page.");
    }
    // In good time too, or a body that never ends would hold its place.
    let read = Limited::new(req.into_body(), BODY_LIMIT).collect();
    let Ok(Ok(bytes)) = tokio::time::timeout(Duration::from_secs(10), read).await else {
        return refused(StatusCode::BAD_REQUEST, "That couldn't be read.");
    };
    serde_json::from_slice(&bytes.to_bytes())
        .or_else(|_| refused(StatusCode::BAD_REQUEST, "That couldn't be read."))
}

fn answered(status: StatusCode, kind: &'static str, body: impl Into<Bytes>) -> Answer {
    let mut answer = Response::new(Full::new(body.into()));
    *answer.status_mut() = status;
    let headers = answer.headers_mut();
    for (name, value) in [
        (header::CONTENT_TYPE, kind),
        // Nothing of the player's stays in the phone's cache.
        (header::CACHE_CONTROL, "no-store"),
        (header::CONTENT_SECURITY_POLICY, POLICY),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    answer
}

fn file(kind: &'static str, text: &'static str) -> Answer {
    answered(StatusCode::OK, kind, text)
}

/// One of the game's files from the cache; not found without the game.
async fn from_disk(kind: &'static str, path: std::path::PathBuf) -> Answer {
    let Ok(Ok(bytes)) = tokio::task::spawn_blocking(move || std::fs::read(path)).await else {
        return not_found();
    };
    let mut answer = answered(StatusCode::OK, kind, bytes);
    // The same for weeks, and the largest part of the page over a phone's
    // connection.
    answer.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=86400"),
    );
    answer
}

fn json_answer(status: StatusCode, value: &serde_json::Value) -> Answer {
    answered(status, "application/json", value.to_string())
}

fn failed(status: StatusCode, why: &str) -> Answer {
    json_answer(status, &json!({ "error": why }))
}

fn not_found() -> Answer {
    failed(StatusCode::NOT_FOUND, "There is nothing here.")
}

#[cfg(test)]
mod tests {
    use pricer_core::Config;

    use super::super::{Page, SignIn, start};
    use super::*;

    /// A page over an empty cache, whose overlay notes what it is handed.
    /// What the overlay was handed.
    type Pressed = Arc<Mutex<Vec<Press>>>;

    fn page(dir: &Path) -> (Page, Arc<Mutex<SignIn>>, Pressed) {
        let sign_in = Arc::new(Mutex::new(SignIn::load(dir)));
        let pressed = Arc::new(Mutex::new(Vec::new()));
        let noted = Arc::clone(&pressed);
        let desk = Desk {
            config_file: dir.join("config.toml"),
            cache_dir: dir.to_owned(),
            config: Box::new(Config::default),
            sign_in: Arc::clone(&sign_in),
            overlay: Arc::new(move |press, reply| {
                noted.lock().unwrap().push(press);
                let _ = reply.send(Ok(()));
            }),
        };
        (start(desk, 0).unwrap(), sign_in, pressed)
    }

    /// Sends a request as it is written and gives the whole answer. By hand:
    /// a client would tidy up the very addresses these tests try.
    fn ask(page: &Page, line: &str, headers: &[(&str, &str)], body: &str) -> String {
        use std::io::{Read as _, Write as _};
        let mut to = std::net::TcpStream::connect(("127.0.0.1", page.port)).unwrap();
        let mut text = format!("{line} HTTP/1.1\r\nHost: pc\r\nConnection: close\r\n");
        for (name, value) in headers {
            text += &format!("{name}: {value}\r\n");
        }
        text += &format!("Content-Length: {}\r\n\r\n{body}", body.len());
        to.write_all(text.as_bytes()).unwrap();
        let mut answer = String::new();
        to.read_to_string(&mut answer).unwrap();
        answer
    }

    fn status(answer: &str) -> u16 {
        answer.split(' ').nth(1).unwrap().parse().unwrap()
    }

    const JSON: (&str, &str) = ("Content-Type", "application/json");

    #[test]
    fn nothing_is_told_or_done_without_signing_in() {
        let dir = tempfile::tempdir().unwrap();
        let (page, sign_in, pressed) = page(dir.path());
        assert_eq!(status(&ask(&page, "GET /", &[], "")), 200);
        let read = r#"{"do":"read-shop"}"#;
        let press = |cookie: &str| {
            let headers = [JSON, ("Cookie", cookie)];
            status(&ask(&page, "POST /api/do", &headers, read))
        };
        for cookie in ["", "poe2_phone=", "poe2_phone=abc"] {
            let seen = ask(&page, "GET /api/view", &[("Cookie", cookie)], "");
            assert_eq!(status(&seen), 401);
            assert_eq!(press(cookie), 401);
        }
        // No code was asked for on the PC: none lets anybody in.
        let none = ask(&page, "POST /api/sign-in", &[JSON], r#"{"code":""}"#);
        assert_eq!(status(&none), 403);
        assert!(pressed.lock().unwrap().is_empty());

        let code = sign_in.lock().unwrap().new_code().unwrap();
        let typed = json!({ "code": code }).to_string();
        let entered = ask(&page, "POST /api/sign-in", &[JSON], &typed);
        assert_eq!(status(&entered), 200);
        let set = entered
            .lines()
            .find_map(|l| l.strip_prefix("set-cookie: "))
            .unwrap();
        assert!(set.contains("HttpOnly") && set.contains("SameSite=Strict"));
        let cookie = set.split(';').next().unwrap();
        assert_eq!(press(cookie), 200);
        assert_eq!(*pressed.lock().unwrap(), [Press::ReadShop]);
        // Another site's form.
        let form = ask(&page, "POST /api/do", &[("Cookie", cookie)], read);
        assert_eq!(status(&form), 415);
        // Forgotten on the PC: out at once.
        sign_in.lock().unwrap().forget_all().unwrap();
        assert_eq!(press(cookie), 401);
    }

    #[test]
    fn only_the_page_s_own_files_are_served_and_never_to_the_internet() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("session.dat"), "secret").unwrap();
        let (page, ..) = page(dir.path());
        for path in [
            "/session.dat",
            "/art/..%2f..%2fsession.dat",
            "/art/../../session.dat",
            "/art/menu-map.normal.png",
            "/art/coin.normal.png",
        ] {
            assert_eq!(status(&ask(&page, &format!("GET {path}"), &[], "")), 404);
        }
        let art = crate::game_ui::piece_file(dir.path(), "coin.normal.png");
        std::fs::create_dir_all(art.parent().unwrap()).unwrap();
        std::fs::write(art, "a picture").unwrap();
        let coin = ask(&page, "GET /art/coin.normal.png", &[], "");
        assert!(coin.ends_with("a picture"));
        let funnel = [("Tailscale-Funnel-Request", "?1")];
        assert_eq!(status(&ask(&page, "GET /", &funnel, "")), 403);
    }

    #[test]
    fn turned_off_it_answers_nobody() {
        let dir = tempfile::tempdir().unwrap();
        let (page, ..) = page(dir.path());
        let port = page.port;
        drop(page);
        // The thread ends in its own time.
        for _ in 0..100 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("still there");
    }

    /// The page asks for its pictures by the list's names.
    #[test]
    fn every_picture_the_page_names_is_served_and_in_the_game_s_list() {
        for name in ART {
            let (piece, state) = name.split_once('.').unwrap();
            let piece = crate::ui_art::piece(piece).unwrap_or_else(|| panic!("no {piece}"));
            let files = piece.files();
            assert!(
                files.iter().any(|f| f.name == format!("{name}.png")),
                "{state}"
            );
        }
        let used = [PAGE, STYLE, SCRIPT].concat();
        for part in used.split("/art/").skip(1) {
            if let Some((name, _)) = part.split_once(".png")
                && !name.contains('$')
            {
                assert!(ART.contains(&name), "{name} isn't served");
            }
        }
    }
}
