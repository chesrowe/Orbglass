//! Installing a downloaded release over the running program, and starting
//! it again. The download and its checks are `pricer_net::update`'s.
//!
//! Windows lets a running exe be renamed but not overwritten, so the new
//! program is written beside it, the running one is renamed out of the way
//! (`poe2-pricer.exe.old`, or `.old1`... when that one can't be deleted) and
//! the new one takes its name. The old file is
//! deleted by the next start, once nothing runs from it.
#![cfg_attr(not(windows), allow(dead_code))]

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

/// The hidden flag a restarted program is given: wait for the process with
/// this id (the one being replaced) to end before starting.
pub const WAIT_FOR: &str = "--wait-for";

/// How often the overlay asks GitHub for a newer release (one request; an
/// unsigned-in client may make 60 an hour).
pub const CHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// Set by `main` when this start is the first since an update: the overlay
/// then says so.
pub static JUST_UPDATED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The hidden flag a restarted program is given: the version it replaces,
/// so the "Updated to" notice can say what changed since.
pub const UPDATED_FROM: &str = "--updated-from";

/// Set by `main` when this start is the first since an update and the
/// version it replaced is known.
pub static FROM_VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// How long the "Updated to" notice stays up.
pub const NOTICE_FOR: std::time::Duration = std::time::Duration::from_secs(20);
/// How long it stays up once it has the release notes (and while the
/// pointer is on it, a little longer each time).
pub const NOTES_FOR: std::time::Duration = std::time::Duration::from_secs(90);

/// How often a due check that isn't allowed yet (no contact email,
/// `auto_update` off) looks at the settings again.
pub const RECHECK_SETTINGS: std::time::Duration = std::time::Duration::from_secs(600);

/// Runs `check` once `first` has passed and then every `every`, while
/// `settings()` (the contact email, and whether the check is on) allow it.
/// `check` gets the contact and answers whether to go on (`false` ends the
/// loop, e.g. once an update is installed). Settings can change while the
/// app runs, so they are looked at every [`RECHECK_SETTINGS`] and the
/// network is asked only when a check is due.
pub async fn every_while_allowed<F>(
    first: std::time::Duration,
    every: std::time::Duration,
    settings: impl Fn() -> (String, bool),
    mut check: impl FnMut(String) -> F,
) where
    F: std::future::Future<Output = bool>,
{
    let mut due = tokio::time::Instant::now() + first;
    loop {
        // Before `due`: sleep to it (or to the next look at the settings,
        // if sooner). Once it has passed and the check wasn't allowed,
        // `due` stays in the past, so the wait must come from the recheck
        // interval alone: sleeping "until `due`" would return at once and
        // spin a core (audit 2026-12-18, finding 1).
        let now = tokio::time::Instant::now();
        let wake = if due > now {
            due.min(now + RECHECK_SETTINGS)
        } else {
            now + RECHECK_SETTINGS
        };
        tokio::time::sleep_until(wake).await;
        let (contact, on) = settings();
        if tokio::time::Instant::now() < due || !on || contact.is_empty() {
            continue;
        }
        due = tokio::time::Instant::now() + every;
        if !check(contact).await {
            return;
        }
    }
}

/// What the player wants of a newer release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wanted {
    /// "Install updates automatically" (`auto_update`).
    pub install: bool,
    /// "Tell me about new versions" (`update_alert`).
    pub tell: bool,
}

impl Wanted {
    /// Whether GitHub need be asked at all. `can_install`: this copy can be
    /// replaced.
    pub fn anything(self, can_install: bool) -> bool {
        self.tell || (self.install && can_install)
    }
}

/// What a look at the newest release comes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    Nothing,
    /// Say that it is out.
    Tell(pricer_core::update::Release),
    /// Put its program in this one's place.
    Install(pricer_core::update::Release, PathBuf),
}

