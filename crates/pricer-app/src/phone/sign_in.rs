//! The phone page's own sign-in. A press on the PC shows a code; the phone
//! types it once and gets a long random token in a cookie, by which it is
//! known from then on.
//!
//! A code and not a password: nothing to choose badly, to reuse from another
//! site or to forget, and only somebody at the PC can let a phone in. It
//! works once, for ten minutes, and dies at the fifth wrong try, so guessing
//! is hopeless: 31^8 codes.
//!
//! Only a hash of each token is kept (`phone.json`): the file lets nobody in.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const FILE: &str = "phone.json";
/// Without the letters and digits taken for one another (0 O, 1 I L).
const LETTERS: &[u8; 31] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
const CODE_LENGTH: usize = 8;
const CODE_LASTS: Duration = Duration::from_secs(10 * 60);
const TRIES: u8 = 5;
/// The most phones at once: one more puts out the oldest.
const PHONES: usize = 5;

/// A phone let in.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Phone {
    /// SHA-256 of its token, in hex.
    token: String,
    /// Unix seconds.
    since: u64,
}

struct Code {
    letters: String,
    made: Instant,
    tries: u8,
}

pub struct SignIn {
    file: PathBuf,
    phones: Vec<Phone>,
    code: Option<Code>,
}

impl SignIn {
    pub fn load(cache_dir: &Path) -> Self {
        let file = cache_dir.join(FILE);
        // One that can't be read lets nobody in: the safe way to be wrong.
        let phones = std::fs::read_to_string(&file)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        Self {
            file,
            phones,
            code: None,
        }
    }

    /// A new code to show (`K7MF-2QXP`), in place of any before it.
    pub fn new_code(&mut self) -> Result<String> {
        let mut letters = String::new();
        while letters.len() < CODE_LENGTH {
            // 248 is the last multiple of 31 in a byte: the few above it are
            // drawn again, or the first letters would come up more often.
            letters.extend(
                random::<16>()?
                    .iter()
                    .filter(|b| **b < 248)
                    .map(|b| char::from(LETTERS[usize::from(b % 31)]))
                    .take(CODE_LENGTH - letters.len()),
            );
        }
        self.code = Some(Code {
            letters,
            made: Instant::now(),
            tries: 0,
        });
        Ok(self.code().context("no code")?.0)
    }

    /// The code to show and how long it lasts, while there is one.
    pub fn code(&self) -> Option<(String, Duration)> {
        let code = self.code.as_ref()?;
        let left = CODE_LASTS.checked_sub(code.made.elapsed())?;
        let (a, b) = code.letters.split_at(CODE_LENGTH / 2);
        Some((format!("{a}-{b}"), left))
    }

    /// Lets a phone in with the code: its token. Or why not, in words.
    pub fn enter(&mut self, typed: &str, now: u64) -> Result<String, String> {
        if self.code().is_none() {
            self.code = None;
            return Err("There is no code right now. Press “Add a phone” on your PC.".into());
        }
        let typed: String = typed
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_uppercase())
            .collect();
        let code = self.code.as_mut().expect("seen above");
        if typed != code.letters {
            code.tries += 1;
            if code.tries >= TRIES {
                self.code = None;
                return Err("Too many wrong tries. Press “Add a phone” on your PC again.".into());
            }
            return Err("That isn't the code on your PC.".into());
        }
        let token = random::<32>()
            .map(|b| hex(&b))
            .map_err(|e| format!("{e:#}"))?;
        let mut phones = self.phones.clone();
        phones.push(Phone {
            token: hash(&token),
            since: now,
        });
        let over = phones.len().saturating_sub(PHONES);
        phones.drain(..over);
        // The code goes only once the phone is really in.
        self.save(phones).map_err(|e| format!("{e:#}"))?;
        self.code = None;
        Ok(token)
    }

    /// Whether a request with this token is from a phone let in.
    pub fn knows(&self, token: &str) -> bool {
        // Hashes are compared, so how long it takes says nothing of a token.
        let token = hash(token);
        self.phones.iter().any(|p| p.token == token)
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn phones(&self) -> usize {
        self.phones.len()
    }

    /// Puts every phone out, and any code with them.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn forget_all(&mut self) -> Result<()> {
        self.code = None;
        // Out at once, even if the file can't be written (then said).
        self.phones.clear();
        self.save(Vec::new())
    }

    fn save(&mut self, phones: Vec<Phone>) -> Result<()> {
        crate::config_file::write_atomically(&self.file, &serde_json::to_vec(&phones)?)
            .context("the phone couldn't be remembered")?;
        self.phones = phones;
        Ok(())
    }
}

/// Random bytes from the system.
fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes)
        .map_err(|e| anyhow::anyhow!("no random numbers from the system: {e}"))?;
    Ok(bytes)
}

fn hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrong(code: &str) -> String {
        let first = if code.starts_with('2') { '3' } else { '2' };
        format!("{first}{}", &code[1..])
    }

    #[test]
    fn a_code_lets_one_phone_in_for_good() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = SignIn::load(dir.path());
        assert!(s.enter("", 1).is_err(), "no code: nobody gets in");
        let code = s.new_code().unwrap();
        assert_eq!(code.len(), CODE_LENGTH + 1);
        // As a phone's keyboard may write it.
        let token = s.enter(&format!(" {} ", code.to_lowercase()), 1).unwrap();
        assert!(s.knows(&token));
        assert!(!s.knows(""));
        assert!(s.enter(&code, 1).is_err(), "a code works once");
        // Known after a restart, by a hash alone.
        let kept = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert!(!kept.contains(&token));
        let mut s = SignIn::load(dir.path());
        assert!(s.knows(&token));
        s.forget_all().unwrap();
        assert!(!s.knows(&token));
        assert!(!SignIn::load(dir.path()).knows(&token));
    }

    #[test]
    fn five_wrong_tries_end_a_code() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = SignIn::load(dir.path());
        let code = s.new_code().unwrap();
        for _ in 0..TRIES {
            assert!(s.enter(&wrong(&code), 1).is_err());
        }
        assert!(s.enter(&code, 1).is_err());
        assert!(s.code().is_none());
    }

    #[test]
    fn a_code_ends_after_ten_minutes() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = SignIn::load(dir.path());
        let code = s.new_code().unwrap();
        // A PC up for less than that has no such instant.
        let Some(then) = Instant::now().checked_sub(CODE_LASTS + Duration::from_secs(1)) else {
            return;
        };
        s.code.as_mut().unwrap().made = then;
        assert!(s.code().is_none());
        assert!(s.enter(&code, 1).is_err());
    }

    #[test]
    fn a_sixth_phone_puts_out_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = SignIn::load(dir.path());
        let tokens: Vec<_> = (0..=PHONES)
            .map(|_| {
                let code = s.new_code().unwrap();
                s.enter(&code, 1).unwrap()
            })
            .collect();
        assert!(!s.knows(&tokens[0]));
        assert!(tokens[1..].iter().all(|t| s.knows(t)));
    }
}
