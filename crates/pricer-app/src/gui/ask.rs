//! The "Orbglass Agent" window: a chat about the character being played, where
//! Claude looks things up with the app's own tools (`crate::ask`).
//!
//! It is mostly for friends of Ches's, who used to ask Ches, who asked
//! Claude in another program and carried the answers back (Ches,
//! 2026-12-26). So it takes for granted that whoever sits here knows neither
//! what an API key is nor what a tool is: a first screen that says where to
//! get a key and what it costs, questions to start from, and otherwise a
//! box to type in.
//!
//! What it never does by itself: change the build or a rotation, remember
//! something of the player for later chats, or send a bug report. Those show in a box in the chat, in the app's own words and
//! numbers, and wait for a button. Nothing is ever saved from here: a change
//! goes into the build's plan, like one made in any of the build windows.
//!
//! The window asks and shows; talking to Claude is a task on the worker's
//! threads ([`run`]), which speaks to the window through a channel. What
//! only the app can do (change the plan, open a page) is left in
//! [`AskWindow::take_dos`].
//!
//! The items an answer names are links (Ches, 2026-12-27): pointing at one
//! shows it, and a click opens its listing, checks its price or shows it
//! among the character's. Which names are items, and where each leads, is
//! `pricer_core::ask::goods`'s to say, from what the tools found; Claude
//! gives no addresses. The pages a web search rests on are listed under the
//! answer, each with the site's own name, as their titles are strangers'.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use eframe::egui::{self, Color32, RichText, Ui};
use pricer_core::ask::cost::{Brain, dollars_text};
use pricer_core::ask::goods::{self, Click, Good, Goods, Kind, linked};
use pricer_core::ask::memory::{Memory, Remember};
use pricer_core::ask::report::{LONGEST_BODY, LONGEST_TITLE, redact};
use pricer_core::ask::{self, Piece, Proposal, STARTERS, Step};
use pricer_core::pob::Change;
use pricer_core::trade::FetchResult;
use pricer_net::claude::{Chat, Claude, ClaudeError, Event, Hands, Key};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::panel::{BAD, MUTED, PRICE};
use crate::ask::{Preview, RotationPreview, Tools};

pub const WINDOW_TITLE: &str = pricer_core::ask::NAME;

/// The bit set in the id of a change this window makes to the plan.
pub const ASK: u64 = 1 << 46;

/// Where a key is made.
const KEY_PAGE: &str = "https://platform.claude.com/settings/keys";

const NOT_REMEMBERED: &str = "The player said no. Nothing was remembered or forgotten. Don't propose it again unless they ask.";

const DECLINED: &str =
    "The player said no. Nothing was changed. Don't propose it again unless they ask.";

/// Where the encrypted key lives: beside the cache folder, as the session
/// (`super::session`) does, never in the config, which people send around.
pub fn key_file(cache_dir: &Path) -> PathBuf {
    cache_dir.parent().unwrap_or(cache_dir).join("claude.dat")
}

fn load_key(file: &Path) -> Option<Key> {
    let sealed = std::fs::read(file).ok()?;
    let plain = super::session::unprotect(&sealed).ok()?;
    Key::new(std::str::from_utf8(&plain).ok()?)
}

fn save_key(file: &Path, key: &Key) -> anyhow::Result<()> {
    let sealed = super::session::protect(key.expose().as_bytes())?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(file, sealed)?;
    Ok(())
}

/// What the app does for the window.
#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    /// Make a change to the build's plan; its answer comes back through
    /// [`AskWindow::edit_answered`].
    Change(Change),
    /// Add the rotation in this code to the build's own, or put it in the
    /// place of the one named.
    Rotation {
        code: String,
        replaces: Option<String>,
    },
    Open(String),
    /// Open this listing's own page, which has to be looked up first; how
    /// that went comes back through [`AskWindow::listing_opened`].
    Listing(Box<FetchResult>),
    /// Check this item text's price.
    Price(String),
    /// Show the character's items.
    Items,
    Copy(String),
    Best(bool),
}

/// A line of the chat.
enum Entry {
    /// A question: what was typed, and the items pasted with it.
    You(String, Vec<Good>),
    Claude(String),
    /// A tool used: `None` while it runs, then whether it worked.
    Tool(String, Option<bool>),
    /// The web pages the answer above rests on: title and address.
    Sources(Vec<(String, String)>),
    /// How a proposal ended, or what went wrong.
    Note {
        text: String,
        bad: bool,
        link: Option<String>,
    },
}

/// What waits for the player's yes.
enum Card {
    Build {
        why: String,
        preview: Preview,
        changes: Vec<Change>,
    },
    Rotation {
        why: String,
        /// The name of the one it takes the place of.
        replaces: Option<String>,
        preview: RotationPreview,
    },
    Remember {
        ask: Remember,
        /// The words of the one it corrects or forgets, once the window has
        /// looked it up: the task that asks doesn't know what is kept now.
        was: Option<String>,
    },
    Report {
        title: String,
        body: String,
        /// Said under it: something private was taken out, it failed...
        note: Option<String>,
        sending: bool,
    },
}

struct Asked {
    card: Card,
    /// Claude's answer to its tool: what the player decided.
    reply: oneshot::Sender<Result<String, String>>,
}

/// Changes agreed to and on their way into the plan, one at a time.
struct Applying {
    left: usize,
    failed: Vec<String>,
    reply: oneshot::Sender<Result<String, String>>,
}

/// From the task to the window.
enum Said {
    Event(Event),
    /// The items in a tool's answer.
    Found(Vec<Good>),
    Asked(Asked),
    ReportSent(Result<String, String>),
    Done(Result<(), ClaudeError>),
}

/// The question being answered.
struct Running {
    task: tokio::task::AbortHandle,
    said: Receiver<Said>,
    tell: Sender<Said>,
    /// The build it is about: a yes must not change another character's.
    build: Option<PathBuf>,
}

pub struct AskWindow {
    pub open: bool,
    key_file: PathBuf,
    /// The key may be read and written (not on a scripted run on the
    /// player's own files).
    keep: bool,
    key: Option<Key>,
    /// The key screen is shown though there is a key: to change it.
    changing_key: bool,
    typed_key: String,
    key_problem: Option<String>,

    /// What it remembers of the player, and where that is kept.
    memory: Memory,
    memory_file: PathBuf,
    /// The list of it is shown in the chat's place.
    showing_memory: bool,
    /// "Forget everything" was pressed once.
    forget_all: bool,
    memory_problem: Option<String>,

    contact: String,
    tools: Tools,
    /// Words that must not be in a report: characters, the account, the
    /// PC's user.
    names: Vec<String>,
    brain: Brain,

    entries: Vec<Entry>,
    /// The items this chat's tools found: what its answers link to.
    goods: Goods,
    /// The item whose listing is being looked up to be opened.
    opening: Option<String>,
    /// The conversation as Claude has it, shared with the task: it stays
    /// when a question is stopped.
    chat: Arc<tokio::sync::Mutex<Chat>>,
    spent: f64,
    /// The cost is on show. Hidden until asked for (Ches, 2026-12-27): a
    /// running total beside the question makes people think about money and
    /// not about their character. It is counted all the same.
    show_cost: bool,
    long: bool,
    /// The last question has no answer yet and can be tried again.
    can_retry: bool,
    typed: String,
    /// The items pasted into the question, shown as their names.
    pasted: Vec<Good>,
    question: Question,
    running: Option<Running>,
    asked: Option<Asked>,
    applying: Option<Applying>,
    dos: Vec<Do>,
    /// The height the part under the chat took last frame.
    footer: f32,
    /// The typing box is to take the keyboard.
    focus: bool,
    runtime: tokio::runtime::Handle,
}