/// What to do about the `latest` release while `current` runs from `exe`
/// (none: a developer's build, which is never replaced, but can be told of).
pub fn what_next(
    latest: Option<pricer_core::update::Release>,
    current: &str,
    wanted: Wanted,
    exe: Option<PathBuf>,
) -> Next {
    let Some(release) = latest else {
        return Next::Nothing;
    };
    if !pricer_core::update::is_newer(&release.tag_name, current) {
        return Next::Nothing;
    }
    // Without its program there is nothing to update to (yet).
    if pricer_core::update::exe_asset(&release).is_none() {
        tracing::info!(version = %release.tag_name, "a newer release has no program to install");
        return Next::Nothing;
    }
    match exe {
        Some(exe) if wanted.install => Next::Install(release, exe),
        _ if wanted.tell => Next::Tell(release),
        _ => Next::Nothing,
    }
}

/// Where the release notes are asked for: GitHub's API, or a stand-in
/// (`POE2_PRICER_GITHUB_URL`, for the harness).
pub fn github_url() -> String {
    std::env::var("POE2_PRICER_GITHUB_URL")
        .unwrap_or_else(|_| pricer_net::update::API_URL.to_owned())
}

fn with_suffix(exe: &Path, suffix: &str) -> PathBuf {
    let mut name = exe.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Where the replaced program is kept until the next start.
pub fn old_file(exe: &Path) -> PathBuf {
    with_suffix(exe, ".old")
}

/// Whether `exe` is a build in a Cargo `target` folder: the updater leaves
/// those alone (git and cargo update them).
pub fn is_dev_build(exe: &Path) -> bool {
    exe.parent()
        .into_iter()
        .flat_map(Path::ancestors)
        .any(|dir| {
            dir.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("target"))
        })
}

/// Why an update wasn't installed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum NotInstalled {
    /// Its program didn't come whole: the connection, or GitHub.
    Download(String),
    /// It came, and couldn't be put in the running one's place.
    Replace(String),
}

impl std::fmt::Display for NotInstalled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::Download(why) | Self::Replace(why)) = self;
        f.write_str(why)
    }
}

/// Downloads `release`'s program and puts it in `exe`'s place.
#[cfg_attr(not(windows), allow(dead_code))]
pub async fn download_and_install(
    contact_email: &str,
    release: &pricer_core::update::Release,
    exe: PathBuf,
) -> Result<(), NotInstalled> {
    let asset = pricer_core::update::exe_asset(release).ok_or_else(|| {
        NotInstalled::Download(format!("{} has no program to install", release.tag_name))
    })?;
    let program = pricer_net::update::download(contact_email, asset)
        .await
        .map_err(|e| NotInstalled::Download(e.to_string()))?;
    let shown = exe.display().to_string();
    tokio::task::spawn_blocking(move || install(&exe, &program))
        .await
        .map_err(|e| NotInstalled::Replace(e.to_string()))?
        .map_err(|e| NotInstalled::Replace(format!("couldn't replace {shown}: {e}")))
}

/// Whether the updates that install themselves go on being looked for after
/// one was `tried`. Once installed there is no more to do until the restart,
/// and a program that can't be replaced would only be downloaded again every
/// half hour. A download that broke off is another matter: the app may stay
/// open for days, and one dropped connection would have left it on the old
/// version for all of them.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn looks_on(tried: &Result<(), NotInstalled>) -> bool {
    matches!(tried, Err(NotInstalled::Download(_)))
}

/// Puts `program` in `exe`'s place. On an error `exe` is what it was.
pub fn install(exe: &Path, program: &[u8]) -> io::Result<()> {
    let new = with_suffix(exe, ".new");
    std::fs::write(&new, program)?;
    // An old one whose program still runs can't be deleted (the program
    // was renamed by an update, or swapped out from under it by a copy):
    // the one being replaced then goes beside it, under a free name.
    let old = match free_old_name(exe) {
        Ok(old) => old,
        Err(e) => {
            let _ = std::fs::remove_file(&new);
            return Err(e);
        }
    };
    if let Err(e) = std::fs::rename(exe, &old) {
        let _ = std::fs::remove_file(&new);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&new, exe) {
        // Put the running one back.
        let _ = std::fs::rename(&old, exe);
        let _ = std::fs::remove_file(&new);
        return Err(e);
    }
    Ok(())
}

