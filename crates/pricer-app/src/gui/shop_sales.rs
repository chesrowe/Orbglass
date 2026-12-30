//! My shop's "What you really sold": the player's sales as the trade site's
//! own history has them, each beside what the app had said it would go for
//! (`pricer_core::sales` has the rules and the reasons).
//!
//! Off until the player ticks it, as it sends their trade site login
//! (POESESSID): given for Travel to Hideout or live alerts, it must not be
//! used for something else unasked (CLAUDE.md rule 7). The history allows so
//! few readings that it is read only with the tab on screen, once an hour,
//! or after a quarter of one when an item has left the shop: then the history
//! says by itself whether it sold.

use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{self, RichText, Ui};
use pricer_core::price::age_text;
use pricer_core::sales::{Compared, Miss, OnSite, READ_AGAIN, READ_SOONER, Reported};
use pricer_core::shop::{Sale, Shop};
use pricer_net::NetError;
use serde_json::{Value, json};

use super::panel::{BAD, Failure, MUTED, PRICE, RISING};
use super::textures::Icons;

/// After a failure that sent nothing (no currency rates yet).
const NOT_READY_WAIT: Duration = Duration::from_secs(5 * 60);

/// Where the reading of the history stands.
#[derive(Default)]
pub struct Sales {
    /// Ticked, and the shop shown is the player's own. This, `other` and
    /// `session` are the app's to set, each frame.
    pub on: bool,
    /// The shop shown is another account's than the one signed in: the
    /// history would be of the wrong seller.
    pub other: bool,
    /// A trade site session is saved.
    pub session: bool,
    /// A reading is under way.
    pub asked: bool,
    /// "Log in" was pressed: for the app to open the login window.
    pub log_in: bool,
    /// The site no longer takes the session: nothing is sent until there is
    /// a new one.
    lapsed: bool,
    /// An item left the shop since the last reading.
    left: bool,
    not_before: Option<Instant>,
    failed: Option<Failure>,
    /// Sales not known before, for the Flips tab.
    pub new: Vec<Reported>,
}

impl Sales {
    /// Another shop is shown: what was wrong with the last one's reading is
    /// not this one's. (A lapsed login is.)
    pub fn another_shop(&mut self) {
        self.left = false;
        self.failed = None;
    }

    /// An item left the shop.
    pub fn item_left(&mut self) {
        self.left = true;
    }

    /// There is a new session.
    pub fn logged_in(&mut self) {
        self.lapsed = false;
        self.failed = None;
        self.not_before = None;
    }

    /// Whether to read the history now. `sooner`: how soon after the last
    /// reading an item that left may bring the next ([`READ_SOONER`]; at
    /// once on a stand-in).
    pub fn due(&self, shop: &Shop, sooner: Duration, now: SystemTime) -> bool {
        let waiting = self.not_before.is_some_and(|at| Instant::now() < at);
        if !self.on || !self.session || self.lapsed || self.asked || waiting {
            return false;
        }
        let since = now
            .duration_since(SystemTime::UNIX_EPOCH + Duration::from_secs(shop.history_read))
            .unwrap_or_default();
        since >= READ_AGAIN || self.left && since >= sooner
    }

    /// A reading is asked for.
    pub fn ask(&mut self) {
        self.asked = true;
        self.left = false;
    }

    /// It came.
    pub fn came(&mut self) {
        self.asked = false;
        self.failed = None;
        self.not_before = None;
    }

    /// It didn't. Not asked for again before a wait that keeps even a site
    /// that is down within the history's few readings (rule 4).
    pub fn refused(&mut self, e: &NetError) {
        self.asked = false;
        self.failed = None;
        let wait = match e {
            // Not its turn yet: nothing was sent, and nothing is wrong.
            NetError::RateLimited { retry_in } => *retry_in,
            _ if login_refused(e) => {
                self.lapsed = true;
                return;
            }
            NetError::NotReady(_) => {
                self.failed = Some(Failure::of(e));
                NOT_READY_WAIT
            }
            NetError::Penalized { retry_in, .. } => {
                self.failed = Some(Failure::of(e));
                (*retry_in).max(READ_SOONER)
            }
            _ => {
                self.failed = Some(Failure::of(e));
                READ_SOONER
            }
        };
        self.not_before = Some(Instant::now() + wait);
    }

