//! The phone page: a small web page, served by the app on the player's PC,
//! with what matters away from home: the long search, My shop, the upgrade
//! watch's finds and the flip finder's. Ches asked for it (2026-12-26) to
//! look in from work, where the PC at home is on.
//!
//! **Who can reach it.** Off until turned on, and then only this PC: the
//! server listens on 127.0.0.1 and nothing else, whatever the settings say.
//! Tailscale (a private network between a person's own devices) carries it to
//! the phone, by its own `serve` command (`tailscale.rs`), so the app never
//! opens a port to the home network or the internet, and Windows' firewall has
//! nothing to ask. A page that Tailscale's Funnel made public by mistake is
//! refused (`server.rs`). On top of that the page has a sign-in of its own
//! (`sign_in.rs`): another device on the same private network sees a box for
//! a code and nothing else.
//!
//! **What it can do.** It reads what the app keeps on disk, and a few presses
//! change something: a long search, "Did this sell?", reading the shop again.
//! It has no Travel, and what it sends is made of a fixed list of fields
//! (`view.rs`), so a key, a session or a seller's token has no way onto it.
//!
//! **One writer.** The shop's file belongs to the overlay's My shop tab, so
//! presses on the shop are handed to it (`Overlay`) and go by its pace and
//! the trade site's limits, as if the tab were open.

mod server;
mod sign_in;
#[cfg_attr(not(windows), allow(dead_code))]
pub mod tailscale;
mod view;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use pricer_core::Config;
use tokio::sync::oneshot;

pub use sign_in::SignIn;

/// A press on the page that only the overlay can carry out.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Press {
    /// Read the shop now.
    ReadShop,
    /// "Did this sell?", of the item with this listing id.
    Sold { id: String, sold: bool },
}

/// Where the overlay says how a press went.
pub type Reply = oneshot::Sender<Result<(), String>>;
/// Hands a press to the overlay.
pub type Overlay = Arc<dyn Fn(Press, Reply) + Send + Sync>;

/// What the server works with.
pub struct Desk {
    /// For a long search started again: it reads the settings itself.
    pub config_file: PathBuf,
    pub cache_dir: PathBuf,
    /// The settings as they are now: asked each time, as they change while
    /// the page is up.
    pub config: Box<dyn Fn() -> Config + Send + Sync>,
    pub sign_in: Arc<Mutex<SignIn>>,
    pub overlay: Overlay,
}

/// The page, being served. Dropping it stops it.
pub struct Page {
    pub port: u16,
    _stop: oneshot::Sender<()>,
}

/// Starts serving on 127.0.0.1 (`port` 0: any free one), on a thread of its
/// own: the page must answer while the overlay is busy, and must not hold up
/// a price check.
pub fn start(desk: Desk, port: u16) -> Result<Page> {
    // Bound here and not on the thread, so that a port in use is an answer
    // to whoever turned the page on.
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
        .with_context(|| format!("port {port} on this PC is in use by another program"))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (stop, stopped) = oneshot::channel();
    std::thread::Builder::new()
        .name("phone page".into())
        .spawn(move || {
            runtime.block_on(async {
                tokio::select! {
                    () = server::serve(listener, desk) => {}
                    // Also when the page is dropped.
                    _ = stopped => {}
                }
            });
            // A file being read must not keep the program from closing.
            runtime.shutdown_background();
        })?;
    tracing::info!(port, "the phone page is on");
    Ok(Page { port, _stop: stop })
}

/// `poe2-pricer phone`: the page without the overlay, for agents and tests,
/// until stopped. Prints a code to sign in with.
pub fn run(config: Config, config_file: PathBuf, cache_dir: PathBuf, port: u16) -> Result<()> {
    let sign_in = Arc::new(Mutex::new(SignIn::load(&cache_dir)));
    let code = sign_in.lock().unwrap().new_code()?;
    let page = start(
        Desk {
            config_file,
            cache_dir,
            config: Box::new(move || config.clone()),
            sign_in,
            overlay: Arc::new(|_, reply| {
                let _ = reply.send(Err("The app isn't open on your PC.".into()));
            }),
        },
        port,
    )?;
    println!("http://127.0.0.1:{}/  code: {code}", page.port);
    loop {
        std::thread::park();
    }
}
