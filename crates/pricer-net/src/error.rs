//! What can go wrong talking to the trade site or poe.ninja.

use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NetError {
    #[error("set contact_email in the config before searching the trade site")]
    NoContact,
    /// The app couldn't set up its clients (why, as the app says it).
    #[error("{0}")]
    NotReady(String),
    /// This program is pacing itself under the server's limits (rule 4: a
    /// wait over 10 s is refused, not queued). Nothing was sent.
    #[error("rate limited, try again in {}s", .retry_in.as_secs().max(1))]
    RateLimited { retry_in: Duration },
    /// The same request failed a moment ago: it isn't sent again until
    /// `retry_in` has passed (a failing answer mustn't use up the budget).
    #[error("{service} failed a moment ago; try again in {}s", .retry_in.as_secs().max(1))]
    FailedRecently {
        service: &'static str,
        retry_in: Duration,
    },
    /// The server itself blocked requests (a 429, or a penalty it reported):
    /// a request broke one of its limits. Nothing more is sent until it ends.
    #[error(
        "{service} blocked requests for {}s: it counted too many; nothing more is sent until then",
        .retry_in.as_secs().max(1)
    )]
    Penalized {
        service: &'static str,
        retry_in: Duration,
    },
    /// The server answered with an `error` object (even on HTTP 200).
    #[error("{service} error {code}: {message}")]
    Api {
        service: &'static str,
        code: i64,
        message: String,
    },
    /// GGG no longer takes the player's sign-in: it lasts 7 days from when
    /// they signed in, however often it is renewed (GGG's developer docs on
    /// public clients). Nothing but signing in again helps, so this is told
    /// apart from every other failure, and says where to do it.
    #[error(
        "your sign-in to GGG has ended (GGG ends each one after 7 days): sign in again under Settings > Character import"
    )]
    SignInEnded,
    #[error("{service} answered HTTP {status}")]
    Status { service: &'static str, status: u16 },
    /// A 403 with an HTML page: a Cloudflare challenge, not the API.
    #[error(
        "{service} blocked the request with a challenge page (HTTP 403); try again later or open the site in a browser"
    )]
    Challenged { service: &'static str },
    /// No connection could be opened: nothing was sent.
    #[error("can't reach {service}: {message}")]
    Unreachable {
        service: &'static str,
        message: String,
    },
    #[error("network error talking to {service}: {message}")]
    Network {
        service: &'static str,
        message: String,
    },
    /// The item isn't on the trade site's static list, so the exchange
    /// can't be asked for it.
    #[error("the trade site's exchange doesn't list {name}")]
    NotExchanged { name: String },
    /// poe.ninja doesn't track the trade league, so it has no market for it.
    #[error("poe.ninja has no prices for {league}")]
    NoNinjaLeague { league: String },
    /// The cache folder can't be written, so the limits the next run must
    /// keep to (a 429's wait, poe.ninja's hourly budget) would be lost:
    /// nothing is sent until it can be (rules 4 and 6).
    #[error(
        "can't write the cache folder ({message}), where {service}'s limits are kept; nothing is sent to it until the folder can be written"
    )]
    CacheUnwritable {
        service: &'static str,
        message: String,
    },
    /// The response wasn't the JSON expected; the API may have changed.
    #[error("{service} sent something unexpected: {message}")]
    Unexpected {
        service: &'static str,
        message: String,
    },
    /// The trade site found a price check's search too big
    /// ([`NetError::too_complex`]), with what the player can do about it.
    #[error("{}", too_complex_words(*.signed_in))]
    TooComplex { signed_in: bool },
}

fn too_complex_words(signed_in: bool) -> &'static str {
    if signed_in {
        "the trade site doesn't allow a search this big: untick some modifiers and search again"
    } else {
        "the trade site only allows small searches from someone who isn't signed in: sign in \
         under Settings > Character import (and keep \"Use my GGG sign-in for trade searches\" \
         ticked), or untick some modifiers"
    }
}

impl NetError {
    /// The trade site refused a search for its size ("Query is too complex.
    /// Please reduce the amount of filters used. Logging in will increase
    /// this limit."). It has no code of its own: 2 is any bad search.
    pub fn too_complex(&self) -> bool {
        match self {
            NetError::TooComplex { .. } => true,
            NetError::Api { message, .. } => message.contains("too complex"),
            _ => false,
        }
    }
}