    /// For the harness's `state` dump.
    pub fn state(&self, shop: Option<&Shop>) -> Value {
        json!({
            "on": self.on,
            "other": self.other,
            "needs_login": self.on && (self.lapsed || !self.session),
            "failed": self.failed.as_ref().map(Failure::text),
            "compared": shop.and_then(Shop::compared),
        })
    }
}

/// Whether the site refused the login itself. It says so with its own error
/// (8 "Unauthorized", 6 "Forbidden") or a bare 401; any other 403 is a page
/// that blocks the app, which no login helps (rule 10).
fn login_refused(e: &NetError) -> bool {
    matches!(
        e,
        NetError::Api { code: 6 | 8, .. } | NetError::Status { status: 401, .. }
    )
}

/// The tick that turns it on; the new setting when it was changed. Under it,
/// what keeps it from being read.
pub fn switch(ui: &mut Ui, s: &mut Sales) -> Option<bool> {
    let mut on = s.on;
    let hint = if s.other {
        "This isn't the shop of the account you're signed in with, and the trade site only \
         tells you your own sales"
    } else {
        "Reads your last sales (about 100) from the trade site to see how close the app's \
         prices were, and answers \"Did these sell?\" for you. It uses your trade site login, \
         about once an hour while this tab is open. The list stays on this PC"
    };
    let changed = ui
        .add_enabled(
            !s.other,
            egui::Checkbox::new(&mut on, "Compare with what I really sold"),
        )
        .on_hover_text(hint)
        .on_disabled_hover_text(hint)
        .changed();
    if s.on && (s.lapsed || !s.session) {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(
                PRICE,
                if s.session {
                    "Your trade site login has run out."
                } else {
                    "This needs your trade site login."
                },
            );
            if ui
                .button("Log in")
                .on_hover_text(
                    "Opens the trade site's own login page. The app never sees your password",
                )
                .clicked()
            {
                s.log_in = true;
            }
        });
        if let Some((text, colour)) = super::travel::login_line(ui.ctx()) {
            ui.colored_label(colour, text);
        }
    } else if s.on
        && let Some(f) = &s.failed
    {
        ui.label(
            RichText::new(format!("Your sales couldn't be read: {}", f.text()))
                .small()
                .color(BAD),
        );
    }
    changed.then_some(on)
}

/// How the sales went beside the app's prices, and each of them (folded).
pub fn contents(ui: &mut Ui, shop: &Shop, icons: &mut Icons, now: u64) {
    let count = shop.site_sales().count();
    if count == 0 {
        return;
    }
    super::look::separator(ui);
    ui.label(
        RichText::new("What you really sold")
            .strong()
            .size(16.0)
            .color(RISING),
    );
    match shop.compared() {
        None => {
            ui.label(RichText::new("No price of the app's to compare them with yet.").color(MUTED));
        }
        Some(c) => {
            ui.label(told(&c)).on_hover_text(
                "An item sells for what you asked, so one you listed cheap counts as under the \
                 app's price too",
            );
            if !c.kinds.is_empty() {
                let kinds: Vec<String> = c.kinds.iter().map(kind).collect();
                ui.label(RichText::new(kinds.join(" · ")).color(MUTED));
            }
            if c.late > 0 {
                ui.label(RichText::new(late(&c)).small().color(MUTED));
            }
        }
    }
    egui::CollapsingHeader::new(format!("Your last {count} sales"))
        .id_salt("shop-site-sales")
        .show(ui, |ui| {
            for (sale, site) in shop.site_sales() {
                ui.push_id((&site.id, sale.at), |ui| {
                    row(ui, shop, sale, site, icons, now)
                });
            }
        });
}

/// "The app had a price for 31 of them. Half sold for 64% of it or less, and
/// 9 were close."
fn told(c: &Compared) -> String {
    let all = &c.all;
    if all.sales == 1 {
        return format!(
            "The app had a price for one of them. It sold for {} of that.",
            percent(all.share)
        );
    }
    format!(
        "The app had a price for {} of them. Half sold for {} of it or less, and {} were close \
         to it.",
        all.sales,
        percent(all.share),
        all.close
    )
}

