//! The service abstraction (D2) and the stream resolver seam (D3).

use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::Mutex;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::error::Result;
use crate::model::*;
use crate::redact::Secret;

/// Immutable per-request account context. A request started under one
/// `epoch` whose result arrives after an account switch is dropped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestContext {
    pub account: String,
    pub epoch: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub signed_in: bool,
    pub library: bool,
    pub mutations: bool,
    pub radio: bool,
    pub lyrics: bool,
}

#[async_trait]
pub trait MusicService: Send + Sync {
    fn service(&self) -> ServiceId;
    fn capabilities(&self) -> Capabilities;
    /// The context new requests should run under.
    fn context(&self) -> RequestContext;

    async fn home(&self, ctx: &RequestContext) -> Result<Page>;
    async fn explore(&self, ctx: &RequestContext) -> Result<Page>;
    async fn browse_page(&self, ctx: &RequestContext, browse_id: &str, params: Option<&str>) -> Result<Page>;
    async fn more_shelves(&self, ctx: &RequestContext, cursor: &str) -> Result<Page>;
    async fn search(&self, ctx: &RequestContext, query: &str, filter: Option<SearchFilter>) -> Result<SearchResults>;
    async fn search_more(&self, ctx: &RequestContext, cursor: &str) -> Result<SearchResults>;
    async fn suggestions(&self, ctx: &RequestContext, query: &str) -> Result<Vec<String>>;
    async fn collection(&self, ctx: &RequestContext, id: &ItemId) -> Result<Collection>;
    /// A collection reached by a link that carries `params` (an artist's
    /// "All songs"): the link is followed as given, never rebuilt. Without
    /// `params` it is `collection`.
    async fn collection_at(&self, ctx: &RequestContext, id: &ItemId, params: Option<&str>) -> Result<Collection> {
        match params {
            None => self.collection(ctx, id).await,
            Some(_) => Err(unsupported()),
        }
    }
    async fn collection_more(&self, ctx: &RequestContext, cursor: &str) -> Result<(Vec<Entry>, Option<String>)>;
    /// Like `collection_more`, but tells a real end of the list from one
    /// that stopped making progress (D23: removals are only applied after a
    /// list that really ended).
    async fn collection_more_checked(&self, ctx: &RequestContext, cursor: &str) -> Result<(Vec<Entry>, More)> {
        let (entries, next) = self.collection_more(ctx, cursor).await?;
        Ok((entries, next.map(More::Next).unwrap_or(More::Ended)))
    }
    async fn artist(&self, ctx: &RequestContext, id: &ItemId) -> Result<Artist>;
    async fn library(&self, ctx: &RequestContext, section: LibrarySection) -> Result<LibraryPage>;
    async fn library_more(&self, ctx: &RequestContext, section: LibrarySection, cursor: &str) -> Result<LibraryPage>;
    async fn track(&self, ctx: &RequestContext, id: &ItemId) -> Result<Track>;
    async fn up_next(&self, ctx: &RequestContext, seed: &RadioSeed, cursor: Option<&str>) -> Result<UpNext>;
    async fn set_like(&self, ctx: &RequestContext, id: &ItemId, liked: bool) -> Result<MutationOutcome>;
    async fn set_saved(&self, ctx: &RequestContext, playlist_id: &str, saved: bool) -> Result<MutationOutcome>;
    async fn set_subscribed(&self, ctx: &RequestContext, channel_id: &str, subscribed: bool) -> Result<MutationOutcome>;
    /// Add tracks. Unless `allow_duplicates`, a song already in the playlist
    /// is refused with `Duplicate` and nothing is added.
    async fn playlist_add(&self, ctx: &RequestContext, playlist_id: &str, tracks: &[ItemId], allow_duplicates: bool) -> Result<MutationOutcome>;
    async fn playlist_remove(&self, ctx: &RequestContext, playlist_id: &str, entries: &[(ItemId, String)]) -> Result<MutationOutcome>;
    /// Service-native lyrics (timed if possible).
    async fn lyrics(&self, ctx: &RequestContext, id: &ItemId) -> Result<Option<Lyrics>>;