impl AskWindow {
    pub fn new(
        config_file: PathBuf,
        cache_dir: PathBuf,
        keep: bool,
        runtime: tokio::runtime::Handle,
    ) -> AskWindow {
        let key_file = key_file(&cache_dir);
        let memory_file = crate::ask::memory_file(&cache_dir);
        AskWindow {
            open: false,
            key: keep.then(|| load_key(&key_file)).flatten(),
            key_file,
            keep,
            changing_key: false,
            typed_key: String::new(),
            key_problem: None,
            memory: if keep {
                crate::ask::load_memory(&memory_file)
            } else {
                Memory::default()
            },
            memory_file,
            showing_memory: false,
            forget_all: false,
            memory_problem: None,
            contact: String::new(),
            tools: Tools {
                config: config_file,
                cache_dir,
                build: None,
            },
            names: Vec::new(),
            brain: Brain::default(),
            entries: Vec::new(),
            goods: Goods::default(),
            opening: None,
            chat: Arc::default(),
            spent: 0.0,
            show_cost: false,
            long: false,
            can_retry: false,
            typed: String::new(),
            pasted: Vec::new(),
            question: Question::default(),
            running: None,
            asked: None,
            applying: None,
            dos: Vec::new(),
            footer: 90.0,
            focus: true,
            runtime,
        }
    }

    pub fn configure(
        &mut self,
        config: &pricer_core::Config,
        build: Option<PathBuf>,
        names: Vec<String>,
    ) {
        self.contact.clone_from(&config.contact_email);
        self.brain = if config.ask_best {
            Brain::Best
        } else {
            Brain::Cheaper
        };
        self.tools.build = build;
        self.names = names;
        if !config.shop_account.trim().is_empty() {
            self.names.push(config.shop_account.trim().to_owned());
        }
        for var in ["USERNAME", "USER"] {
            self.names.extend(std::env::var(var).ok());
        }
    }

    pub fn take_dos(&mut self) -> Vec<Do> {
        std::mem::take(&mut self.dos)
    }

    fn sending(&self) -> bool {
        matches!(&self.asked, Some(a) if matches!(a.card, Card::Report { sending: true, .. }))
    }

    /// Whether an answer, a change or a report is under way: a restart would
    /// lose it, the paid part of an answer with it. One waiting for the
    /// player's yes is under way too: Claude goes on from there.
    pub fn busy(&self) -> bool {
        self.running.is_some() || self.applying.is_some() || self.sending() || !self.dos.is_empty()
    }

    /// Whether nothing is going on (a harness's "ready"). Waiting for the
    /// player is nothing going on.
    pub fn settled(&self) -> bool {
        self.applying.is_none()
            && !self.sending()
            && self.opening.is_none()
            && (self.running.is_none() || self.asked.is_some())
            && self.dos.is_empty()
    }

    /// For the harness. Never the key, only whether there is one.
    pub fn state(&self) -> Value {
        json!({
            "open": self.open,
            "key": self.key.is_some(),
            "model": self.brain.model(),
            "running": self.running.is_some(),
            "spent": self.spent,
            "can_retry": self.can_retry,
            "opening": self.opening,
            "memory": self.memory.notes.iter().map(|n| &n.text).collect::<Vec<_>>(),
            "question": {
                "items": item_names(&self.pasted),
                "scrolls": self.question.more() > 1.0,
                // How much is out of sight above and below, in points. The
                // numbers, so that a failed check says how far off it was.
                "above": self.question.down.round(),
                "below": (self.question.more() - self.question.down).max(0.0).round(),
            },
            "card": self.asked.as_ref().map(|a| match &a.card {
                Card::Build { preview, .. } => json!({ "kind": "build", "lines": preview.lines, "effects": preview.effects }),
                Card::Rotation { replaces, preview, .. } => json!({
                    "kind": "rotation", "name": preview.name, "replaces": replaces, "steps": preview.steps,
                    "settings": preview.settings, "was": preview.was, "effects": preview.effects,
                }),
                Card::Remember { ask, was } => json!({ "kind": "remember", "text": ask.text, "was": was }),
                Card::Report { title, body, note, .. } => json!({ "kind": "report", "title": title, "body": body, "note": note }),
            }),
            "chat": self.entries.iter().map(|e| match e {
                Entry::You(t, items) => json!({ "you": t, "items": item_names(items) }),
                Entry::Claude(t) => json!({ "claude": t, "links": links(t, &self.goods),
                    "coins": ask::coins::coins(t).into_iter().filter_map(|c| c.1).collect::<Vec<_>>(),
                    "for_sale": goods::for_sale(t, &self.goods).iter().map(|g| &g.name).collect::<Vec<_>>() }),
                Entry::Sources(pages) => json!({ "sources": pages }),
                Entry::Tool(t, ok) => json!({ "tool": t, "ok": ok }),
                Entry::Note { text, bad, link } => json!({ "note": text, "bad": bad, "link": link }),
            }).collect::<Vec<_>>(),
        })
    }

    fn note(&mut self, text: impl Into<String>, bad: bool) {
        self.entries.push(Entry::Note {
            text: text.into(),
            bad,
            link: None,
        });
    }

    /// Asks `question`, or with `None` lets Claude go on with the last.
    fn ask(&mut self, question: Option<(String, Vec<Good>)>, ctx: &egui::Context) {
        let Some(key) = self.key.clone() else { return };
        if self.running.is_some() {
            return;
        }
        let question = question.map(|(typed, items)| {
            let copied: Vec<&str> = items.iter().filter_map(copied).collect();
            let whole = goods::with_items(&typed, &copied);
            // Claude's answer is likely to name them.
            self.goods.add(items.clone());
            self.entries.push(Entry::You(typed, items));
            whole
        });
        self.can_retry = false;
        let (tell, said) = channel();
        let out = Out {
            tell: tell.clone(),
            ctx: ctx.clone(),
        };
        let task = self
            .runtime
            .spawn(run(
                key,
                self.contact.clone(),
                Arc::clone(&self.chat),
                question,
                self.brain,
                Player {
                    tools: self.tools.clone(),
                    names: self.names.clone(),
                    memory: self.memory.words(),
                    out: out.clone(),
                },
                out,
            ))
            .abort_handle();
        self.running = Some(Running {
            task,
            said,
            tell,
            build: self.tools.build.clone(),
        });
    }

    fn stop(&mut self) {
        if let Some(r) = self.running.take() {
            r.task.abort();
        }
        self.asked = None;
        self.applying = None;
        self.end_tools();
        self.can_retry = true;
        self.note("Stopped.", false);
    }

    /// No tool is running any more: one still shown so (a web search that
    /// was to follow another tool) never came to anything.
    fn end_tools(&mut self) {
        for e in &mut self.entries {
            if let Entry::Tool(_, ok @ None) = e {
                *ok = Some(false);
            }
        }
    }

    fn new_chat(&mut self) {
        if let Some(r) = self.running.take() {
            r.task.abort();
        }
        // A chat of its own, not this one emptied: the task just told to
        // stop may still hold it.
        self.chat = Arc::default();
        self.entries.clear();
        self.goods = Goods::default();
        self.asked = None;
        self.applying = None;
        self.spent = 0.0;
        self.long = false;
        self.can_retry = false;
        self.focus = true;
    }

    /// What the task has said since the last frame. Called every frame, the
    /// window open or not: an answer goes on while it is closed.
    pub fn listen(&mut self) {
        while let Some(said) = self.running.as_ref().and_then(|r| r.said.try_recv().ok()) {
            match said {
                Said::Event(Event::Reply) => self.entries.push(Entry::Claude(String::new())),
                Said::Event(Event::Text(t)) => {
                    if let Some(Entry::Claude(text)) = self.entries.last_mut() {
                        text.push_str(&t);
                    }
                }
                Said::Event(Event::Tool(t)) => self.entries.push(Entry::Tool(t, None)),
                // By its name: a web search can wait while others run.
                Said::Event(Event::ToolDone { tool, ok }) => {
                    if let Some(Entry::Tool(_, done)) = self
                        .entries
                        .iter_mut()
                        .rev()
                        .find(|e| matches!(e, Entry::Tool(t, None) if *t == tool))
                    {
                        *done = Some(ok);
                    }
                }
                Said::Event(Event::Source { title, url }) => {
                    if !matches!(self.entries.last(), Some(Entry::Sources(_))) {
                        self.entries.push(Entry::Sources(Vec::new()));
                    }
                    if let Some(Entry::Sources(pages)) = self.entries.last_mut()
                        && !pages.iter().any(|(_, u)| *u == url)
                    {
                        pages.push((title, url));
                    }
                }
                Said::Event(Event::Spent(dollars)) => self.spent = dollars,
                Said::Found(goods) => self.goods.add(goods),
                Said::Asked(asked) => self.put(asked),
                Said::ReportSent(sent) => self.report_sent(sent),
                Said::Done(done) => {
                    self.running = None;
                    self.end_tools();
                    self.focus = true;
                    if let Ok(chat) = self.chat.try_lock() {
                        self.long = chat.long();
                        self.can_retry = done.is_err() && chat.unanswered();
                    }
                    if let Err(e) = done {
                        tracing::warn!(error = %e, "the chat's question has no answer");
                        self.note(e.to_string(), true);
                        // The way out of these two is the key screen.
                        if e == ClaudeError::BadKey {
                            self.changing_key = true;
                            self.key_problem = Some(e.to_string());
                        }
                    }
                }
            }
        }
    }