fn kind(m: &Miss) -> String {
    format!(
        "{}: {} ({} sales)",
        m.kind.as_deref().unwrap_or("Other"),
        percent(m.share),
        m.sales
    )
}

fn late(c: &Compared) -> String {
    let which = if c.late == c.all.sales {
        "These prices were".to_owned()
    } else if c.late == 1 {
        "One of these prices was".to_owned()
    } else {
        format!("{} of these prices were", c.late)
    };
    format!("{which} looked up after the sale.")
}

/// A share of the guess in words a player reads at once: past ten times it,
/// a percentage says little.
fn percent(share: f64) -> String {
    if share >= 10.0 {
        format!("{share:.0} times")
    } else if share < 0.01 {
        "under 1%".to_owned()
    } else {
        format!("{:.0}%", share * 100.0)
    }
}

fn row(ui: &mut Ui, shop: &Shop, sale: &Sale, site: &OnSite, icons: &mut Icons, now: u64) {
    ui.horizontal_wrapped(|ui| {
        match &site.item {
            Some(item) => super::shop::named(ui, item),
            None => {
                ui.label(&sale.title);
            }
        }
        super::panel::money(ui, icons, &site.price, PRICE, None);
        let said = match &site.guess {
            Some(g) if g.at > sale.at => format!("the app says {} now", shop.shown(g.soon)),
            Some(g) => format!("the app said {}", shop.shown(g.soon)),
            None if site.tried => "nothing similar to compare with".to_owned(),
            None => "no price of the app's".to_owned(),
        };
        let when = match age_text(Duration::from_secs(now.saturating_sub(sale.at))) {
            t if t == "now" => "just now".to_owned(),
            t => format!("{t} ago"),
        };
        ui.label(
            RichText::new(format!("{said} · {when}"))
                .small()
                .color(MUTED),
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> Sales {
        Sales {
            on: true,
            session: true,
            ..Sales::default()
        }
    }

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    /// Twelve readings in three hours at the very most, whatever leaves the
    /// shop: the site allows fifteen, its own page's among them.
    #[test]
    fn it_is_read_hourly_or_after_a_quarter_when_an_item_left() {
        let shop = Shop {
            history_read: 1_000_000,
            ..Shop::default()
        };
        let mut s = ready();
        assert!(!s.due(&shop, READ_SOONER, at(1_000_000 + 3599)));
        assert!(s.due(&shop, READ_SOONER, at(1_000_000 + 3600)));
        s.item_left();
        assert!(!s.due(&shop, READ_SOONER, at(1_000_000 + 899)));
        assert!(s.due(&shop, READ_SOONER, at(1_000_000 + 900)));
        s.ask();
        assert!(
            !s.due(&shop, READ_SOONER, at(1_000_000 + 9000)),
            "one at a time"
        );
        s.came();
        assert!(
            !s.due(&shop, READ_SOONER, at(1_000_000 + 900)),
            "looked for"
        );
        // Not ticked, or no login: never.
        s.on = false;
        assert!(!s.due(&Shop::default(), READ_SOONER, at(1_000_000)));
        s = Sales {
            session: false,
            ..ready()
        };
        assert!(!s.due(&Shop::default(), READ_SOONER, at(1_000_000)));
    }

    /// A login the site refuses is sent once, not every quarter of an hour.
    #[test]
    fn a_refused_login_stops_it_until_there_is_a_new_one() {
        let mut s = ready();
        s.ask();
        s.refused(&NetError::Api {
            service: "the trade site",
            code: 8,
            message: "Unauthorized".into(),
        });
        let never = Shop::default();
        assert!(!s.due(&never, READ_SOONER, at(9_000_000)));
        assert_eq!(s.state(None)["needs_login"], true);
        s.logged_in();
        assert!(s.due(&never, READ_SOONER, at(9_000_000)));
        // A page that blocks the app isn't a login that ran out.
        s.refused(&NetError::Status {
            service: "the trade site",
            status: 403,
        });
        assert_eq!(s.state(None)["needs_login"], false);
        assert!(!s.due(&never, READ_SOONER, at(9_000_000)), "and it waits");
        assert!(s.state(None)["failed"].is_string());
    }
}
