//! Error reports to Sentry (D39): off unless the user turns them on, and
//! absent from builds made without `ENCORE_SENTRY_DSN`.
//!
//! The client starts at launch when the build has a DSN, so a crash after
//! the user said yes is caught, but nothing leaves the computer while the
//! setting is off: `before_send` and `before_breadcrumb` drop everything
//! until [`set_consent`] says otherwise, and the switch takes effect at
//! once, in either direction, without a restart. The setting is read when
//! the database opens; a crash before that isn't reported.
//!
//! What is sent: `tracing` errors and panics, with their stack, the Encore
//! version, the OS and architecture, the last 40 `info`/`warn` lines as
//! breadcrumbs, and one event per launch for each way the player engine
//! needs an update (`needs_update`). Every string goes through
//! [`encore_core::redact::for_report`] first (secrets, URL queries, home
//! folders, song and list ids), and the host name, user and IP are left
//! out.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use encore_core::redact::{for_report, without_home};
use parking_lot::Mutex;
use sentry::protocol::{Breadcrumb, DebugImage, Event, Value};

/// Encore's Sentry project, built in by whoever builds Encore (like the
/// Discord application id, D31). Not a secret: it can only send events.
const DSN: Option<&str> = option_env!("ENCORE_SENTRY_DSN");

static CONSENT: AtomicBool = AtomicBool::new(false);

/// This build can send error reports; without a DSN the setting is hidden.
pub fn available() -> bool {
    DSN.is_some_and(|d| !d.trim().is_empty())
}

pub fn consent() -> bool {
    CONSENT.load(Ordering::SeqCst)
}

/// The user turned reports on or off: from now on, nothing is kept or sent
/// while off. Breadcrumbs gathered so far are dropped either way.
pub fn set_consent(on: bool) {
    CONSENT.store(on, Ordering::SeqCst);
    sentry::configure_scope(|s| s.clear_breadcrumbs());
}

/// Start the client, before any other thread, so every thread's hub
/// inherits it. The guard flushes what is queued when Encore exits.
pub fn init() -> Option<sentry::ClientInitGuard> {
    let dsn = DSN.filter(|_| available())?;
    let opts = gated(sentry::ClientOptions::new())
        .dsn(dsn)
        .release(concat!("encore@", env!("CARGO_PKG_VERSION")))
        .environment(if cfg!(debug_assertions) { "development" } else { "production" })
        .send_default_pii(false)
        .attach_stacktrace(true)
        .max_breadcrumbs(40)
        // Encore's own frames first when reading a stack.
        .in_app_include(vec!["encore"])
        .in_app_exclude(vec!["tracing", "tracing_core", "tracing_subscriber", "sentry", "sentry_core", "sentry_tracing", "std", "core", "tokio"])
        // Not the host name, which the contexts integration fills in otherwise.
        .server_name("");
    let guard = sentry::init(opts);
    sentry::configure_scope(|s| s.set_user(None));
    Some(guard)
}

/// Send what is queued, for at most two seconds (before Encore exits:
/// `process::exit` skips the guard).
pub fn flush() {
    if let Some(c) = sentry::Hub::current().client() {
        c.flush(Some(std::time::Duration::from_secs(2)));
    }
}

/// The consent gate and the scrubber: nothing is kept or sent while the
/// setting is off.
fn gated(o: sentry::ClientOptions) -> sentry::ClientOptions {
    o.before_send(|e| if consent() && !is_library_log(&e) { Some(scrub_event(e)) } else { None }).before_breadcrumb(|b| if consent() { Some(scrub_breadcrumb(b)) } else { None })
}

/// A line a library wrote through `log` (Symphonia calls a song it couldn't
/// read an error). Encore reports its own errors, with their cause.
fn is_library_log(e: &Event) -> bool {
    e.logger.as_deref() == Some("log")
}

/// The `tracing` side: errors become events, `info` and `warn` lines
/// breadcrumbs. The crash line the log writes is left out (the panic
/// integration reports the panic itself, with its stack).
pub fn layers<S>() -> Option<impl tracing_subscriber::Layer<S>>
where
    S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
{
    use sentry::integrations::tracing::{BreadcrumbLayer, ErrorLayer};
    use tracing_subscriber::Layer;
    use tracing_subscriber::filter::{LevelFilter, filter_fn};
    available().then(|| {
        let not_crash = filter_fn(|m| m.target() != crate::logging::CRASH_TARGET);
        ErrorLayer::new()
            .with_filter(LevelFilter::ERROR)
            .with_filter(not_crash.clone())
            .and_then(BreadcrumbLayer::new().with_filter(LevelFilter::INFO).with_filter(not_crash))
    })
}

/// D37's "Encore needs an update", once per cause and player per launch.
/// The song isn't named: a video id says what the user listened to.
pub fn needs_update_hook() -> encore_resolver::NeedsUpdateHook {
    static SENT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    Arc::new(|n: encore_resolver::NeedsUpdate| {
        if !consent() || !available() {
            return;
        }
        let key = format!("{}|{}", n.cause, n.player.as_deref().unwrap_or("-"));
        if !SENT.get_or_init(Default::default).lock().insert(key) {
            return;
        }
        sentry::capture_event(needs_update_event(&n));
    })
}