    /// The player clicked an item's name.
    fn pressed(&mut self, good: Good) {
        match good.click {
            Click::Listing(result) => {
                // One lookup at a time: each is a search on the trade site.
                if self.opening.is_none() {
                    self.opening = Some(good.name);
                    self.dos.push(Do::Listing(result));
                }
            }
            Click::Page(url) => self.dos.push(Do::Open(url)),
            Click::Items => self.dos.push(Do::Items),
            Click::Price(text) => self.dos.push(Do::Price(text)),
            Click::Nothing => {}
        }
    }

    /// The page of the listing clicked, or why there is none.
    pub fn listing_opened(&mut self, page: Result<String, String>) {
        let name = self.opening.take().unwrap_or_default();
        match page {
            Ok(url) => self.dos.push(Do::Open(url)),
            Err(e) => self.note(format!("{name} couldn't be opened: {e}"), true),
        }
    }

    /// Something for the player to decide, unless it is plain already that
    /// it can't be done: then Claude is told, and the player isn't asked.
    fn put(&mut self, mut asked: Asked) {
        if let Card::Remember { ask, was } = &mut asked.card {
            if let Err(why) = self.memory.allows(ask) {
                let _ = asked.reply.send(Err(why));
                return;
            }
            let old = ask.replaces.and_then(|id| self.memory.find(id));
            *was = old.map(|n| n.text.clone());
        }
        // Else the card would wait out of sight, behind the list.
        self.showing_memory = false;
        self.asked = Some(asked);
    }

    /// The player's yes to something remembered or forgotten.
    fn remember(&mut self, ask: &Remember) -> Result<String, String> {
        // They may have deleted the one it corrects while the card waited.
        let kept = self.memory.apply(ask).inspect_err(|_| {
            self.note("That was deleted meanwhile, so nothing was changed.", true);
        })?;
        let saved = self.save_memory();
        let what = match kept {
            Some(id) => format!("The player agreed: remembered as number {id}"),
            None => "The player agreed: it is forgotten".to_owned(),
        };
        if let Err(e) = saved {
            self.note(
                format!("The agent knows until the app closes, but it couldn't be saved: {e}"),
                true,
            );
            return Ok(format!("{what}, but it couldn't be saved for later: {e}"));
        }
        let note = if kept.is_some() {
            "Remembered. You can see or delete it with the Memory button."
        } else {
            "Forgotten."
        };
        self.note(note, false);
        Ok(format!("{what}. Later chats begin with it."))
    }

    fn save_memory(&self) -> Result<(), String> {
        if !self.keep {
            return Ok(());
        }
        crate::ask::save_memory(&self.memory_file, &self.memory).map_err(|e| {
            tracing::warn!(error = %format!("{e:#}"), "what the agent remembers wasn't kept");
            format!("{e:#}")
        })
    }

    /// Deleted by the player in the list: one, or with `None` all of it.
    fn forget(&mut self, id: Option<u32>) {
        match id {
            Some(id) => self.memory.forget(id),
            None => self.memory.forget_all(),
        }
        self.forget_all = false;
        self.memory_problem = self
            .save_memory()
            .err()
            .map(|e| format!("It couldn't be deleted from this PC, so it will be back: {e}"));
    }

    /// The player's yes to a change, a rotation or something to remember.
    fn agree(&mut self) {
        let Some(asked) = self.asked.take() else {
            return;
        };
        let same_build = self
            .running
            .as_ref()
            .is_some_and(|r| r.build == self.tools.build);
        match asked.card {
            Card::Report { .. } => {}
            // About the player, whichever character they are on.
            Card::Remember { ask, .. } => {
                let told = self.remember(&ask);
                let _ = asked.reply.send(told);
            }
            _ if !same_build => {
                let why = "You're on another character now, so nothing was changed.";
                self.note(why, true);
                let _ = asked.reply.send(Err(
                    "The player changed character meanwhile. Nothing was changed.".into(),
                ));
            }
            Card::Build { changes, .. } => {
                self.applying = Some(Applying {
                    left: changes.len(),
                    failed: Vec::new(),
                    reply: asked.reply,
                });
                self.dos.extend(changes.into_iter().map(Do::Change));
            }
            Card::Rotation {
                replaces, preview, ..
            } => {
                let name = &preview.name;
                let (note, told) = match &replaces {
                    Some(old) => (
                        format!(
                            "Changed \"{old}\" in your skill rotations. It's in My character, on the Skill rotation tab."
                        ),
                        "The player agreed: it has taken the old one's place, and is the one shown on My character's Skill rotation tab.",
                    ),
                    None => (
                        format!(
                            "Added \"{name}\" to your skill rotations. It's in My character, on the Skill rotation tab."
                        ),
                        "The player agreed: it is added beside their own rotations, and shown on My character's Skill rotation tab.",
                    ),
                };
                self.dos.push(Do::Rotation {
                    code: preview.code,
                    replaces,
                });
                self.note(note, false);
                let _ = asked.reply.send(Ok(told.into()));
            }
        }
    }

    fn decline(&mut self) {
        if let Some(asked) = self.asked.take() {
            self.note("You said no. Nothing was changed.", false);
            let told = match asked.card {
                Card::Remember { .. } => NOT_REMEMBERED,
                _ => DECLINED,
            };
            let _ = asked.reply.send(Ok(told.into()));
        }
    }

    /// PoB made (or refused) one of the changes agreed to.
    pub fn edit_answered(&mut self, failed: Option<String>) {
        let Some(a) = &mut self.applying else { return };
        a.left = a.left.saturating_sub(1);
        a.failed.extend(failed);
        if a.left > 0 {
            return;
        }
        let Some(a) = self.applying.take() else {
            return;
        };
        if a.failed.is_empty() {
            self.note(
                "Added to your build's plan. You can undo, save or discard it in My character.",
                false,
            );
            let _ = a.reply.send(Ok(
                "The player agreed and the changes are in the build's plan, not saved yet: they \
                 can undo, save or discard it in My character."
                    .into(),
            ));
        } else {
            let why = a.failed.join("; ");
            self.note(format!("Not all of it could be done: {why}"), true);
            let _ = a.reply.send(Err(format!(
                "The player agreed, but some changes failed: {why}"
            )));
        }
    }

    /// Send pressed: what is sent is what the player sees, so if anything
    /// private was typed in, it is taken out in the box and Send has to be
    /// pressed again.
    fn send_report(&mut self) {
        let names = self.names.clone();
        let contact = self.contact.clone();
        let Some(Asked {
            card:
                Card::Report {
                    title,
                    body,
                    note,
                    sending,
                },
            ..
        }) = &mut self.asked
        else {
            return;
        };
        let clean = |text: &str, most: usize| -> String {
            redact(text.trim(), &names).chars().take(most).collect()
        };
        let (t, b) = (clean(title, LONGEST_TITLE), clean(body, LONGEST_BODY));
        if t.is_empty() || b.is_empty() {
            *note = Some("Write a title and what happened first.".into());
            return;
        }
        if (t.as_str(), b.as_str()) != (title.trim(), body.trim()) {
            (*title, *body) = (t, b);
            *note = Some(
                "Something private was in it (or it was too long). It's taken out: look it over and press Send again.".into(),
            );
            return;
        }
        *sending = true;
        *note = None;
        let Some(tell) = self.running.as_ref().map(|r| r.tell.clone()) else {
            return;
        };
        self.runtime.spawn(async move {
            let sent = pricer_net::report::send(&crate::ask::relay(), &contact, &t, &b).await;
            let _ = tell.send(Said::ReportSent(sent.map_err(|e| e.to_string())));
        });
    }