/// How many replaced programs may wait beside `exe` for the next start.
const OLD_NAMES: usize = 10;

/// The names a replaced program is kept under: [`old_file`], then
/// `.old1`, `.old2`...
fn old_names(exe: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    std::iter::once(old_file(exe))
        .chain((1..OLD_NAMES).map(move |n| with_suffix(exe, &format!(".old{n}"))))
}

/// The first old name that's free, or made free by deleting what's there;
/// the first refusal when none can be.
fn free_old_name(exe: &Path) -> io::Result<PathBuf> {
    let mut first_error = None;
    for old in old_names(exe) {
        match remove_if_there(&old) {
            Ok(()) => return Ok(old),
            Err(e) => {
                first_error.get_or_insert(e);
            }
        }
    }
    Err(first_error.expect("there is at least one old name"))
}

fn remove_if_there(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

/// Deletes what an update left beside `exe`: whether there was an old
/// program (this start is the first since an update).
pub fn clean_up(exe: &Path) -> bool {
    let _ = remove_if_there(&with_suffix(exe, ".new"));
    let mut updated = false;
    for old in old_names(exe) {
        if !old.exists() {
            continue;
        }
        updated = true;
        if let Err(e) = std::fs::remove_file(&old) {
            tracing::warn!(error = %e, path = %old.display(), "could not delete the replaced program");
        }
    }
    updated
}

/// The arguments to start the program again with: this run's own, less any
/// earlier [`WAIT_FOR`] and [`UPDATED_FROM`], then [`WAIT_FOR`] this
/// process and [`UPDATED_FROM`] this `version`.
pub fn restart_args(
    args: impl IntoIterator<Item = OsString>,
    pid: u32,
    version: &str,
) -> Vec<OsString> {
    let mut out = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == WAIT_FOR || arg == UPDATED_FROM {
            args.next();
            continue;
        }
        let ours = arg.to_str().is_some_and(|a| {
            [WAIT_FOR, UPDATED_FROM]
                .iter()
                .any(|flag| a.strip_prefix(flag).is_some_and(|v| v.starts_with('=')))
        });
        if !ours {
            out.push(arg);
        }
    }
    out.push(WAIT_FOR.into());
    out.push(pid.to_string().into());
    out.push(UPDATED_FROM.into());
    out.push(version.into());
    out
}

