//! Tailscale, the private network that carries the phone page from the
//! player's PC to their phone. The app only tells the player's own Tailscale,
//! by its own command, to pass the page on (`tailscale serve`), and to stop.
//!
//! Plain http and not https on that side: everything between two devices of
//! the network is encrypted by Tailscale already, and an https certificate
//! would put the PC's name on a public list for good.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Deserialize;

/// How Tailscale stands on this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    NotInstalled,
    /// Installed, and signed out or switched off.
    Off,
    /// On, with this PC's name on the network.
    On(String),
}

/// Its command.
fn program() -> Option<PathBuf> {
    let folder = std::env::var_os("ProgramFiles")?;
    let exe = PathBuf::from(folder)
        .join("Tailscale")
        .join("tailscale.exe");
    exe.is_file().then_some(exe)
}

/// Runs its command, for ten seconds at most: it waits for ever when its
/// service hangs, or asks something no one is there to answer.
fn run(args: &[&str]) -> Result<String, String> {
    let exe = program().ok_or("Tailscale isn't installed on this PC.")?;
    let mut command = Command::new(exe);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(crate::pob_calc::process::CREATE_NO_WINDOW);
    }
    let failed = |e: std::io::Error| format!("Tailscale couldn't be asked: {e}");
    let mut child = command.spawn().map_err(failed)?;
    let (out, err) = (child.stdout.take(), child.stderr.take());
    // Read while it runs: its status can be more than a pipe holds.
    let reading = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_string(&mut text);
            }
            text
        })
    };
    let out = reading(out.map(|p| Box::new(p) as _));
    let err = reading(err.map(|p| Box::new(p) as _));
    let started = Instant::now();
    let ended = loop {
        match child.try_wait().map_err(failed)? {
            Some(ended) => break ended,
            None if started.elapsed() > Duration::from_secs(10) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Tailscale didn't answer.".into());
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let (out, err) = (
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default(),
    );
    if ended.success() {
        return Ok(out);
    }
    let why = if err.trim().is_empty() { out } else { err };
    Err(format!("Tailscale said: {}", why.trim()))
}

/// How it stands now. Takes a moment: never on the overlay's own thread.
pub fn standing() -> Result<Standing, String> {
    if program().is_none() {
        return Ok(Standing::NotInstalled);
    }
    read(&run(&["status", "--json"])?)
}

fn read(status: &str) -> Result<Standing, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Status {
        backend_state: String,
        #[serde(rename = "Self")]
        this: Option<Device>,
    }
    #[derive(Deserialize)]
    struct Device {
        /// `my-pc.tail1234.ts.net.`
        #[serde(default, rename = "DNSName")]
        name: String,
    }
    let status: Status = serde_json::from_str(status)
        .map_err(|e| format!("Tailscale's answer couldn't be read: {e}"))?;
    let name = status.this.map(|d| d.name).unwrap_or_default();
    Ok(match name.trim_end_matches('.') {
        name if status.backend_state == "Running" && !name.is_empty() => {
            Standing::On(name.to_owned())
        }
        _ => Standing::Off,
    })
}

/// Has Tailscale pass `port` on to the player's own devices, now and after a
/// restart of the PC. Only while the page is on does anything answer there.
pub fn pass_on(port: u16) -> Result<(), String> {
    let to = format!("http://127.0.0.1:{port}");
    run(&["serve", "--bg", &format!("--http={port}"), &to]).map(drop)
}

/// Ends [`pass_on`]. This port alone: the player may have Tailscale pass on
/// something of their own.
pub fn stop(port: u16) -> Result<(), String> {
    run(&["serve", &format!("--http={port}"), "off"]).map(drop)
}

/// The page's address on the phone.
pub fn address(name: &str, port: u16) -> String {
    format!("http://{name}:{port}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hand-written, after Tailscale's `ipnstate.Status`.
    #[test]
    fn its_status_gives_the_pc_s_name_while_it_is_on() {
        let on = r#"{"Version":"1.92.0","BackendState":"Running","Self":{"DNSName":"my-pc.tail1234.ts.net.","Online":true},"Peer":{}}"#;
        assert_eq!(read(on), Ok(Standing::On("my-pc.tail1234.ts.net".into())));
        for off in [
            r#"{"BackendState":"NeedsLogin","Self":{"DNSName":""}}"#,
            r#"{"BackendState":"Stopped","Self":{"DNSName":"my-pc.tail1234.ts.net."}}"#,
            r#"{"BackendState":"NoState","Self":null}"#,
        ] {
            assert_eq!(read(off), Ok(Standing::Off), "{off}");
        }
        assert!(read("not running").is_err());
    }
}
