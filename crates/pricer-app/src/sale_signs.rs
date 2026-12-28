//! Follows the game's log for signs that something sold in the player's
//! shop (`pricer_core::sale_signs` has what they are and how far to trust
//! them), for the My shop tab.
//!
//! On a thread of its own, as the log's other followers are: a slow disk
//! must not hold up the overlay. The log's end is read at the start too, so
//! what sold while the app was closed is known; nothing is kept here, since
//! the shop knows which signs it has used.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pricer_bundle::client_log::{self, Tail};
use pricer_core::client_log::{LogTime, parse_line};
use pricer_core::sale_signs::Reader;
use pricer_core::shop::Sign;

use crate::campaign::GameFolder;

/// Between two looks at the log. The shop is read again a minute after a
/// sale at the soonest, so nothing is gained by more.
const POLL: Duration = Duration::from_secs(3);

/// What the follower found and the tab hasn't taken yet.
#[derive(Clone, Default)]
pub struct Found(Arc<Mutex<Vec<Sign>>>);

impl Found {
    pub fn take(&self) -> Vec<Sign> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn add(&self, signs: Vec<Sign>) {
        let mut found = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        found.extend(signs);
    }
}

/// Starts following. `tell` is called when something was found.
pub fn follow(found: Found, folder: GameFolder, tell: impl Fn() + Send + 'static) {
    let started = std::thread::Builder::new()
        .name("shop sales".into())
        .spawn(move || {
            let mut follower = Follower::default();
            loop {
                let game_dir = folder.get();
                if let Some(log) = crate::campaign::find_log(&game_dir) {
                    let signs = follower.look(&log);
                    if !signs.is_empty() {
                        found.add(signs);
                        tell();
                    }
                }
                // (Another folder set in the Settings is looked at at once.)
                folder.wait_for_another(&game_dir, POLL);
            }
        });
    if let Err(e) = started {
        tracing::warn!(error = %e, "the log isn't followed for sales");
    }
}

#[derive(Default)]
struct Follower {
    tail: Option<Tail>,
    /// There was no log at the last look: all that is in it then is new.
    missing: bool,
    reader: Reader,
}

impl Follower {
    /// The signs written since the last look (the first time, those in the
    /// log's last megabytes: days of play).
    fn look(&mut self, log: &Path) -> Vec<Sign> {
        if self.tail.is_none() && !log.is_file() {
            self.missing = true;
            return Vec::new();
        }
        if std::mem::take(&mut self.missing) {
            self.tail = Some(Tail::from(log, 0));
        }
        let followed = self.tail.as_mut().filter(|t| t.path() == log);
        let (lines, live) = if let Some(tail) = followed {
            (tail.poll().unwrap_or_default(), true)
        } else {
            let Ok((lines, end)) = client_log::last_lines_to(log, client_log::MAX_READ) else {
                return Vec::new();
            };
            self.tail = Some(Tail::from(log, end));
            self.reader = Reader::default();
            (lines, false)
        };
        let found: Vec<_> = (lines.iter())
            .filter_map(|l| parse_line(l))
            .flat_map(|l| self.reader.line(&l))
            .collect();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        (found.into_iter())
            .map(|s| Sign {
                // One just written happened just now, whatever the log's
                // clock says of summer time.
                at: if live { now } else { unix(s.at) },
                sure: s.sure,
            })
            .collect()
    }
}

/// The log's local time in Unix seconds. In the hour a clock change repeats,
/// either of the two.
fn unix(at: LogTime) -> u64 {
    let there = at.seconds();
    // How far ahead the player's clock was, first as if that time were UTC,
    // then at about the right moment: only that says which side of a clock
    // change it is on.
    let ahead = |t: i64| crate::build_history::local(u64::try_from(t).unwrap_or(0)) - t;
    let near = there - ahead(there);
    u64::try_from(there - ahead(near)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SALE: &str = "\
2026/12/26 19:42:16 1 a [INFO Client 1] : Some_Buyer has joined the area.
2026/12/26 19:43:44 1 a [INFO Client 1] Ange: Good news for you!
2026/12/26 19:44:00 1 a [INFO Client 1] : Some_Buyer has left the area.
";

    #[test]
    fn the_logs_end_is_read_then_what_is_added() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("Client.txt");
        std::fs::write(&log, SALE).unwrap();
        let mut late = Follower::default();
        assert_eq!(late.look(&dir.path().join("none.txt")), []);
        let late = late.look(&log);
        let mut f = Follower::default();
        let old = f.look(&log);
        assert_eq!(old.len(), 1);
        assert!(old[0].sure);
        assert_ne!(late[0].at, old[0].at, "a log that came later is all new");
        // By the log's own time, on whatever clock this machine has.
        assert_eq!(
            crate::build_history::local(old[0].at),
            LogTime {
                year: 2026,
                month: 12,
                day: 26,
                hour: 19,
                minute: 43,
                second: 44,
            }
            .seconds()
        );
        assert_eq!(f.look(&log), []);

        std::fs::write(&log, format!("{SALE}{SALE}")).unwrap();
        let new = f.look(&log);
        assert_eq!(new.len(), 1);
        assert_ne!(new[0].at, old[0].at, "just now");
    }
}