    fn report_sent(&mut self, sent: Result<String, String>) {
        match sent {
            Ok(url) => {
                tracing::info!(%url, "a bug report sent");
                if let Some(asked) = self.asked.take() {
                    let _ = asked
                        .reply
                        .send(Ok(format!("The player sent the report. It is at {url}")));
                }
                self.entries.push(Entry::Note {
                    text: "Your report was sent. Thank you!".into(),
                    bad: false,
                    link: Some(url),
                });
            }
            Err(e) => {
                tracing::warn!(error = %e, "a bug report not sent");
                if let Some(Asked {
                    card: Card::Report { note, sending, .. },
                    ..
                }) = &mut self.asked
                {
                    *sending = false;
                    *note = Some(format!(
                        "It couldn't be sent: {e}. You can copy it and send it yourself."
                    ));
                }
            }
        }
    }

    fn save_typed_key(&mut self) {
        let Some(key) = Key::new(&self.typed_key) else {
            self.key_problem =
                Some("That isn't an Anthropic key. It starts with sk-ant- and is about 100 characters long: copy all of it.".into());
            return;
        };
        self.key_problem = None;
        if self.keep
            && let Err(e) = save_key(&self.key_file, &key)
        {
            tracing::warn!(error = %format!("{e:#}"), "the Claude key wasn't kept");
            // In the chat, not under the key's box: that screen closes now,
            // as the key does work.
            self.note(
                "The key works until the app closes: it couldn't be saved.",
                true,
            );
        }
        self.key = Some(key);
        self.typed_key.clear();
        self.changing_key = false;
        self.focus = true;
    }

    fn forget_key(&mut self) {
        if self.keep
            && let Err(e) = std::fs::remove_file(&self.key_file)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            self.key_problem = Some(format!("The key couldn't be deleted: {e}"));
            return;
        }
        self.new_chat();
        self.key = None;
        self.changing_key = false;
        self.key_problem = None;
    }
}

/// The way from the task to the window, which is woken to look.
#[derive(Clone)]
struct Out {
    tell: Sender<Said>,
    ctx: egui::Context,
}

impl Out {
    fn say(&self, said: Said) {
        let _ = self.tell.send(said);
        self.ctx.request_repaint();
    }
}

/// Claude's hands when a player is there: tools run, and what changes
/// anything is put to them.
struct Player {
    tools: Tools,
    names: Vec<String>,
    /// What is remembered of them, in words for a new chat.
    memory: Option<String>,
    out: Out,
}

impl Hands for Player {
    async fn take(&mut self, step: Step) -> Result<String, String> {
        let card = match step {
            Step::Run(run) => {
                let (answer, goods) = self.tools.run_and_learn(&run).await?;
                // Before Claude has the answer, so that its first words
                // about an item are a link already.
                self.out.say(Said::Found(goods));
                return Ok(answer);
            }
            // Tried first: the player isn't asked about what can't be done.
            Step::Ask(Proposal::Build { why, changes }) => Card::Build {
                preview: self.tools.preview(&changes).await?,
                why,
                changes,
            },
            Step::Ask(Proposal::Rotation {
                why,
                replaces,
                rotation,
            }) => Card::Rotation {
                preview: self
                    .tools
                    .preview_rotation(&rotation, replaces.as_deref())
                    .await?,
                why,
                replaces,
            },
            Step::Ask(Proposal::Remember(ask)) => Card::Remember { ask, was: None },
            Step::Ask(Proposal::Report(report)) => Card::Report {
                title: report.title(&self.names),
                body: report.body(pricer_net::VERSION, &self.names),
                note: None,
                sending: false,
            },
        };
        let (reply, answer) = oneshot::channel();
        self.out.say(Said::Asked(Asked { card, reply }));
        answer
            .await
            .unwrap_or_else(|_| Err("The question was closed without an answer.".into()))
    }
}

async fn run(
    key: Key,
    contact: String,
    chat: Arc<tokio::sync::Mutex<Chat>>,
    question: Option<String>,
    brain: Brain,
    mut player: Player,
    out: Out,
) {
    let done = async {
        let claude = Claude::new(&key, &contact, &crate::ask::url())?
            .playing(crate::pob_copy::game_version(&player.tools.cache_dir))
            .knowing(player.memory.take());
        let mut chat = chat.lock().await;
        claude
            .answer(&mut chat, question.as_deref(), brain, &mut player, |e| {
                out.say(Said::Event(e));
            })
            .await
    }
    .await;
    // The lock is let go by now: the window reads the chat when told.
    out.say(Said::Done(done));
}

/// The window, over the game. Unlike the build windows it takes the
/// keyboard when clicked, as the Trader's does: it is there to type in.
pub fn window(ctx: &egui::Context, w: &mut AskWindow, fold: &mut super::title_bar::Fold) {
    let builder = super::title_bar::undecorated(egui::ViewportBuilder::default())
        .with_title(WINDOW_TITLE)
        .with_always_on_top()
        .with_inner_size([520.0, 680.0])
        .with_min_inner_size(fold.least([360.0, 320.0]));
    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("ask claude"),
        builder,
        |ui, _class| {
            let bar = super::title_bar::show(ui, WINDOW_TITLE, fold);
            if bar.closed {
                w.open = false;
                return;
            }
            if bar.folded {
                return;
            }
            egui::CentralPanel::default().show(ui, |ui| {
                super::look::across(ui, |ui| {
                    let height = ui.available_height();
                    contents(ui, w, height);
                })
            });
            super::title_bar::resize_edges(ui);
        },
    );
}

/// The chat, `height` tall in all: in its window, or in the panel for a
/// harness run.
pub fn contents(ui: &mut Ui, w: &mut AskWindow, height: f32) {
    if w.key.is_none() || w.changing_key {
        egui::ScrollArea::vertical()
            .id_salt("ask key")
            .max_height(height)
            .show(ui, |ui| key_screen(ui, w));
        return;
    }
    if w.showing_memory {
        egui::ScrollArea::vertical()
            .id_salt("ask memory")
            .max_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| memory_screen(ui, w));
        return;
    }
    let mut starter = None;
    // The box and what's under it stay at the bottom; their height is what
    // it was last frame (it changes only as the typed text wraps).
    let room = (height - w.footer).max(80.0);
    egui::ScrollArea::vertical()
        .id_salt("ask chat")
        .max_height(room)
        .min_scrolled_height(room)
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .show(ui, |ui| {
            if w.entries.is_empty() {
                starter = welcome(ui);
            }
            let mut press = None;
            for (i, entry) in w.entries.iter().enumerate() {
                press = show_entry(ui, entry, &w.goods, i).or(press);
            }
            match press {
                Some(Pressed::Page(url)) => w.dos.push(Do::Open(url)),
                Some(Pressed::Item(good)) => w.pressed(good),
                None => {}
            }
            if let Some(name) = &w.opening {
                spinning(ui, &format!("Finding {name} on the trade site..."));
            }
            card(ui, w);
            waiting(ui, w);
        });
    let bottom = ui
        .scope(|ui| {
            super::look::separator(ui);
            footer(ui, w, height);
        })
        .response
        .rect
        .height();
    w.footer = bottom + ui.spacing().item_spacing.y;
    if let Some(q) = starter {
        w.ask(Some((q.to_owned(), Vec::new())), &ui.ctx().clone());
    }
}

fn wrapped(ui: &mut Ui, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.add(egui::Label::new(text).wrap())
}