fn needs_update_event(n: &encore_resolver::NeedsUpdate) -> Event<'static> {
    let mut tags = BTreeMap::new();
    tags.insert("resolver.cause".to_string(), n.cause.to_string());
    tags.insert("resolver.client".to_string(), n.client.clone());
    tags.insert("resolver.player".to_string(), n.player.clone().unwrap_or_else(|| "none".into()));
    tags.insert("resolver.signed_in".to_string(), n.signed_in.to_string());
    let mut ctx = BTreeMap::new();
    ctx.insert("cause".to_string(), Value::from(n.cause));
    ctx.insert("detail".to_string(), Value::from(n.detail.clone()));
    ctx.insert("player".to_string(), n.player.clone().map(Value::from).unwrap_or(Value::Null));
    ctx.insert("signed_in".to_string(), Value::from(n.signed_in));
    ctx.insert("attempts".to_string(), Value::from(n.attempts.clone()));
    ctx.insert("extractor".to_string(), Value::from(format!("yt-dlp {} ({})", encore_resolver::YT_DLP_VERSION, encore_resolver::YT_DLP_COMMIT)));
    ctx.insert("solver".to_string(), Value::from(format!("yt-dlp-ejs {} on {}", encore_resolver::EJS_VERSION, encore_resolver::ENGINE)));
    let mut contexts = BTreeMap::new();
    contexts.insert("resolver".to_string(), sentry::protocol::Context::Other(ctx));
    Event {
        level: sentry::Level::Error,
        logger: Some("encore_resolver".into()),
        message: Some(format!("Encore needs an update: {} ({})", n.cause, n.client)),
        fingerprint: vec!["resolver-needs-update".into(), n.cause.into()].into(),
        tags,
        contexts,
        ..Default::default()
    }
}

fn scrub_value(v: &mut Value) {
    match v {
        Value::String(s) => *s = for_report(s),
        Value::Array(a) => a.iter_mut().for_each(scrub_value),
        Value::Object(o) => o.values_mut().for_each(scrub_value),
        _ => {}
    }
}

/// `tracing` fields that name a song, a list or a cover: never sent, even
/// when the id wouldn't look like one.
const ID_FIELDS: [&str; 7] = ["video", "video_id", "track", "track_id", "playlist", "browse_id", "key"];

fn scrub_map(m: &mut BTreeMap<String, Value>) {
    for (k, v) in m.iter_mut() {
        if ID_FIELDS.contains(&k.as_str()) {
            *v = Value::from("<id>");
        } else {
            scrub_value(v);
        }
    }
}

fn scrub_breadcrumb(mut b: Breadcrumb) -> Breadcrumb {
    b.message = b.message.map(|m| for_report(&m));
    scrub_map(&mut b.data);
    b
}