    /// Create a playlist, optionally with its first songs, in one request.
    async fn playlist_create(&self, _ctx: &RequestContext, _title: &str, _description: &str, _privacy: Privacy, _tracks: &[ItemId]) -> Result<PlaylistCreated> {
        Err(unsupported())
    }
    async fn playlist_edit(&self, _ctx: &RequestContext, _playlist_id: &str, _edit: &PlaylistEdit) -> Result<MutationOutcome> {
        Err(unsupported())
    }
    async fn playlist_delete(&self, _ctx: &RequestContext, _playlist_id: &str) -> Result<MutationOutcome> {
        Err(unsupported())
    }
    /// Move the entry `set_video_id` before `before` (another entry's
    /// `setVideoId`), or to the end when `None`.
    async fn playlist_move(&self, _ctx: &RequestContext, _playlist_id: &str, _set_video_id: &str, _before: Option<&str>) -> Result<MutationOutcome> {
        Err(unsupported())
    }
    /// The signed-in listening history, grouped as the service groups it.
    async fn history(&self, _ctx: &RequestContext) -> Result<HistoryPage> {
        Err(unsupported())
    }
    async fn history_more(&self, _ctx: &RequestContext, _cursor: &str) -> Result<HistoryPage> {
        Err(unsupported())
    }
    /// Remove rows (by `HistoryRow::row_id`) from the history.
    async fn history_remove(&self, _ctx: &RequestContext, _row_ids: &[String]) -> Result<MutationOutcome> {
        Err(unsupported())
    }
    /// The other version of `track` (song ↔ music video), if the service
    /// pairs one with it.
    async fn counterpart(&self, _ctx: &RequestContext, _track: &Track) -> Result<Option<Counterpart>> {
        Ok(None)
    }
    /// Tell the service the user isn't interested in a song (D36), with the
    /// token of a row seen this session. `None`: no token is held for it.
    async fn not_interested(&self, _ctx: &RequestContext, _video_id: &str) -> Result<Option<MutationOutcome>> {
        Ok(None)
    }
}

fn unsupported() -> crate::error::AppError {
    crate::error::AppError::new(crate::error::ErrorCode::Unsupported, "This service does not support that.")
}

/// Where a collection's next page leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum More {
    /// Another page, behind this cursor.
    Next(String),
    /// The list ended.
    Ended,
    /// The service repeated its continuation or sent an empty page that
    /// still had one: the list may be longer than what arrived.
    Stalled,
}

/// What the queue lets in (D36 block list, D27 hidden podcasts). The app
/// implements it over the block list and its settings (lane D); the player
/// asks it before admitting songs: radio, autoplay, shuffle and the other
/// paths D36 names (lane A). Answers come from memory: it is asked inside
/// the player's lock.
pub trait Admission: Send + Sync {
    fn admits(&self, track: &Track) -> bool;
}

// ---------- downloads (D23) ----------

/// A downloaded song, ready to play from disk.
#[derive(Clone, Debug)]
pub struct LocalFile {
    pub path: PathBuf,
    pub itag: u32,
    pub codec: String,
    pub kbps: Option<u32>,
    pub bytes: u64,
    pub duration: Option<f64>,
    pub loudness_db: Option<f32>,
}

/// What the player asks of the downloads (D23). Songs are kept per device,
/// whoever downloaded them.
pub trait LocalAudio: Send + Sync {
    /// The file of a downloaded song, checked on disk.
    fn lookup(&self, video_id: &str) -> Option<LocalFile>;
    /// Whether a song is downloaded, without touching the disk.
    fn has(&self, video_id: &str) -> bool;
    /// The saved order of a kept collection, `account`'s copy first.
    fn collection(&self, account: &str, id: &ItemId) -> Option<Collection>;
}

/// How far a song is above YouTube's target loudness, in dB, from a
/// `/player` answer: `playerConfig.audioConfig.loudnessDb`. Some clients
/// (visionOS) leave that out and give the same figure as the song's own
/// loudness and the target (`trackAbsoluteLoudnessLkfs` −
/// `loudnessTargetLkfs`, −14 when not named), or only as
/// `perceptualLoudnessDb`, which is the song's loudness too. Without this
/// a song played unnormalised whenever such a client answered for it.
pub fn loudness_db(player: &serde_json::Value) -> Option<f32> {
    let cfg = &player["playerConfig"]["audioConfig"];
    let num = |k: &str| cfg[k].as_f64().filter(|v| v.is_finite());
    let target = num("loudnessTargetLkfs").unwrap_or(-14.0);
    num("loudnessDb").or_else(|| num("trackAbsoluteLoudnessLkfs").or_else(|| num("perceptualLoudnessDb")).map(|l| l - target)).map(|l| l as f32)
}