fn key_screen(ui: &mut Ui, w: &mut AskWindow) {
    wrapped(
        ui,
        "The Orbglass Agent is an AI that can look at your character, work out what a change would do and check prices, all with this app's own tools. It runs on Claude, made by Anthropic.",
    );
    ui.add_space(8.0);
    wrapped(
        ui,
        "It needs a key of your own from Anthropic. You pay them for what you use: usually a few cents a question, more when it has a lot to look up, and about a cent more each time it searches the web. You can look up what a chat has cost so far whenever you like.",
    );
    ui.add_space(12.0);
    ui.label(RichText::new("1. Get a key").strong());
    wrapped(
        ui,
        "Make an account on Anthropic's page, add a little credit ($5 goes a long way), and press Create key.",
    );
    if ui
        .button("Open the key page")
        .on_hover_text(KEY_PAGE)
        .clicked()
    {
        w.dos.push(Do::Open(KEY_PAGE.into()));
    }
    ui.add_space(12.0);
    ui.label(RichText::new("2. Paste it here").strong());
    let typed = ui.add(
        egui::TextEdit::singleline(&mut w.typed_key)
            .password(true)
            .hint_text("sk-ant-...")
            .desired_width(f32::INFINITY),
    );
    let entered = typed.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let mut forget = false;
    ui.horizontal(|ui| {
        let can = !w.typed_key.trim().is_empty();
        if ui.add_enabled(can, egui::Button::new("Save key")).clicked() || (entered && can) {
            w.save_typed_key();
        }
        if w.key.is_some() {
            if ui.button("Cancel").clicked() {
                w.changing_key = false;
                w.key_problem = None;
                w.typed_key.clear();
            }
            forget = ui
                .button("Forget my key")
                .on_hover_text("Deletes the key from this PC")
                .clicked();
        }
    });
    if forget {
        w.forget_key();
    }
    if let Some(p) = &w.key_problem {
        wrapped(ui, RichText::new(p).color(BAD));
    }
    ui.add_space(12.0);
    wrapped(
        ui,
        RichText::new(
            "The key is stored encrypted on this PC and goes only to Anthropic. So do your questions, and what the tools say about your character while answering them.",
        )
        .small()
        .color(MUTED),
    );
}

/// All that the agent remembers of the player, each with a way to delete it.
fn memory_screen(ui: &mut Ui, w: &mut AskWindow) {
    ui.label(RichText::new("What the agent remembers about you").strong());
    wrapped(
        ui,
        "It knows these in every new chat. It only remembers what you agreed to: tell it in the chat what you want or never want, and it asks whether to keep it.",
    );
    ui.add_space(8.0);
    let mut forget = None;
    for note in &w.memory.notes {
        ui.push_id(note.id, |ui| {
            ui.horizontal_top(|ui| {
                if ui.small_button("x").on_hover_text("Forget this").clicked() {
                    forget = Some(note.id);
                }
                wrapped(ui, RichText::new(&note.text).color(PRICE));
            });
        });
    }
    if let Some(id) = forget {
        w.forget(Some(id));
    }
    if w.memory.notes.is_empty() {
        wrapped(
            ui,
            RichText::new("Nothing yet. Try: \"Remember that I never want to give up my shield.\"")
                .color(MUTED),
        );
    }
    if let Some(p) = &w.memory_problem {
        wrapped(ui, RichText::new(p).color(BAD));
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui.button("Back to the chat").clicked() {
            w.showing_memory = false;
            w.forget_all = false;
            w.focus = true;
        }
        if w.memory.notes.len() < 2 {
            return;
        }
        // Twice: there is no getting it back.
        if !w.forget_all {
            w.forget_all = ui.button("Forget everything").clicked();
        } else if ui
            .button(RichText::new("Really forget everything?").color(BAD))
            .clicked()
        {
            w.forget(None);
        }
    });
    ui.add_space(8.0);
    // A chat's beginning can't be changed any more (the API refuses it).
    let open = if w.entries.is_empty() {
        ""
    } else {
        " The chat you have open still knows what it began with, until you press New chat."
    };
    wrapped(
        ui,
        RichText::new(format!(
            "Kept on this PC, and sent to Anthropic with your questions.{open}"
        ))
        .small()
        .color(MUTED),
    );
}

/// The questions to start from; the one clicked.
fn welcome(ui: &mut Ui) -> Option<&'static str> {
    wrapped(
        ui,
        "Ask anything about your character, an item, a price or the app. For example:",
    );
    ui.add_space(4.0);
    let mut clicked = None;
    for q in STARTERS {
        if ui.button(q).clicked() {
            clicked = Some(q);
        }
    }
    clicked
}

/// The most listings an answer shows as whole items: with more, each is its
/// name and price, so that the answer itself isn't buried under them.
const WHOLE_ITEMS: usize = 2;

/// The items for sale an answer names, as the rest of the app shows a
/// listing: what it is, its price, and "Travel to hideout" (Ches,
/// 2026-12-27: "instead of that being like the one place where you have to
/// go to the trade website"). Only the player's press travels: Claude has no
/// tool for it, and names items, not buttons.
fn for_sale(ui: &mut Ui, items: &[Good]) -> Option<Good> {
    let mut open = None;
    for good in items {
        let Some(listing) = good.listing.as_deref() else {
            continue;
        };
        ui.push_id(("for sale", &listing.id), |ui| {
            egui::Frame::new()
                .fill(Color32::from_black_alpha(70))
                .stroke(egui::Stroke::new(
                    1.0,
                    colour(good.kind).gamma_multiply(0.5),
                ))
                .corner_radius(4.0)
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        if item_link(ui, &good.name, good) {
                            open = Some(good.clone());
                        }
                        if !good.base.is_empty() {
                            ui.label(RichText::new(&good.base).color(MUTED));
                        }
                    });
                    for note in &good.notes {
                        ui.horizontal_wrapped(|ui| {
                            with_coins(ui, note, |t| RichText::new(t).color(PRICE));
                        });
                    }
                    if items.len() <= WHOLE_ITEMS {
                        for line in good.lines.iter().take(TOOLTIP_LINES) {
                            wrapped(ui, RichText::new(line).small().color(super::craft::MAGIC));
                        }
                    }
                    // Not there on a listing the site can't send you to
                    // (sold in person): its name opens it, as everywhere.
                    super::travel::button(ui, listing, "Travel to hideout");
                });
        });
        ui.add_space(4.0);
    }
    super::travel::note(
        ui,
        items
            .iter()
            .filter_map(|g| Some(g.listing.as_deref()?.id.as_str())),
    );
    open
}

/// `text`, drawn as `style` has it, with its orb after each currency it
/// names.
fn with_coins(ui: &mut Ui, text: &str, style: impl Fn(&str) -> RichText) {
    use super::gem_icons::{art_texture, size_for};
    for (words, coin) in ask::coins::coins(text) {
        ui.label(style(words));
        let art = coin.and_then(|name| pricer_core::items::index().base(name)?.art.as_deref());
        if let Some(name) = coin
            && let Some(picture) = art.and_then(|art| art_texture(ui.ctx(), art))
        {
            let size = size_for(ui, egui::TextStyle::Body);
            ui.add_space(2.0);
            ui.add(egui::Image::new(&picture).fit_to_exact_size(egui::vec2(size, size)))
                .on_hover_text(name);
        }
    }
}

/// What was clicked in the chat.
enum Pressed {
    Page(String),
    Item(Good),
}

/// One line of the chat; the link clicked in it.
fn show_entry(ui: &mut Ui, entry: &Entry, goods: &Goods, i: usize) -> Option<Pressed> {
    let mut open = None;
    match entry {
        Entry::You(text, items) => {
            ui.add_space(8.0);
            egui::Frame::new()
                .fill(Color32::from_white_alpha(14))
                .corner_radius(6.0)
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if !text.is_empty() {
                        wrapped(ui, RichText::new(text).strong());
                    }
                    if !items.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            for good in items {
                                if item_link(ui, &good.name, good) {
                                    open = Some(Pressed::Item(good.clone()));
                                }
                            }
                        });
                    }
                });
            ui.add_space(4.0);
        }
        Entry::Claude(text) => {
            open = ui
                .push_id(i, |ui| {
                    let clicked = answer(ui, text, goods);
                    for_sale(ui, &goods::for_sale(text, goods)).or(clicked)
                })
                .inner
                .map(Pressed::Item);
        }
        Entry::Sources(pages) => {
            ui.label(RichText::new("From the web:").small().color(MUTED));
            for (title, url) in pages {
                let site = site(url);
                let title: String = title.chars().take(80).collect();
                let words = if title.trim().is_empty() {
                    site.to_owned()
                } else {
                    format!("{} ({site})", title.trim())
                };
                let link = egui::Link::new(RichText::new(words).small());
                if ui.add(link).on_hover_text(url).clicked() {
                    open = Some(Pressed::Page(url.clone()));
                }
            }
        }
        Entry::Tool(tool, ok) => {
            ui.horizontal(|ui| {
                let doing = ask::doing(tool);
                match ok {
                    None => spinning(ui, &format!("{doing}...")),
                    Some(true) => {
                        ui.label(RichText::new(doing).small().color(MUTED));
                    }
                    Some(false) => {
                        ui.label(
                            RichText::new(format!("{doing}: didn't work"))
                                .small()
                                .color(MUTED),
                        );
                    }
                }
            });
        }
        Entry::Note { text, bad, link } => {
            let colour = if *bad { BAD } else { PRICE };
            wrapped(ui, RichText::new(text).color(colour));
            if let Some(url) = link
                && ui.link("See it on the page").on_hover_text(url).clicked()
            {
                open = Some(Pressed::Page(url.clone()));
            }
        }
    }
    open
}