/// Everything an event says, as a report may say it (see the module notes).
pub fn scrub_event(mut e: Event<'static>) -> Event<'static> {
    e.server_name = None;
    e.user = None;
    e.request = None;
    e.modules.clear();
    e.message = e.message.map(|m| for_report(&m));
    if let Some(l) = &mut e.logentry {
        l.message = for_report(&l.message);
        l.params.iter_mut().for_each(scrub_value);
    }
    e.culprit = e.culprit.map(|c| for_report(&c));
    e.transaction = e.transaction.map(|t| for_report(&t));
    e.tags = std::mem::take(&mut e.tags).into_iter().map(|(k, v)| (k, for_report(&v))).collect();
    scrub_map(&mut e.extra);
    for c in e.contexts.values_mut() {
        if let sentry::protocol::Context::Other(m) = c {
            scrub_map(m);
        }
    }
    for b in e.breadcrumbs.values.iter_mut() {
        *b = scrub_breadcrumb(std::mem::take(b));
    }
    for x in e.exception.values.iter_mut() {
        x.value = x.value.take().map(|v| for_report(&v));
        if let Some(st) = &mut x.stacktrace {
            scrub_frames(&mut st.frames);
        }
    }
    for t in e.threads.values.iter_mut() {
        t.name = t.name.take().map(|n| for_report(&n));
        if let Some(st) = &mut t.stacktrace {
            scrub_frames(&mut st.frames);
        }
    }
    if let Some(st) = &mut e.stacktrace {
        scrub_frames(&mut st.frames);
    }
    // Where the binary and its libraries are: no home folder in them.
    for img in e.debug_meta.to_mut().images.iter_mut() {
        match img {
            DebugImage::Symbolic(s) => {
                s.name = without_home(&s.name);
                s.debug_file = s.debug_file.take().map(|f| without_home(&f));
            }
            DebugImage::Apple(a) => a.name = without_home(&a.name),
            _ => {}
        }
    }
    e
}

/// Source paths keep their shape (they are how a frame is read), only
/// without the home folder of whoever built Encore.
fn scrub_frames(frames: &mut [sentry::protocol::Frame]) {
    for f in frames {
        f.filename = f.filename.take().map(|p| without_home(&p));
        f.abs_path = f.abs_path.take().map(|p| without_home(&p));
        f.vars.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANARY: &str = "CANARYcanary0123456789";

    #[test]
    fn events_lose_secrets_people_and_songs() {
        let mut e = Event { server_name: Some("someones-mac.local".into()), message: Some(format!("resolve 4D7u5KF7SP8 failed: SAPISID={CANARY} at https://rr1---sn-x.googlevideo.com/videoplayback?sig={CANARY}")), ..Default::default() };
        e.user = Some(sentry::User { id: Some("u".into()), ..Default::default() });
        e.tags.insert("path".into(), "/Users/someone/Music".into());
        e.extra.insert("cookie".into(), Value::from(format!("__Secure-3PSID={CANARY}")));
        let mut fields = BTreeMap::new();
        fields.insert("video".to_string(), Value::from("abcdefghijk"));
        fields.insert("file".to_string(), Value::from("C:\\Users\\someone\\AppData\\Local\\x"));
        e.contexts.insert("Rust Tracing Fields".into(), sentry::protocol::Context::Other(fields));
        e.breadcrumbs.values.push(Breadcrumb { message: Some(format!("innertube SAPISIDHASH 1730000000_0123456789abcdef /home/someone/.cache list=PLgVLQgm4lkANkwLnIYZiwf6o2jKIc5Th3")), ..Default::default() });
        e.exception.values.push(sentry::protocol::Exception { ty: "panic".into(), value: Some(format!("token {CANARY} in /Users/someone/x")), ..Default::default() });
        let out = serde_json::to_string(&scrub_event(e)).unwrap();
        for gone in [CANARY, "someone", "4D7u5KF7SP8", "abcdefghijk", "PLgVLQgm4lk", "0123456789abcdef", "sig=", "\"user\""] {
            assert!(!out.contains(gone), "{gone} in {out}");
        }
        assert!(out.contains("~/Music") && out.contains("googlevideo.com/videoplayback"), "{out}");
    }

    #[test]
    fn frames_keep_their_paths_without_the_home_folder() {
        let mut f = vec![sentry::protocol::Frame { abs_path: Some("/Users/builder/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/x.rs".into()), filename: Some("src/lib.rs".into()), ..Default::default() }];
        scrub_frames(&mut f);
        assert_eq!(f[0].abs_path.as_deref(), Some("~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/x.rs"));
        assert_eq!(f[0].filename.as_deref(), Some("src/lib.rs"));
    }

    #[test]
    fn nothing_is_kept_or_sent_without_consent() {
        // The same gate `init` installs, run as Sentry runs it.
        let opts = gated(sentry::ClientOptions::new());
        let events = sentry::test::with_captured_events_options(
            || {
                set_consent(false);
                sentry::add_breadcrumb(Breadcrumb { message: Some("before".into()), ..Default::default() });
                sentry::capture_message("off", sentry::Level::Error);
                set_consent(true);
                sentry::add_breadcrumb(Breadcrumb { message: Some("after 4D7u5KF7SP8".into()), ..Default::default() });
                sentry::capture_message("on", sentry::Level::Error);
                set_consent(false);
                sentry::capture_message("off again", sentry::Level::Error);
            },
            opts,
        );
        assert_eq!(events.len(), 1, "only the event sent while on");
        let e = &events[0];
        assert_eq!(e.message.as_deref(), Some("on"));
        let crumbs: Vec<_> = e.breadcrumbs.values.iter().filter_map(|b| b.message.clone()).collect();
        assert_eq!(crumbs, vec!["after <id>".to_string()], "nothing from before consent, and no song");
    }

    #[test]
    fn a_librarys_own_log_lines_are_not_reports() {
        let line = Event { logger: Some("log".into()), message: Some("probe reached EOF at 0 bytes".into()), ..Default::default() };
        assert!(is_library_log(&line));
        let ours = Event { logger: Some("encore_player".into()), ..Default::default() };
        assert!(!is_library_log(&ours));
    }

    #[test]
    fn a_needs_update_event_groups_by_cause() {
        let n = encore_resolver::NeedsUpdate { cause: "solver", client: "tv".into(), detail: "no n function".into(), player: Some("9fcf08e8/tv".into()), signed_in: false, attempts: vec!["tv: solver: no n function (status OK, 3 formats, …)".into()] };
        let e = needs_update_event(&n);
        assert_eq!(e.fingerprint.iter().map(|f| f.to_string()).collect::<Vec<_>>(), vec!["resolver-needs-update", "solver"]);
        assert_eq!(e.tags.get("resolver.player").map(String::as_str), Some("9fcf08e8/tv"));
        assert_eq!(e.tags.get("resolver.client").map(String::as_str), Some("tv"));
    }
}