/// The service's loudness of a song (`loudnessDb`), for normalisation.
#[async_trait]
pub trait LoudnessSource: Send + Sync {
    async fn loudness(&self, id: &ItemId) -> Result<Option<f32>>;
}

/// Who is talking to YouTube: playback's resolves (playing, preloading)
/// and background requests (downloads). A background request is admitted
/// only while no playback resolve and no other background request is in
/// flight, checked and counted in one step, so pressing play is never
/// slowed by the download queue and song downloads and collection checks
/// take turns (D23). Playback is always admitted.
#[derive(Debug, Default)]
pub struct PlaybackGate {
    /// (playback in flight, background in flight)
    count: Mutex<(usize, usize)>,
    /// When the last background request was admitted.
    last: Mutex<Option<std::time::Instant>>,
}

impl PlaybackGate {
    pub fn enter(self: &Arc<Self>) -> GateGuard {
        self.count.lock().0 += 1;
        GateGuard(self.clone(), false)
    }

    /// A background request may start now; hold the guard while it runs.
    pub fn try_background(self: &Arc<Self>) -> Option<GateGuard> {
        let mut c = self.count.lock();
        if c.0 > 0 || c.1 > 0 {
            return None;
        }
        c.1 += 1;
        *self.last.lock() = Some(std::time::Instant::now());
        Some(GateGuard(self.clone(), true))
    }

    /// As `try_background`, and only once `gap` has passed since the last
    /// background request, whoever made it.
    pub fn try_background_after(self: &Arc<Self>, gap: std::time::Duration) -> Option<GateGuard> {
        if self.last.lock().is_some_and(|t| t.elapsed() < gap) {
            return None;
        }
        self.try_background()
    }

    /// A playback resolve is in flight.
    pub fn busy(&self) -> bool {
        self.count.lock().0 > 0
    }
}

/// Held while a resolve runs.
pub struct GateGuard(Arc<PlaybackGate>, bool);

impl Drop for GateGuard {
    fn drop(&mut self) {
        let mut c = self.0.count.lock();
        if self.1 {
            c.1 = c.1.saturating_sub(1);
        } else {
            c.0 = c.0.saturating_sub(1);
        }
    }
}

// ---------- play reporting (history) ----------

/// When to send progress for a play: at each `at` second of the play's wall
/// time, then every `every` seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct FlushSchedule {
    pub at: Vec<f64>,
    pub every: f64,
}

impl Default for FlushSchedule {
    fn default() -> Self {
        FlushSchedule { at: vec![10.0, 20.0, 30.0], every: 40.0 }
    }
}

impl FlushSchedule {
    /// The `n`th flush time (0-based) in seconds since the play started.
    pub fn due(&self, n: usize) -> f64 {
        match self.at.get(n) {
            Some(t) => *t,
            None => {
                let last = self.at.last().copied().unwrap_or(0.0);
                last + self.every.max(1.0) * (n + 1 - self.at.len()) as f64
            }
        }
    }
}

/// What a reported play tells the service. Times are seconds; `rt` is wall
/// time since the play started.
#[derive(Clone, Debug, PartialEq)]
pub enum Ping {
    /// The play started (this creates the history entry).
    Playback { cmt: f64, rt: f64 },
    /// Heard stretches since the last ping (`st[i]..et[i]`).
    Watchtime { st: Vec<f64>, et: Vec<f64>, cmt: f64, rt: f64, playing: bool, last: bool },
}

/// One reported play, bound to the account it started under.
#[async_trait]
pub trait PlayReport: Send + Sync {
    fn schedule(&self) -> FlushSchedule;
    /// Send a ping. Dropped (Ok) if the account changed since the play began.
    async fn send(&self, ping: &Ping, itag: Option<u32>) -> Result<()>;
}