/// Whose page an address is: the only part of a link nobody can dress up.
fn site(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#', '\\']).next().unwrap_or(rest);
    let host = host.rsplit('@').next().unwrap_or(host);
    host.strip_prefix("www.").unwrap_or(host)
}

fn spinning(ui: &mut Ui, words: &str) {
    ui.horizontal(|ui| {
        ui.add(egui::Spinner::new().size(12.0));
        ui.label(RichText::new(words).small().color(MUTED));
    });
}

/// The items an answer links, for the harness.
fn links(text: &str, goods: &Goods) -> Vec<String> {
    linked(text, goods)
        .into_iter()
        .flat_map(|l| l.pieces)
        .filter_map(|p| match p {
            Piece::Item(name) => Some(name),
            _ => None,
        })
        .collect()
}

/// An answer's text: lists, bold words, each skill and debuff with its
/// picture, and each item as a link; the item clicked.
fn answer(ui: &mut Ui, text: &str, goods: &Goods) -> Option<Good> {
    let mut clicked = None;
    for line in linked(text, goods) {
        if line.pieces.is_empty() {
            ui.add_space(6.0);
            continue;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if line.bullet {
                ui.label("  •  ");
            }
            for piece in &line.pieces {
                if let Piece::Item(name) = piece {
                    clicked = item(ui, name, goods).or(clicked.take());
                } else {
                    pieces(ui, piece, line.heading);
                }
            }
        });
    }
    clicked
}

fn colour(kind: Kind) -> Color32 {
    match kind {
        Kind::Unique => super::trader::UNIQUE,
        Kind::Rare => super::trader::RARE,
        Kind::Magic => super::craft::MAGIC,
        Kind::Normal => Color32::from_gray(210),
        // The game's own for currency's names.
        Kind::Stack => Color32::from_rgb(170, 158, 130),
    }
}

/// An item's name in an answer: its picture, the name in its rarity's
/// colour, the tooltip; the item, when clicked.
fn item(ui: &mut Ui, name: &str, goods: &Goods) -> Option<Good> {
    let Some(good) = goods.find(name) else {
        ui.label(RichText::new(name).strong());
        return None;
    };
    item_link(ui, name, &good).then_some(good)
}

/// `good` as a link that says `name`; whether it was clicked.
fn item_link(ui: &mut Ui, name: &str, good: &Good) -> bool {
    use super::gem_icons::{art_texture, size_for};
    if let Some(picture) = good.art.as_deref().and_then(|a| art_texture(ui.ctx(), a)) {
        let size = size_for(ui, egui::TextStyle::Body);
        ui.add(egui::Image::new(&picture).fit_to_exact_size(egui::vec2(size, size)));
        ui.add_space(2.0);
    }
    let words = RichText::new(name).strong().color(colour(good.kind));
    let response = if good.click == Click::Nothing {
        ui.label(words)
    } else {
        // Underlined always, not only when pointed at: a coloured name
        // alone doesn't say that it can be clicked.
        ui.add(egui::Link::new(words.underline()))
    };
    let clicked = response.clicked();
    response.on_hover_ui(|ui| tooltip(ui, good));
    clicked
}

/// The most lines of a tooltip: a rune says what it does in every kind of
/// item.
const TOOLTIP_LINES: usize = 24;

fn tooltip(ui: &mut Ui, good: &Good) {
    ui.set_max_width(420.0);
    if let Some(art) = good.art.as_deref()
        && let Some(picture) = super::gem_icons::art_texture(ui.ctx(), art)
    {
        ui.add(egui::Image::new(&picture).max_size(egui::vec2(64.0, 96.0)));
    }
    ui.label(RichText::new(&good.name).strong().color(colour(good.kind)));
    if !good.base.is_empty() {
        ui.label(RichText::new(&good.base).color(MUTED));
    }
    for note in &good.notes {
        ui.horizontal(|ui| with_coins(ui, note, |t| RichText::new(t).color(PRICE)));
    }
    if !good.lines.is_empty() {
        super::look::separator(ui);
        for line in good.lines.iter().take(TOOLTIP_LINES) {
            ui.label(RichText::new(line).color(super::craft::MAGIC));
        }
        if good.lines.len() > TOOLTIP_LINES {
            ui.label(RichText::new("...").color(MUTED));
        }
    }
    if let Some(words) = good.click.words() {
        super::look::separator(ui);
        ui.label(RichText::new(words).small().color(MUTED));
    }
}

fn pieces(ui: &mut Ui, piece: &Piece, heading: bool) {
    match piece {
        Piece::Text(t) if !heading => with_coins(ui, t, |t| RichText::new(t)),
        Piece::Text(t) | Piece::Bold(t) => with_coins(ui, t, |t| RichText::new(t).strong()),
        // Items are links and drawn by [`item`].
        Piece::Item(name) => {
            ui.label(RichText::new(name).strong());
        }
        Piece::Named(name) => {
            use super::gem_icons::{paint_debuff, paint_skill, size_for, skill_texture};
            let size = size_for(ui, egui::TextStyle::Body);
            // Claude marks a name; whether it is a debuff's or a skill's is
            // looked up here. One the game has no picture for stays words.
            if let Some(debuff) = pricer_core::debuffs::named(name) {
                paint_debuff(ui, debuff, size);
                ui.add_space(2.0);
            } else if skill_texture(ui.ctx(), name).is_some() {
                paint_skill(ui, name, size);
                ui.add_space(2.0);
            }
            ui.label(RichText::new(name).strong());
        }
    }
}

enum Press {
    Agree,
    Decline,
    Send,
    Copy(String),
}

/// What waits for the player, if anything does.
fn card(ui: &mut Ui, w: &mut AskWindow) {
    let Some(asked) = &mut w.asked else { return };
    let mut press = None;
    ui.add_space(8.0);
    egui::Frame::new()
        .stroke(egui::Stroke::new(1.0, PRICE))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            press = match &mut asked.card {
                Card::Build { why, preview, .. } => build_card(ui, why, preview),
                Card::Rotation {
                    why,
                    replaces,
                    preview,
                } => rotation_card(ui, why, replaces.as_deref(), preview),
                Card::Remember { ask, was } => remember_card(ui, ask, was.as_deref()),
                Card::Report {
                    title,
                    body,
                    note,
                    sending,
                } => report_card(ui, title, body, note.as_deref(), *sending),
            };
        });
    match press {
        Some(Press::Agree) => w.agree(),
        Some(Press::Decline) => w.decline(),
        Some(Press::Send) => w.send_report(),
        Some(Press::Copy(text)) => w.dos.push(Do::Copy(text)),
        None => {}
    }
}

fn yes_no(ui: &mut Ui, yes: &str) -> Option<Press> {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.button(RichText::new(yes).strong()).clicked() {
            Some(Press::Agree)
        } else if ui.button("No thanks").clicked() {
            Some(Press::Decline)
        } else {
            None
        }
    })
    .inner
}

fn build_card(ui: &mut Ui, why: &str, preview: &Preview) -> Option<Press> {
    ui.label(RichText::new("Change your build in the app?").strong());
    wrapped(ui, why);
    ui.add_space(4.0);
    for line in &preview.lines {
        answer(ui, &format!("- {line}"), &Goods::default());
    }
    ui.add_space(4.0);
    if preview.effects.is_empty() {
        wrapped(
            ui,
            RichText::new("Damage and survival stay about the same.").color(MUTED),
        );
    }
    for effect in &preview.effects {
        wrapped(ui, RichText::new(effect).color(PRICE));
    }
    wrapped(
        ui,
        RichText::new("Goes into the plan, not saved. The game isn't touched.")
            .small()
            .color(MUTED),
    );
    yes_no(ui, "Yes, change it")
}