#[cfg(test)]
mod tests {
    /// Audit (2026-12-18), finding 1: once the first check was due but not
    /// allowed (no email yet, `auto_update` off), nothing moved `due`, so
    /// `sleep_until` returned at once forever and the loop spun a core.
    /// Over a paused hour the settings must be looked at a handful of times.
    #[tokio::test(start_paused = true)]
    async fn a_due_check_not_allowed_waits_instead_of_spinning() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let looks = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&looks);
        let task = tokio::spawn(super::every_while_allowed(
            std::time::Duration::from_secs(60),
            super::CHECK_EVERY,
            move || {
                counted.fetch_add(1, Ordering::SeqCst);
                (String::new(), true)
            },
            |_| async { true },
        ));
        // Let the spawned loop run; with real spinning it would yield to
        // the scheduler only on tokio's co-op budget, so give it a few turns.
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        task.abort();
        let n = looks.load(Ordering::SeqCst);
        assert!(n <= 10, "settings looked at {n} times in an hour");
    }

    /// The loop still checks once allowed: an email saved later is picked
    /// up within [`super::RECHECK_SETTINGS`], and then every `every`.
    #[tokio::test(start_paused = true)]
    async fn checks_start_once_allowed_and_repeat() {
        use std::sync::{Arc, Mutex};
        let start = tokio::time::Instant::now();
        let allowed = Arc::new(Mutex::new(false));
        let checks = Arc::new(Mutex::new(Vec::new()));
        let (a, c) = (Arc::clone(&allowed), Arc::clone(&checks));
        let task = tokio::spawn(super::every_while_allowed(
            std::time::Duration::from_secs(60),
            super::CHECK_EVERY,
            move || {
                let on = *a.lock().unwrap();
                (
                    if on {
                        "me@example.com".into()
                    } else {
                        String::new()
                    },
                    true,
                )
            },
            move |_| {
                c.lock().unwrap().push(tokio::time::Instant::now() - start);
                async { true }
            },
        ));
        tokio::time::sleep(std::time::Duration::from_secs(120)).await;
        assert!(checks.lock().unwrap().is_empty());
        *allowed.lock().unwrap() = true;
        tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        task.abort();
        let checks = checks.lock().unwrap();
        assert!(checks.len() >= 2, "{checks:?}");
        assert!(checks[0] <= std::time::Duration::from_secs(120) + super::RECHECK_SETTINGS);
        assert_eq!(checks[1] - checks[0], super::CHECK_EVERY);
    }

    use super::*;

    #[test]
    fn a_newer_release_is_installed_or_told_of_as_wanted() {
        let release = |tag: &str, program: bool| -> pricer_core::update::Release {
            let assets = if program {
                serde_json::json!([{
                    "name": "Orbglass-9.9.9-windows-x64.exe",
                    "size": 3,
                    "browser_download_url": "",
                    "digest": format!("sha256:{}", "a".repeat(64)),
                }])
            } else {
                serde_json::json!([])
            };
            serde_json::from_value(
                serde_json::json!({"tag_name": tag, "html_url": "", "assets": assets}),
            )
            .unwrap()
        };
        let next = |latest: &pricer_core::update::Release, install, tell, exe: Option<&str>| {
            let wanted = Wanted { install, tell };
            what_next(
                Some(latest.clone()),
                "0.1.5",
                wanted,
                exe.map(PathBuf::from),
            )
        };
        let new = release("v0.1.6", true);
        let exe = Some("orbglass.exe");
        let install = Next::Install(new.clone(), "orbglass.exe".into());
        assert_eq!(next(&new, true, true, exe), install);
        assert_eq!(next(&new, true, false, exe), install);
        assert_eq!(next(&new, false, true, exe), Next::Tell(new.clone()));
        assert_eq!(next(&new, false, false, exe), Next::Nothing);
        // A developer's build is told of it, never replaced.
        assert_eq!(next(&new, true, true, None), Next::Tell(new.clone()));
        assert_eq!(next(&new, true, false, None), Next::Nothing);
        assert_eq!(
            next(&release("v0.1.5", true), true, true, exe),
            Next::Nothing,
            "the one running"
        );
        assert_eq!(
            next(&release("v0.1.6", false), false, true, exe),
            Next::Nothing,
            "its program isn't up yet"
        );
        let wanted = |install, tell| Wanted { install, tell };
        assert!(wanted(true, false).anything(true));
        assert!(!wanted(true, false).anything(false));
        assert!(wanted(false, true).anything(false));
        assert!(!wanted(false, false).anything(true));
    }

    #[test]
    fn builds_under_a_target_folder_are_left_alone() {
        assert!(is_dev_build(Path::new(
            "F:/GitHub/Poe2-price-checker/target/release/poe2-pricer.exe"
        )));
        assert!(is_dev_build(Path::new(
            "/repo/target/harness/release/poe2-pricer.exe"
        )));
        assert!(is_dev_build(Path::new(
            "/repo/Target/debug/poe2-pricer.exe"
        )));
        assert!(!is_dev_build(Path::new("/drive/My Drive/poe2-pricer.exe")));
        assert!(
            !is_dev_build(Path::new("/apps/target")),
            "the exe's own name doesn't count"
        );
        assert!(!is_dev_build(Path::new("/apps/targets/poe2-pricer.exe")));
    }

    /// Audit, sixth pass: one download that broke off ended the look for
    /// updates until the app was started again.
    #[tokio::test]
    async fn an_update_that_broke_off_is_tried_again() {
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};
        let server = MockServer::start().await;
        Mock::given(path("/gone"))
            .respond_with(ResponseTemplate::new(502))
            .mount(&server)
            .await;
        Mock::given(path("/new"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"new".to_vec()))
            .mount(&server)
            .await;
        let release = |at: &str| -> pricer_core::update::Release {
            serde_json::from_value(serde_json::json!({
                "tag_name": "v9.9.9",
                "html_url": "",
                "assets": [{
                    "name": "orbglass-9.9.9-windows-x64.exe",
                    "size": 3,
                    "browser_download_url": format!("{}/{at}", server.uri()),
                    // "new"'s own.
                    "digest": "sha256:11507a0e2f5e69d5dfa40a62a1bd7b6ee57e6bcd85c67c9b8431b36fff21c437",
                }],
            }))
            .unwrap()
        };
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("orbglass.exe");
        std::fs::write(&exe, b"old").unwrap();
        let get = |at: &str, exe: &Path| {
            let (release, exe) = (release(at), exe.to_owned());
            async move { download_and_install("me@example.com", &release, exe).await }
        };

        let broke_off = get("gone", &exe).await;
        assert!(
            matches!(broke_off, Err(NotInstalled::Download(_))),
            "{broke_off:?}"
        );
        assert!(looks_on(&broke_off), "tried again at the next look");
        assert_eq!(std::fs::read(&exe).unwrap(), b"old");

        let installed = get("new", &exe).await;
        assert_eq!(installed, Ok(()));
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert!(!looks_on(&installed), "only the restart is left");

        let nowhere = get("new", &dir.path().join("no folder/orbglass.exe")).await;
        assert!(
            matches!(nowhere, Err(NotInstalled::Replace(_))),
            "{nowhere:?}"
        );
        assert!(!looks_on(&nowhere), "it would only be downloaded again");
    }

    #[test]
    fn the_new_program_takes_the_place_of_the_old() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("poe2-pricer.exe");
        std::fs::write(&exe, b"old").unwrap();
        // One left from an earlier update goes.
        std::fs::write(old_file(&exe), b"older").unwrap();
        install(&exe, b"new").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert_eq!(std::fs::read(old_file(&exe)).unwrap(), b"old");
        assert!(!with_suffix(&exe, ".new").exists());

        assert!(clean_up(&exe), "the first start after an update");
        assert!(!old_file(&exe).exists());
        assert!(!clean_up(&exe), "and only the first");
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
    }

    #[test]
    fn an_old_program_that_cant_be_deleted_doesnt_stop_an_update() {
        // Windows won't delete a program that still runs: here, a folder
        // with a file in it stands for one (remove_file refuses it too).
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("poe2-pricer.exe");
        std::fs::write(&exe, b"old").unwrap();
        std::fs::create_dir(old_file(&exe)).unwrap();
        std::fs::write(old_file(&exe).join("running"), b"").unwrap();
        install(&exe, b"new").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        // Again, with that one still stuck too.
        install(&exe, b"newer").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"newer");
        assert!(clean_up(&exe), "the first start after an update");
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            left.len(),
            2,
            "only the program and the stuck one: {left:?}"
        );
        assert!(old_file(&exe).exists());
    }

    #[test]
    fn a_failed_install_leaves_the_program_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        // No program there to move aside.
        let exe = dir.path().join("poe2-pricer.exe");
        assert!(install(&exe, b"new").is_err());
        assert!(!exe.exists());
        assert!(!with_suffix(&exe, ".new").exists(), "nothing left behind");
        // A folder that isn't there: nothing can be written.
        let gone = dir.path().join("gone").join("poe2-pricer.exe");
        assert!(install(&gone, b"new").is_err());
    }

    #[test]
    fn a_restart_keeps_the_arguments_and_waits_for_this_process() {
        let args = [
            "--config",
            "c.toml",
            WAIT_FOR,
            "7",
            "--wait-for=8",
            UPDATED_FROM,
            "0.1.1",
            "--updated-from=0.1.2",
        ]
        .map(OsString::from);
        assert_eq!(
            restart_args(args, 42, "0.1.3"),
            ["--config", "c.toml", WAIT_FOR, "42", UPDATED_FROM, "0.1.3"].map(OsString::from)
        );
        assert_eq!(
            restart_args([], 1, "0.2.0"),
            [WAIT_FOR, "1", UPDATED_FROM, "0.2.0"].map(OsString::from)
        );
    }
}