/// Starts reports for plays that became audible (D18 in decisions.md).
#[async_trait]
pub trait PlayReporter: Send + Sync {
    /// `None` when this play can't be reported (signed out, no tracking).
    async fn open_report(&self, id: &ItemId) -> Result<Option<std::sync::Arc<dyn PlayReport>>>;
}

// ---------- stream resolution ----------

/// A cookie as it travels between the auth layer and the resolver. The value
/// is secret; `Debug` never prints it.
#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct CookieRecord {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    /// Unix seconds; `None` = session cookie.
    pub expires: Option<i64>,
}

impl std::fmt::Debug for CookieRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Cookie({} @ {}{} = <redacted>)", self.name, self.domain, self.path)
    }
}

/// Identity a resolve runs under, taken once when it starts (D2, D37).
#[derive(Clone, Debug, Default)]
pub struct ResolveAuth {
    pub cookies: Vec<CookieRecord>,
    pub auth_user: u32,
    pub page_id: Option<String>,
    /// The manager's user session id, for a brand channel's `_u` hash.
    pub user_session_id: Option<String>,
    /// The session's visitor, shared with the D18 `/player` call.
    pub visitor_data: Option<String>,
    /// Account, channel and session generation: resolved URLs are cached
    /// under it, and a result for another key is stale.
    pub key: String,
}

#[derive(Clone, Debug)]
pub struct ResolvedStream {
    pub video_id: String,
    /// Signed URL. Secret.
    pub url: Secret<String>,
    pub headers: Vec<(String, String)>,
    pub itag: u32,
    pub codec: String,
    pub mime: String,
    pub bitrate_kbps: Option<u32>,
    pub content_length: Option<u64>,
    pub duration: Option<f64>,
    pub loudness_db: Option<f32>,
    /// Unix seconds when the URL expires.
    pub expires_at: Option<i64>,
    /// false = deep ranges failed the probe: play sequentially (D4).
    pub range_safe: bool,
    pub authenticated: bool,
    /// The URL answers only from this moment (a preroll ad on TV clients,
    /// D37), and isn't probed yet: callers wait for it without holding the
    /// `PlaybackGate`, then call `StreamResolver::ready`.
    pub available_at: Option<std::time::Instant>,
}