fn rotation_card(
    ui: &mut Ui,
    why: &str,
    replaces: Option<&str>,
    preview: &RotationPreview,
) -> Option<Press> {
    let title = match replaces {
        Some(old) => format!("Change your skill rotation \"{old}\"?"),
        None => "Add a skill rotation?".into(),
    };
    ui.label(RichText::new(title).strong());
    wrapped(ui, why);
    ui.add_space(4.0);
    ui.label(RichText::new(&preview.name).strong());
    for (i, step) in preview.steps.iter().enumerate() {
        answer(ui, &format!("{}. {step}", i + 1), &Goods::default());
    }
    for line in &preview.settings {
        answer(ui, &format!("- {line}"), &Goods::default());
    }
    ui.add_space(4.0);
    for effect in &preview.effects {
        wrapped(ui, RichText::new(effect).color(PRICE));
    }
    let small = |text: String| RichText::new(text).small().color(MUTED);
    if replaces.is_some() {
        // There is no undo for it: what is about to go is shown.
        wrapped(
            ui,
            small(format!("The steps now: {}", preview.was.join(", "))),
        );
        wrapped(ui, small("Takes its place, and is picked.".into()));
        yes_no(ui, "Yes, change it")
    } else {
        wrapped(
            ui,
            small("Added beside your own rotations and picked. Yours stay as they are.".into()),
        );
        yes_no(ui, "Yes, add it")
    }
}

fn remember_card(ui: &mut Ui, ask: &Remember, was: Option<&str>) -> Option<Press> {
    let (title, yes) = match (&ask.text, was) {
        (Some(_), None) => ("Remember this in later chats?", "Yes, remember it"),
        (Some(_), Some(_)) => ("Change what it remembers?", "Yes, change it"),
        (None, _) => ("Forget this?", "Yes, forget it"),
    };
    ui.label(RichText::new(title).strong());
    if let Some(text) = &ask.text {
        wrapped(ui, RichText::new(text).color(PRICE));
    }
    if let Some(was) = was {
        let was = if ask.text.is_some() {
            format!("It takes the place of: {was}")
        } else {
            was.to_owned()
        };
        wrapped(ui, RichText::new(was).color(MUTED));
    }
    yes_no(ui, yes)
}

fn report_card(
    ui: &mut Ui,
    title: &mut String,
    body: &mut String,
    note: Option<&str>,
    sending: bool,
) -> Option<Press> {
    let can_send = !crate::ask::relay().is_empty();
    ui.label(RichText::new("Report a problem with the app").strong());
    wrapped(
        ui,
        if can_send {
            "This goes on a public page that anyone can read. Look it over, change what you like, then send it."
        } else {
            "Look it over and change what you like. The app can't send reports yet: copy it and give it to whoever you got the app from."
        },
    );
    ui.add_space(4.0);
    ui.add_enabled_ui(!sending, |ui| {
        ui.add(egui::TextEdit::singleline(title).desired_width(f32::INFINITY));
        ui.add(
            egui::TextEdit::multiline(body)
                .desired_rows(6)
                .desired_width(f32::INFINITY),
        );
    });
    if let Some(note) = note {
        wrapped(ui, RichText::new(note).color(BAD));
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if sending {
            ui.spinner();
            ui.label("Sending...");
            return None;
        }
        if can_send && ui.button(RichText::new("Send").strong()).clicked() {
            return Some(Press::Send);
        }
        if ui.button("Copy").clicked() {
            return Some(Press::Copy(format!("{title}\n\n{body}")));
        }
        let no = if can_send { "Don't send" } else { "Close" };
        ui.button(no).clicked().then_some(Press::Decline)
    })
    .inner
}

/// "Thinking...": while nothing else shows that something is going on.
fn waiting(ui: &mut Ui, w: &AskWindow) {
    if w.running.is_none() || w.asked.is_some() {
        return;
    }
    let words = if w.applying.is_some() {
        "Changing your build..."
    } else {
        match w.entries.last() {
            Some(Entry::Tool(_, None)) => return,
            Some(Entry::Claude(t)) if !t.is_empty() => return,
            _ => "Thinking...",
        }
    };
    spinning(ui, words);
}

/// The text of a pasted item, as the game copied it.
fn copied(good: &Good) -> Option<&str> {
    match &good.click {
        Click::Price(text) => Some(text),
        _ => None,
    }
}

fn item_names(items: &[Good]) -> Vec<&str> {
    items.iter().map(|g| g.name.as_str()).collect()
}

/// Items pasted into the question's box, taken out of what egui is about to
/// type into it: each becomes its name (Ches, 2026-12-27). Backspace in an
/// empty box takes the last one out again, whole, as it would a letter.
fn take_pasted(ui: &Ui, w: &mut AskWindow) {
    let empty = w.typed.is_empty();
    ui.input_mut(|i| {
        i.events.retain(|e| match e {
            egui::Event::Paste(text) => match goods::pasted(text) {
                Some(good) => {
                    w.pasted.push(good);
                    false
                }
                None => true,
            },
            egui::Event::Key {
                key: egui::Key::Backspace,
                pressed: true,
                ..
            } if empty => w.pasted.pop().is_none(),
            _ => true,
        });
    });
}

/// The pasted items above the words, each with an x to take it out; the one
/// clicked.
fn pasted_items(ui: &mut Ui, w: &mut AskWindow) -> Option<Good> {
    let mut clicked = None;
    let mut out = None;
    if !w.pasted.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for (i, good) in w.pasted.iter().enumerate() {
                if item_link(ui, &good.name, good) {
                    clicked = Some(good.clone());
                }
                if ui
                    .small_button("x")
                    .on_hover_text("Take it out of the question")
                    .clicked()
                {
                    out = Some(i);
                }
                ui.add_space(6.0);
            }
        });
    }
    if let Some(i) = out {
        w.pasted.remove(i);
        w.focus = true;
    }
    clicked
}

/// How the question's box is scrolled, for the harness.
#[derive(Default)]
struct Question {
    /// How far down its text is scrolled.
    down: f32,
    /// How much of the text shows, and how tall all of it is.
    shown: f32,
    whole: f32,
}

impl Question {
    /// How much of the text is out of sight.
    fn more(&self) -> f32 {
        self.whole - self.shown
    }
}

/// The most lines of a question shown at once; a longer one scrolls.
const QUESTION_LINES: f32 = 8.0;

/// Where a question is typed. It grows with what's typed up to
/// `QUESTION_LINES`, or a third of the window's `height` in a small one, then
/// scrolls inside itself (the wheel, or its bar): a pasted item is often
/// longer than the window, and would push the chat and the buttons out of it.
fn question_box(ui: &mut Ui, w: &mut AskWindow, height: f32) -> egui::Response {
    let id = egui::Id::unique("ask claude's question");
    let line = ui.text_style_height(&egui::TextStyle::Body);
    let tallest = (line * QUESTION_LINES).min(height / 3.0).max(line * 2.0);
    // The frame goes round the scrolling part and is drawn here: the text
    // box's own would scroll away with its text.
    let focused = ui.memory(|m| m.has_focus(id));
    if focused {
        take_pasted(ui, w);
    }
    let visuals = ui.visuals();
    let frame = egui::Frame::new()
        .fill(visuals.text_edit_bg_color())
        .stroke(if focused {
            visuals.selection.stroke
        } else {
            visuals.widgets.inactive.bg_stroke
        })
        .corner_radius(visuals.widgets.inactive.corner_radius)
        .inner_margin(egui::Margin::symmetric(4, 2));
    let out = frame
        .show(ui, |ui| {
            let area = egui::ScrollArea::vertical()
                .id_salt("ask question")
                .max_height(tallest)
                // The room below the chat is what it was last frame: without
                // this the box could never grow past it.
                .min_scrolled_height(tallest)
                .auto_shrink([false, true])
                // Straight to the cursor and to the end, without egui's
                // glide: on Windows it stopped partway after a long paste,
                // and what was being typed stayed out of sight.
                .animated(false)
                .stick_to_bottom(true);
            // A solid bar, there whenever the question is longer than the box:
            // egui's usual one hides until pointed at, and nothing else says
            // that there's more.
            ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
            // The bar's room is kept free before it shows. Else the text
            // would wrap anew when it comes, sometimes to a line more, after
            // the box had scrolled to where its end was: the line being
            // typed was out of sight.
            let width = ui.available_width() - ui.spacing().scroll.allocated_width();
            area.show(ui, |ui| {
                if let Some(good) = pasted_items(ui, w) {
                    w.pressed(good);
                }
                ui.add(
                    egui::TextEdit::multiline(&mut w.typed)
                        .id(id)
                        .frame(egui::Frame::NONE)
                        .margin(egui::Margin::ZERO)
                        .hint_text(if w.pasted.is_empty() {
                            "Ask a question, or paste an item"
                        } else {
                            "Ask about it"
                        })
                        .return_key(egui::KeyboardShortcut::new(
                            egui::Modifiers::SHIFT,
                            egui::Key::Enter,
                        ))
                        .desired_rows(2)
                        .desired_width(width),
                )
            })
        })
        .inner;
    w.question = Question {
        down: out.state.clamped_offset().y,
        shown: out.inner_rect.height(),
        whole: out.content_size.y,
    };
    out.inner
}