impl ResolvedStream {
    /// Whole seconds until the URL answers, if it doesn't yet.
    pub fn wait_secs(&self) -> Option<u64> {
        let left = self.available_at?.saturating_duration_since(std::time::Instant::now());
        (!left.is_zero()).then(|| left.as_secs_f64().ceil() as u64)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum PlayFailureKind {
    Challenged,
    Unavailable,
    SessionExpired,
    Network,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error("{message}")]
pub struct PlayFailure {
    pub kind: PlayFailureKind,
    pub message: String,
}

impl PlayFailure {
    pub fn new(kind: PlayFailureKind, message: impl Into<String>) -> Self {
        PlayFailure { kind, message: crate::redact::redact(&message.into()) }
    }

    /// Classify a free-text failure from an extractor (D4).
    pub fn classify(msg: &str, authenticated: bool) -> Self {
        let m = msg.to_ascii_lowercase();
        let kind = if m.contains("sign in to confirm") || m.contains("not a bot") || m.contains("captcha") || m.contains("verify") || m.contains("429") {
            PlayFailureKind::Challenged
        } else if (m.contains("sign in") || m.contains("login required") || m.contains("cookies are no longer valid")) && authenticated {
            PlayFailureKind::SessionExpired
        } else if m.contains("unavailable")
            || m.contains("private video")
            || m.contains("not available")
            || m.contains("removed")
            || m.contains("blocked")
            || m.contains("copyright")
            || m.contains("premium")
            || m.contains("age")
            || m.contains("country")
            || m.contains("no audio formats")
            || m.contains("drm")
        {
            PlayFailureKind::Unavailable
        } else if m.contains("timed out") || m.contains("timeout") || m.contains("connection") || m.contains("network") || m.contains("resolve host") || m.contains("temporary failure")
            // The audio's own download (`encore-audio`).
            || m.contains("could not connect") || m.contains("download stalled") || m.contains("download interrupted") || m.contains("download ended early") || m.contains("short range")
        {
            PlayFailureKind::Network
        } else {
            PlayFailureKind::Unknown
        };
        PlayFailure::new(kind, msg)
    }
}

#[async_trait]
pub trait StreamResolver: Send + Sync {
    async fn resolve(&self, video_id: &str, auth: Option<&ResolveAuth>) -> std::result::Result<ResolvedStream, PlayFailure>;
    /// Drop any cached URL for this video (expired / refused).
    fn forget(&self, _video_id: &str) {}
    /// Wait for `s.available_at`, if set, and check the URL then (D4),
    /// resolving once more if it is refused. A no-op for a stream that is
    /// ready already.
    async fn ready(&self, s: ResolvedStream, _auth: Option<&ResolveAuth>) -> std::result::Result<ResolvedStream, PlayFailure> {
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_failures() {
        assert_eq!(PlayFailure::classify("Sign in to confirm you're not a bot", false).kind, PlayFailureKind::Challenged);
        assert_eq!(PlayFailure::classify("Video unavailable. This video is not available in your country", false).kind, PlayFailureKind::Unavailable);
        assert_eq!(PlayFailure::classify("Sign in to view this video. Login required", true).kind, PlayFailureKind::SessionExpired);
        assert_eq!(PlayFailure::classify("Connection timed out", false).kind, PlayFailureKind::Network);
        assert_eq!(PlayFailure::classify("something odd", false).kind, PlayFailureKind::Unknown);
        for why in ["could not connect to the media server", "media download stalled", "download interrupted: connection reset", "download ended early", "media server sent a short range"] {
            assert_eq!(PlayFailure::classify(&format!("could not read the audio: {why}"), false).kind, PlayFailureKind::Network, "{why}");
        }
    }

    #[test]
    fn flush_schedule_then_interval() {
        let s = FlushSchedule::default();
        let due: Vec<f64> = (0..5).map(|n| s.due(n)).collect();
        assert_eq!(due, vec![10.0, 20.0, 30.0, 70.0, 110.0]);
        let s = FlushSchedule { at: vec![], every: 30.0 };
        assert_eq!(s.due(0), 30.0);
        assert_eq!(s.due(1), 60.0);
    }

    #[test]
    fn the_gate_is_busy_while_a_guard_lives() {
        let g = Arc::new(PlaybackGate::default());
        assert!(!g.busy());
        let bg = g.try_background().expect("nothing playing yet");
        assert!(g.try_background().is_none(), "one background request at a time");
        let a = g.enter();
        assert!(g.try_background().is_none(), "playback first");
        let b = g.enter();
        drop(a);
        assert!(g.busy());
        drop(b);
        assert!(!g.busy());
        drop(bg);
        assert!(g.try_background().is_some());
    }

    #[test]
    fn cookie_debug_hides_value() {
        let c = CookieRecord { name: "SAPISID".into(), value: "CANARYxyz".into(), domain: ".youtube.com".into(), path: "/".into(), secure: true, http_only: false, expires: None };
        assert!(!format!("{c:?}").contains("CANARY"));
    }
}

#[cfg(test)]
mod loudness_tests {
    use super::loudness_db;
    use serde_json::json;

    #[test]
    fn every_client_gives_the_same_loudness() {
        let of = |cfg: serde_json::Value| loudness_db(&json!({ "playerConfig": { "audioConfig": cfg } }));
        // The same song, as the TV client and as visionOS answered for it.
        let tv = of(json!({ "enablePerFormatLoudness": true, "loudnessDb": 3.1400003, "perceptualLoudnessDb": -10.86 })).unwrap();
        let vision = of(json!({ "loudnessTargetLkfs": -14, "perceptualLoudnessDb": -10.86, "trackAbsoluteLoudnessLkfs": -10.86 })).unwrap();
        assert!((tv - 3.14).abs() < 0.001 && (vision - tv).abs() < 0.001);
        assert!((of(json!({ "perceptualLoudnessDb": -17.25 })).unwrap() + 3.25).abs() < 0.001);
        assert_eq!(of(json!({})), None);
        assert_eq!(loudness_db(&json!({ "playabilityStatus": { "status": "OK" } })), None);
    }
}