fn footer(ui: &mut Ui, w: &mut AskWindow, height: f32) {
    let ctx = ui.ctx().clone();
    let busy = w.running.is_some();
    // Enter sends and Shift+Enter starts a line, as in every other chat.
    let boxed = question_box(ui, w, height);
    if std::mem::take(&mut w.focus) {
        boxed.request_focus();
    }
    let entered =
        boxed.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
    let can = !busy && !(w.typed.trim().is_empty() && w.pasted.is_empty());
    ui.horizontal(|ui| {
        if busy {
            if ui.button("Stop").clicked() {
                w.stop();
            }
        } else if ui.add_enabled(can, egui::Button::new("Ask")).clicked() || (entered && can) {
            let q = std::mem::take(&mut w.typed).trim().to_owned();
            let items = std::mem::take(&mut w.pasted);
            w.ask(Some((q, items)), &ctx);
            w.focus = true;
        }
        if w.can_retry && !busy && ui.button("Try again").clicked() {
            w.ask(None, &ctx);
        }
        if !w.entries.is_empty()
            && ui
                .button("New chat")
                .on_hover_text("The agent forgets this one. A short chat costs less per question.")
                .clicked()
        {
            w.new_chat();
        }
        let (words, tip) = if w.show_cost {
            (
                format!("Cost: {}", dollars_text(w.spent)),
                "What this chat has cost so far, web searches included, by Anthropic's price list. Your bill on their page is what counts. Click to hide it.",
            )
        } else {
            ("Cost".to_owned(), "Show what this chat has cost so far.")
        };
        let words = RichText::new(words).small().color(MUTED);
        if ui.add(egui::Button::new(words).frame(false)).on_hover_text(tip).clicked() {
            w.show_cost = !w.show_cost;
        }
    });
    if w.long {
        wrapped(
            ui,
            RichText::new("This chat is getting long. New chat starts fresh.")
                .small()
                .color(PRICE),
        )
        .on_hover_text("The agent reads the whole chat again for each question, so a long one costs more and takes longer.");
    }
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("ask brain")
            .selected_text(RichText::new(w.brain.name()).small())
            .show_ui(ui, |ui| {
                for brain in Brain::ALL {
                    if ui
                        .selectable_label(w.brain == brain, brain.label())
                        .clicked()
                    {
                        w.dos.push(Do::Best(brain == Brain::Best));
                    }
                }
            });
        if !busy
            && ui
                .small_button("Key...")
                .on_hover_text("Change or forget your key")
                .clicked()
        {
            w.changing_key = true;
        }
        let kept = match w.memory.notes.len() {
            0 => "Memory".to_owned(),
            n => format!("Memory ({n})"),
        };
        if ui
            .small_button(kept)
            .on_hover_text("See or delete what the agent remembers about you")
            .clicked()
        {
            w.showing_memory = true;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "sk-ant-api03-not-a-real-key";

    #[test]
    fn the_key_is_kept_encrypted_and_can_be_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let new = |keep| {
            AskWindow::new(
                PathBuf::new(),
                cache.clone(),
                keep,
                runtime.handle().clone(),
            )
        };
        let mut w = new(true);
        w.typed_key = "not a key".into();
        w.save_typed_key();
        assert!(w.key.is_none() && w.key_problem.is_some());
        w.typed_key = format!(" {KEY} ");
        w.save_typed_key();
        assert!(w.typed_key.is_empty());
        let raw = std::fs::read(key_file(&cache)).unwrap();
        assert!(!raw.windows(8).any(|p| KEY.as_bytes().starts_with(p)));
        assert_eq!(new(true).key.unwrap().expose(), KEY);
        assert!(new(false).key.is_none(), "a scripted run leaves it alone");
        assert!(!w.state().to_string().contains("sk-ant"));
        w.forget_key();
        assert!(w.key.is_none() && !key_file(&cache).exists());
    }

    /// Nothing is kept before the player's yes, and what they delete is gone
    /// from the PC too.
    #[test]
    fn it_remembers_only_what_the_player_agreed_to() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let new = |keep| {
            AskWindow::new(
                PathBuf::new(),
                cache.clone(),
                keep,
                runtime.handle().clone(),
            )
        };
        let mut w = new(true);
        let put = |w: &mut AskWindow, text: Option<&str>, replaces| {
            let ask = Remember::new(text.map(str::to_owned), replaces).unwrap();
            let (reply, answer) = oneshot::channel();
            let card = Card::Remember { ask, was: None };
            w.put(Asked { card, reply });
            answer
        };
        let mut answer = put(&mut w, Some("Likes shields"), None);
        assert!(answer.try_recv().is_err(), "waits for the player");
        assert!(w.memory.notes.is_empty());
        w.decline();
        assert_eq!(answer.try_recv().unwrap(), Ok(NOT_REMEMBERED.into()));
        assert!(new(true).memory.notes.is_empty());

        put(&mut w, Some("Likes shields"), None);
        w.agree();
        assert_eq!(new(true).memory, w.memory);
        assert_eq!(w.state()["memory"], json!(["Likes shields"]));
        assert!(new(false).memory.notes.is_empty(), "a scripted run");
        // The card says what goes; a number nobody has never makes a card.
        put(&mut w, None, Some(1));
        assert_eq!(w.state()["card"]["was"], "Likes shields");
        w.decline();
        let mut answer = put(&mut w, None, Some(7));
        assert!(answer.try_recv().unwrap().is_err() && w.asked.is_none());
        w.forget(Some(1));
        assert!(new(true).memory.notes.is_empty());
    }

    #[test]
    fn a_web_pages_site_is_the_one_a_browser_goes_to() {
        for (url, want) in [
            ("https://www.pathofexile.com/forum?x=1", "pathofexile.com"),
            ("https://poe2db.tw", "poe2db.tw"),
            ("https://pathofexile.com@evil.example/a", "evil.example"),
        ] {
            assert_eq!(site(url), want);
        }
    }

    /// Audit (2026-12-26): a key that couldn't be written was used, with the
    /// words saying it won't be kept put on the screen that had just closed.
    /// The next start asked for the key again, unexplained.
    #[test]
    fn a_key_that_could_not_be_saved_says_so_in_the_chat() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        // A folder where the file goes: it can't be written.
        std::fs::create_dir_all(key_file(&cache)).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let mut w = AskWindow::new(PathBuf::new(), cache, true, runtime.handle().clone());
        w.typed_key = KEY.into();
        w.save_typed_key();
        assert!(w.key.is_some() && !w.changing_key, "it works for now");
        assert!(
            w.entries.iter().any(|e| matches!(
                e,
                Entry::Note { text, bad: true, .. } if text.contains("couldn't be saved")
            )),
            "{}",
            w.state()
        );
        assert!(w.key_problem.is_none(), "not left for the key screen");
    }
}
