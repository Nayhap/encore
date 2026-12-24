//! Typed commands (D13). The UI never passes cookies, URLs to resolve or
//! raw InnerTube payloads; it passes ids and domain objects.

use std::sync::Arc;
use std::time::Duration;

use encore_core::error::{AppError, ErrorCode, Result};
use encore_core::model::*;
use encore_core::paging::{self, Pace};
use encore_core::queue::{QueueSource, Repeat};
use encore_core::service::{LocalAudio, More};
use encore_downloads::{DownloadManager, DownloadRemoved, DownloadsSnapshot, DownloadsStorage};
use encore_player::{PlayerSnapshot, QueueSnapshot};
use encore_resolver::EngineStatus;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use tauri_specta::Event;

use crate::core::Core;
use crate::events::*;
use crate::updates::{UpdateStatus, Updates};

type S<'a> = State<'a, Arc<Core>>;
type U<'a> = State<'a, Arc<Updates>>;

#[derive(Serialize, Deserialize, Clone, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Bootstrap {
    pub version: String,
    pub auth: AuthState,
    pub player: PlayerSnapshot,
    pub queue: QueueSnapshot,
    /// The built-in player engine (D37).
    pub engine: EngineStatus,
    /// Settings → Playback → "Send plays to YouTube history".
    pub report_history: bool,
    /// Settings → Playback → "Normalise volume" (D5).
    pub normalise: bool,
    /// Settings → Playback → "Send error reports" (D39).
    pub error_reports: ErrorReports,
    /// Something from startup the user should know (shown once).
    pub notice: Option<String>,
    /// Encore can reach YouTube (D23).
    pub online: bool,
    /// In-app updates (D24).
    pub update: UpdateStatus,
}

/// Error reports (D39).
#[derive(Serialize, Deserialize, Clone, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ErrorReports {
    /// This build can send them (it was built with a DSN); without, the
    /// setting is hidden and the offer never made.
    pub available: bool,
    pub on: bool,
    /// The user answered the one-time offer (or changed the setting).
    pub asked: bool,
}

#[derive(Serialize, Deserialize, Clone, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EntriesPage {
    pub entries: Vec<Entry>,
    /// The next page, if the list goes on.
    pub cursor: Option<String>,
    /// The service said the list ended here (D10): without it, a list with
    /// no cursor stopped early (stalled) and may be longer.
    pub complete: bool,
}

#[derive(Serialize, Deserialize, Clone, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CacheInfo {
    pub audio_bytes: f64,
    pub art_bytes: f64,
    pub lyrics_entries: u32,
}

fn strip_page(p: &mut Page) {
    p.cursor = None;
}

// ---------- app ----------

#[tauri::command]
#[specta::specta]
pub async fn bootstrap(app: AppHandle) -> Result<Bootstrap> {
    tracing::info!("command: bootstrap");
    use tauri::Manager;
    let Some(core) = app.try_state::<Arc<Core>>() else {
        let why = app.try_state::<crate::core::StartupFailure>().map(|f| f.0.clone()).unwrap_or_else(|| "Encore is still starting.".into());
        return Err(AppError::internal(why));
    };
    Ok(Bootstrap {
        version: env!("CARGO_PKG_VERSION").to_string(),
        auth: core.accounts.state(),
        player: core.player.snapshot(),
        queue: core.player.queue_snapshot(),
        engine: core.resolver.engine_status(),
        report_history: core.player.reporting(),
        normalise: core.player.normalise(),
        error_reports: ErrorReports {
            available: crate::reports::available(),
            on: crate::reports::consent(),
            asked: core.store.get::<bool>(crate::core::SETTINGS, crate::core::ERROR_REPORTS_ASKED).ok().flatten().unwrap_or(false),
        },
        notice: core.take_startup_notice(),
        online: core.connectivity.online(),
        update: app.state::<Arc<Updates>>().status(),
    })
}

#[tauri::command]
#[specta::specta]
pub async fn set_report_history(core: S<'_>, on: bool) -> Result<()> {
    core.player.set_reporting(on);
    core.store.put(crate::core::SETTINGS, crate::core::REPORT_HISTORY, &on, None)?;
    Ok(())
}

/// Turn loud songs down to YouTube's level, or play every song as it was
/// mastered (D5). Applies from the next song that loads.
#[tauri::command]
#[specta::specta]
pub async fn set_normalise(core: S<'_>, on: bool) -> Result<()> {
    core.player.set_normalise(on);
    core.store.put(crate::core::SETTINGS, crate::core::NORMALISE, &on, None)?;
    Ok(())
}

/// Send error reports, or stop (D39): from now on, without a restart. Also
/// the answer to the one-time offer, which isn't made again.
#[tauri::command]
#[specta::specta]
pub async fn set_error_reports(core: S<'_>, on: bool) -> Result<()> {
    core.store.put(crate::core::SETTINGS, crate::core::ERROR_REPORTS, &on, None)?;
    core.store.put(crate::core::SETTINGS, crate::core::ERROR_REPORTS_ASKED, &true, None)?;
    crate::reports::set_consent(on);
    tracing::info!(on, "error reports");
    Ok(())
}

/// The built-in player engine (D37), for Settings → Playback.
#[tauri::command]
#[specta::specta]
pub async fn player_engine(core: S<'_>) -> Result<EngineStatus> {
    Ok(core.resolver.engine_status())
}

/// Settings → Playback → Reset player cache: the player scripts and what
/// was solved from them, and the resolved URLs. Fetched again when needed.
#[tauri::command]
#[specta::specta]
pub async fn player_engine_reset(core: S<'_>) -> Result<EngineStatus> {
    core.resolver.reset_player_cache();
    Ok(core.resolver.engine_status())
}

#[tauri::command]
#[specta::specta]
pub async fn cache_info(core: S<'_>) -> Result<CacheInfo> {
    Ok(CacheInfo { audio_bytes: core.audio_cache.total_bytes() as f64, art_bytes: core.art.total_bytes() as f64, lyrics_entries: core.store.count("lyrics") as u32 })
}

#[tauri::command]
#[specta::specta]
pub async fn cache_clear(core: S<'_>, what: String) -> Result<()> {
    match what.as_str() {
        "audio" => core.audio_cache.clear(),
        "art" => core.art.clear(),
        "lyrics" => {
            core.store.purge_scope("lyrics")?;
        }
        _ => return Err(AppError::invalid("Unknown cache.")),
    }
    Ok(())
}

// ---------- browse ----------

#[tauri::command]
#[specta::specta]
pub async fn home(core: S<'_>) -> Result<Page> {
    tracing::info!("command: home");
    let svc = core.service();
    let ctx = svc.context();
    let p = core.cached("home", || async { svc.home(&ctx).await }, strip_page).await?;
    Ok(crate::features::taste::filter_page(&core, p))
}

#[tauri::command]
#[specta::specta]
pub async fn explore(core: S<'_>) -> Result<Page> {
    let svc = core.service();
    let ctx = svc.context();
    let p = core.cached("explore", || async { svc.explore(&ctx).await }, strip_page).await?;
    Ok(crate::features::taste::filter_page(&core, p))
}

#[tauri::command]
#[specta::specta]
pub async fn browse_page(core: S<'_>, browse_id: String, params: Option<String>) -> Result<Page> {
    let svc = core.service();
    let ctx = svc.context();
    let key = format!("page:{browse_id}:{}", params.as_deref().unwrap_or(""));
    let p = core.cached(&key, || async { svc.browse_page(&ctx, &browse_id, params.as_deref()).await }, strip_page).await?;
    Ok(crate::features::taste::filter_page(&core, p))
}

#[tauri::command]
#[specta::specta]
pub async fn more_shelves(core: S<'_>, cursor: String) -> Result<Page> {
    let svc = core.service();
    let p = core.net(svc.more_shelves(&svc.context(), &cursor).await)?;
    Ok(crate::features::taste::filter_page(&core, p))
}

#[tauri::command]
#[specta::specta]
pub async fn search(core: S<'_>, query: String, filter: Option<SearchFilter>) -> Result<SearchResults> {
    core.require_online("search")?;
    let svc = core.service();
    core.net(svc.search(&svc.context(), &query, filter).await)
}

#[tauri::command]
#[specta::specta]
pub async fn search_more(core: S<'_>, cursor: String) -> Result<SearchResults> {
    let svc = core.service();
    core.net(svc.search_more(&svc.context(), &cursor).await)
}

#[tauri::command]
#[specta::specta]
pub async fn suggestions(core: S<'_>, query: String) -> Result<Vec<String>> {
    if !core.connectivity.online() {
        return Ok(vec![]);
    }
    let svc = core.service();
    svc.suggestions(&svc.context(), &query).await
}

/// Offline, a kept collection shows its saved order, all of it (D23).
/// `params` comes with links that carry them (an artist's "All songs"),
/// and is followed as given.
#[tauri::command]
#[specta::specta]
pub async fn collection(core: S<'_>, id: ItemId, params: Option<String>) -> Result<Collection> {
    let svc = core.service();
    let ctx = svc.context();
    let key = match &params {
        None => format!("collection:{id}"),
        Some(p) => format!("collection:{id}:{p}"),
    };
    let kept = || core.downloads.as_ref().and_then(|d| d.collection(&ctx.account, &id));
    if !core.connectivity.online() {
        if let Some(c) = kept() {
            return Ok(c);
        }
    }
    match core.cached(&key, || async { svc.collection_at(&ctx, &id, params.as_deref()).await }, |c: &mut Collection| c.cursor = None).await {
        Err(e) if e.code == ErrorCode::Network => kept().ok_or(e),
        r => r,
    }
}

/// The next page of a collection on view, through the paced lane: it waits
/// for its turn after playback and other background requests (D10, D23).
#[tauri::command]
#[specta::specta]
pub async fn collection_more(core: S<'_>, cursor: String) -> Result<EntriesPage> {
    let svc = core.service();
    let ctx = svc.context();
    let same = || svc.context() == ctx;
    let r = paging::page(&*svc, &ctx, &cursor, &core.player.gate(), Pace::Interactive, &same).await.ok_or_else(AppError::stale)?;
    let (entries, more) = core.net(r)?;
    Ok(match more {
        More::Next(c) => EntriesPage { entries, cursor: Some(c), complete: false },
        More::Ended => EntriesPage { entries, cursor: None, complete: true },
        More::Stalled => EntriesPage { entries, cursor: None, complete: false },
    })
}

#[tauri::command]
#[specta::specta]
pub async fn artist(core: S<'_>, id: ItemId) -> Result<Artist> {
    let svc = core.service();
    let ctx = svc.context();
    let key = format!("artist:{id}");
    core.cached(&key, || async { svc.artist(&ctx, &id).await }, |_: &mut Artist| {}).await
}

#[tauri::command]
#[specta::specta]
pub async fn library(core: S<'_>, section: LibrarySection) -> Result<LibraryPage> {
    let svc = core.service();
    let ctx = svc.context();
    let key = format!("library:{section:?}");
    core.cached(&key, || async { svc.library(&ctx, section).await }, |p: &mut LibraryPage| p.cursor = None).await
}

#[tauri::command]
#[specta::specta]
pub async fn library_more(core: S<'_>, section: LibrarySection, cursor: String) -> Result<LibraryPage> {
    let svc = core.service();
    core.net(svc.library_more(&svc.context(), section, &cursor).await)
}

#[tauri::command]
#[specta::specta]
pub async fn lyrics(core: S<'_>, track: Track) -> Result<Option<Lyrics>> {
    Ok(core.lyrics.get(&track).await)
}

// ---------- playback ----------

#[tauri::command]
#[specta::specta]
pub async fn player_snapshot(core: S<'_>) -> Result<PlayerSnapshot> {
    Ok(core.player.snapshot())
}

#[tauri::command]
#[specta::specta]
pub async fn queue_snapshot(core: S<'_>) -> Result<QueueSnapshot> {
    Ok(core.player.queue_snapshot())
}

#[tauri::command]
#[specta::specta]
pub async fn play_tracks(core: S<'_>, tracks: Vec<Track>, start: u32, source: Option<QueueSource>, shuffle: bool) -> Result<()> {
    core.player.play_tracks(tracks, start as usize, source, shuffle)
}

#[tauri::command]
#[specta::specta]
pub async fn play_collection(core: S<'_>, id: ItemId, start: u32, shuffle: bool, params: Option<String>) -> Result<()> {
    core.player.play_collection(&id, params.as_deref(), start as usize, shuffle).await
}

#[tauri::command]
#[specta::specta]
pub async fn play_track(core: S<'_>, track: Track) -> Result<()> {
    core.player.play_track(track)
}

#[tauri::command]
#[specta::specta]
pub async fn start_radio(core: S<'_>, playlist_id: String, label: String) -> Result<()> {
    core.require_online("start a radio")?;
    let svc = core.service();
    let u = core.net(svc.up_next(&svc.context(), &RadioSeed::Playlist { playlist_id: playlist_id.clone() }, None).await)?;
    core.player.play_tracks(u.tracks, 0, Some(QueueSource { label, collection_id: None, radio_playlist: u.playlist_id.or(Some(playlist_id)) }), false)
}

#[tauri::command]
#[specta::specta]
pub async fn toggle(core: S<'_>) -> Result<()> {
    core.player.toggle();
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn next(core: S<'_>) -> Result<()> {
    core.player.next().await;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn prev(core: S<'_>) -> Result<()> {
    core.player.prev().await;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn seek(core: S<'_>, seconds: f64) -> Result<()> {
    core.player.seek(seconds);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn jump_to(core: S<'_>, uid: String) -> Result<()> {
    core.player.jump(&uid)
}

#[tauri::command]
#[specta::specta]
pub async fn play_next(core: S<'_>, tracks: Vec<Track>) -> Result<()> {
    core.player.play_next(tracks);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn add_to_queue(core: S<'_>, tracks: Vec<Track>) -> Result<()> {
    core.player.add_to_queue(tracks);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn queue_remove(core: S<'_>, uid: String) -> Result<()> {
    core.player.remove(&uid)
}

#[tauri::command]
#[specta::specta]
pub async fn queue_move(core: S<'_>, uid: String, before: Option<String>) -> Result<()> {
    core.player.move_entry(&uid, before.as_deref())
}

#[tauri::command]
#[specta::specta]
pub async fn clear_up_next(core: S<'_>) -> Result<()> {
    core.player.clear_up_next();
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn set_shuffle(core: S<'_>, on: bool) -> Result<()> {
    core.player.set_shuffle(on);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn set_repeat(core: S<'_>, mode: Repeat) -> Result<()> {
    core.player.set_repeat(mode);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn set_autoplay(core: S<'_>, on: bool) -> Result<()> {
    core.player.set_autoplay(on);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn set_volume(core: S<'_>, value: f64) -> Result<()> {
    core.player.set_volume(value);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn set_muted(core: S<'_>, muted: bool) -> Result<()> {
    core.player.set_muted(muted);
    Ok(())
}

// ---------- library writes ----------

#[tauri::command]
#[specta::specta]
pub async fn set_like(core: S<'_>, track_id: ItemId, liked: bool) -> Result<MutationOutcome> {
    core.require_online("change your likes")?;
    let svc = core.service();
    let r = svc.set_like(&svc.context(), &track_id, liked).await;
    core.wrote();
    let r = r?;
    if r == MutationOutcome::Done {
        core.player.update_track(track_id.as_str(), |t| t.liked = Some(liked));
        // Liked songs kept downloaded follow (D23).
        if let Some(d) = &core.downloads {
            d.collection_changed(&ItemId::ytm("VLLM"));
        }
    }
    Ok(r)
}

#[tauri::command]
#[specta::specta]
pub async fn set_saved(core: S<'_>, playlist_id: String, saved: bool) -> Result<MutationOutcome> {
    core.require_online("change your library")?;
    let svc = core.service();
    let r = svc.set_saved(&svc.context(), &playlist_id, saved).await;
    core.wrote();
    r
}

#[tauri::command]
#[specta::specta]
pub async fn set_subscribed(core: S<'_>, channel_id: String, subscribed: bool) -> Result<MutationOutcome> {
    core.require_online("change your subscriptions")?;
    let svc = core.service();
    let r = svc.set_subscribed(&svc.context(), &channel_id, subscribed).await;
    core.wrote();
    r
}

/// After a playlist write: drop the cached copies (the cache only serves on
/// network failure, but must never bring back a deleted playlist or an old
/// order) and tell every playlist surface to refresh.
fn playlists_changed(app: &AppHandle, core: &Core, playlist_id: Option<&str>, outcome: MutationOutcome) {
    if outcome == MutationOutcome::Rejected || outcome == MutationOutcome::Duplicate {
        return;
    }
    core.wrote();
    let scope = core.account_scope();
    let _ = core.store.delete(&scope, "library:Playlists");
    if let Some(p) = playlist_id {
        let bare = p.strip_prefix("VL").unwrap_or(p);
        for key in [format!("collection:ytm:VL{bare}"), format!("collection:ytm:{bare}")] {
            let _ = core.store.delete(&scope, &key);
        }
    }
    let _ = PlaylistsEvent { playlist_id: playlist_id.map(|p| format!("ytm:VL{}", p.strip_prefix("VL").unwrap_or(p))) }.emit(app);
    // A kept copy follows Encore's own changes (D23).
    if let (Some(d), Some(p)) = (&core.downloads, playlist_id) {
        d.collection_changed(&ItemId::ytm(&format!("VL{}", p.strip_prefix("VL").unwrap_or(p))));
    }
}

#[tauri::command]
#[specta::specta]
pub async fn playlist_add(app: AppHandle, core: S<'_>, playlist_id: String, track_ids: Vec<ItemId>, allow_duplicates: bool) -> Result<MutationOutcome> {
    core.require_online("add to a playlist")?;
    let svc = core.service();
    let r = svc.playlist_add(&svc.context(), &playlist_id, &track_ids, allow_duplicates).await?;
    playlists_changed(&app, &core, Some(&playlist_id), r);
    Ok(r)
}

#[tauri::command]
#[specta::specta]
pub async fn playlist_create(app: AppHandle, core: S<'_>, title: String, description: String, privacy: Privacy, track_ids: Vec<ItemId>) -> Result<PlaylistCreated> {
    core.require_online("create a playlist")?;
    let svc = core.service();
    let r = svc.playlist_create(&svc.context(), &title, &description, privacy, &track_ids).await?;
    playlists_changed(&app, &core, r.playlist_id.as_deref(), r.outcome);
    Ok(r)
}

#[tauri::command]
#[specta::specta]
pub async fn playlist_edit(app: AppHandle, core: S<'_>, playlist_id: String, edit: PlaylistEdit) -> Result<MutationOutcome> {
    core.require_online("change a playlist")?;
    let svc = core.service();
    let r = svc.playlist_edit(&svc.context(), &playlist_id, &edit).await?;
    playlists_changed(&app, &core, Some(&playlist_id), r);
    Ok(r)
}

#[tauri::command]
#[specta::specta]
pub async fn playlist_delete(app: AppHandle, core: S<'_>, playlist_id: String) -> Result<MutationOutcome> {
    core.require_online("delete a playlist")?;
    let svc = core.service();
    let r = svc.playlist_delete(&svc.context(), &playlist_id).await?;
    playlists_changed(&app, &core, Some(&playlist_id), r);
    Ok(r)
}

#[tauri::command]
#[specta::specta]
pub async fn playlist_move(app: AppHandle, core: S<'_>, playlist_id: String, set_video_id: String, before: Option<String>) -> Result<MutationOutcome> {
    core.require_online("reorder a playlist")?;
    let svc = core.service();
    let r = svc.playlist_move(&svc.context(), &playlist_id, &set_video_id, before.as_deref()).await?;
    playlists_changed(&app, &core, Some(&playlist_id), r);
    Ok(r)
}

// ---------- history ----------

/// Not cached: history changes with every play, and an old copy would offer
/// removal tokens that no longer work (D19).
#[tauri::command]
#[specta::specta]
pub async fn history(core: S<'_>) -> Result<HistoryPage> {
    let svc = core.service();
    core.net(svc.history(&svc.context()).await)
}

#[tauri::command]
#[specta::specta]
pub async fn history_more(core: S<'_>, cursor: String) -> Result<HistoryPage> {
    let svc = core.service();
    core.net(svc.history_more(&svc.context(), &cursor).await)
}

#[tauri::command]
#[specta::specta]
pub async fn history_remove(core: S<'_>, row_ids: Vec<String>) -> Result<MutationOutcome> {
    core.require_online("change your history")?;
    let svc = core.service();
    svc.history_remove(&svc.context(), &row_ids).await
}

// ---------- song / video ----------

#[tauri::command]
#[specta::specta]
pub async fn counterpart(core: S<'_>, track: Track) -> Result<Option<Counterpart>> {
    core.require_online("switch versions")?;
    let svc = core.service();
    core.net(svc.counterpart(&svc.context(), &track).await)
}

/// Switch a queue entry to its other version. The pair is looked up here,
/// not taken from the UI (D4).
#[tauri::command]
#[specta::specta]
pub async fn switch_version(core: S<'_>, uid: String) -> Result<()> {
    core.require_online("switch versions")?;
    let entry = core.player.queue_snapshot().entries.into_iter().find(|e| e.uid == uid).ok_or_else(|| AppError::new(encore_core::ErrorCode::Stale, "That song is no longer in the queue."))?;
    let svc = core.service();
    let pair = svc.counterpart(&svc.context(), &entry.track).await?.ok_or_else(|| AppError::not_found(no_version(&entry.track)))?;
    core.player.switch_version(&uid, &pair)
}

/// Play the other version of a track that is not playing, keeping the queue.
#[tauri::command]
#[specta::specta]
pub async fn play_version(core: S<'_>, track: Track) -> Result<()> {
    core.require_online("switch versions")?;
    let svc = core.service();
    let pair = svc.counterpart(&svc.context(), &track).await?.ok_or_else(|| AppError::not_found(no_version(&track)))?;
    let mut t = pair.track;
    t.counterpart = Some(track.id.clone());
    core.player.play_now(t)
}

fn no_version(t: &Track) -> &'static str {
    if t.kind == TrackKind::Video { "YouTube Music has no song version of this video." } else { "YouTube Music has no video version of this song." }
}

#[tauri::command]
#[specta::specta]
pub async fn playlist_remove(app: AppHandle, core: S<'_>, playlist_id: String, entries: Vec<Entry>) -> Result<MutationOutcome> {
    core.require_online("change a playlist")?;
    let svc = core.service();
    // The row's own ID, not the track's: an album row may list the video
    // while the track plays the song (D10).
    let pairs: Vec<(ItemId, String)> = entries.into_iter().filter_map(|e| Some((e.video_id, e.set_video_id?))).collect();
    if pairs.is_empty() {
        return Err(AppError::invalid("These songs cannot be removed from this playlist."));
    }
    let r = svc.playlist_remove(&svc.context(), &playlist_id, &pairs).await?;
    playlists_changed(&app, &core, Some(&playlist_id), r);
    Ok(r)
}

// ---------- downloads (D23) ----------

fn downloads(core: &Core) -> Result<&Arc<DownloadManager>> {
    core.downloads.as_ref().ok_or_else(|| AppError::new(ErrorCode::Unsupported, crate::core::DOWNLOADS_OFF))
}

/// Everything about downloads at once: counts, songs, kept collections.
#[tauri::command]
#[specta::specta]
pub async fn downloads_snapshot(core: S<'_>) -> Result<DownloadsSnapshot> {
    Ok(match &core.downloads {
        Some(d) => d.snapshot(),
        None => encore_downloads::unavailable_snapshot(crate::core::DOWNLOADS_OFF),
    })
}

/// Download songs. Returns how many are waiting now.
#[tauri::command]
#[specta::specta]
pub async fn download_tracks(core: S<'_>, tracks: Vec<Track>) -> Result<u32> {
    Ok(downloads(&core)?.add(tracks)? as u32)
}

/// Remove downloaded songs. Songs a kept collection needs stay.
#[tauri::command]
#[specta::specta]
pub async fn download_remove(core: S<'_>, track_ids: Vec<ItemId>) -> Result<DownloadRemoved> {
    downloads(&core)?.remove(&track_ids)
}

/// Keep a playlist, album or liked songs downloaded and up to date.
#[tauri::command]
#[specta::specta]
pub async fn download_keep(core: S<'_>, id: ItemId) -> Result<()> {
    let d = downloads(&core)?.clone();
    if !core.connectivity.online() {
        return Err(AppError::network("You're offline. Encore needs to read the list first, so try again when you're back online."));
    }
    let svc = core.service();
    // The account it is kept for is the one it was read as (D23).
    let ctx = svc.context();
    let c = core.net(svc.collection(&ctx, &id).await)?;
    let channel = match core.accounts.state() {
        AuthState::SignedIn { channel, .. } => Some(channel.name),
        _ => None,
    };
    d.keep(c, ctx, channel)
}

/// Stop keeping a collection downloaded. Its songs go, unless something else
/// keeps them.
#[tauri::command]
#[specta::specta]
pub async fn download_unkeep(core: S<'_>, id: ItemId, account: Option<String>) -> Result<DownloadRemoved> {
    downloads(&core)?.unkeep(&id, account.as_deref())
}

/// "Check for changes": one kept collection, or all of them.
#[tauri::command]
#[specta::specta]
pub async fn downloads_sync(core: S<'_>, id: Option<ItemId>) -> Result<()> {
    core.require_online("check for changes")?;
    downloads(&core)?.sync(id.as_ref());
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn downloads_pause(core: S<'_>, paused: bool) -> Result<()> {
    downloads(&core)?.pause(paused);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn download_pause_collection(core: S<'_>, id: ItemId, paused: bool, account: Option<String>) -> Result<()> {
    downloads(&core)?.pause_collection(&id, account.as_deref(), paused)
}

/// Try failed downloads again, and resume after a bot check or a full disk.
#[tauri::command]
#[specta::specta]
pub async fn downloads_retry(core: S<'_>) -> Result<()> {
    downloads(&core)?.retry();
    Ok(())
}

/// Delete every download from this computer, for every account.
#[tauri::command]
#[specta::specta]
pub async fn downloads_remove_all(core: S<'_>) -> Result<()> {
    downloads(&core)?.remove_all()
}

/// Settings → Downloads, measured on disk.
#[tauri::command]
#[specta::specta]
pub async fn downloads_storage(core: S<'_>) -> Result<DownloadsStorage> {
    let d = downloads(&core)?.clone();
    tokio::task::spawn_blocking(move || d.storage()).await.map_err(|_| AppError::internal("storage"))
}

/// Check the connection now (the system said the network changed, or the
/// user asked). Returns whether YouTube answered.
#[tauri::command]
#[specta::specta]
pub async fn connectivity_check(core: S<'_>) -> Result<bool> {
    Ok(core.connectivity.check_now().await)
}

// ---------- updates (D24) ----------

#[tauri::command]
#[specta::specta]
pub async fn update_status(updates: U<'_>) -> Result<UpdateStatus> {
    Ok(updates.status())
}

/// "Check for updates": asks GitHub now, shows a skipped version too, and
/// returns once it has answered.
#[tauri::command]
#[specta::specta]
pub async fn update_check(updates: U<'_>) -> Result<UpdateStatus> {
    Ok(updates.inner().check(true).await)
}

/// Download the update that was found (automatic updates off, or a retry).
#[tauri::command]
#[specta::specta]
pub async fn update_download(updates: U<'_>) -> Result<UpdateStatus> {
    updates.inner().download(true);
    Ok(updates.status())
}

/// "Restart to update": pauses, installs and starts the new version. Only
/// returns when the install failed.
#[tauri::command]
#[specta::specta]
pub async fn update_install(updates: U<'_>) -> Result<()> {
    updates.inner().restart_to_update().await
}

#[tauri::command]
#[specta::specta]
pub async fn update_skip(updates: U<'_>, version: String) -> Result<UpdateStatus> {
    updates.inner().skip(&version)
}

#[tauri::command]
#[specta::specta]
pub async fn update_unskip(updates: U<'_>) -> Result<UpdateStatus> {
    updates.inner().unskip()
}

/// Settings → Updates → "Install updates automatically".
#[tauri::command]
#[specta::specta]
pub async fn set_auto_update(updates: U<'_>, on: bool) -> Result<UpdateStatus> {
    updates.inner().set_auto(on)
}

// ---------- auth ----------

fn after_auth_change(app: &AppHandle, core: &Core) {
    let _ = AuthEvent(core.accounts.state()).emit(app);
}

#[tauri::command]
#[specta::specta]
pub async fn auth_state(core: S<'_>) -> Result<AuthState> {
    Ok(core.accounts.state())
}

#[tauri::command]
#[specta::specta]
pub async fn browser_profiles() -> Result<Vec<BrowserProfile>> {
    Ok(tokio::task::spawn_blocking(encore_auth::import::list_profiles).await.unwrap_or_default())
}

/// Run a system tool off the async runtime; whether it succeeded.
async fn run(program: &'static str, args: Vec<String>) -> bool {
    tokio::task::spawn_blocking(move || std::process::Command::new(program).args(args).status().is_ok_and(|s| s.success())).await.unwrap_or(false)
}

/// macOS remembers a "no" to reading another app's data and doesn't ask
/// again. Forget Encore's own answer, so the next read asks.
#[tauri::command]
#[specta::specta]
pub async fn ask_browser_access(app: AppHandle) -> Result<()> {
    if cfg!(target_os = "macos") {
        let id = app.config().identifier.clone();
        if !run("/usr/bin/tccutil", vec!["reset".into(), "SystemPolicyAppData".into(), id]).await {
            return Err(AppError::internal("macOS wouldn't ask again. Allow Encore under Full Disk Access instead."));
        }
    }
    Ok(())
}

/// System Settings, on the Full Disk Access list (Safari's cookies need it:
/// no app can ask for it in a prompt).
#[tauri::command]
#[specta::specta]
pub async fn open_full_disk_access() -> Result<()> {
    if cfg!(target_os = "macos") {
        let pane = "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";
        if !run("/usr/bin/open", vec![pane.into()]).await {
            return Err(AppError::internal("Couldn't open System Settings. Open Privacy & Security → Full Disk Access."));
        }
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn import_browser(app: AppHandle, core: S<'_>, profile_id: String) -> Result<AuthState> {
    core.player.stop();
    let st = core.accounts.import_browser(&profile_id, Duration::from_secs(120)).await?;
    after_auth_change(&app, &core);
    Ok(st)
}

#[tauri::command]
#[specta::specta]
pub async fn select_channel(app: AppHandle, core: S<'_>, key: String) -> Result<AuthState> {
    let st = core.accounts.select_channel(&key).await?;
    core.player.stop();
    core.switch_queue();
    after_auth_change(&app, &core);
    if let Some(d) = &core.downloads {
        d.account_changed();
    }
    Ok(st)
}

#[tauri::command]
#[specta::specta]
pub async fn reload_channels(core: S<'_>) -> Result<Vec<Channel>> {
    core.accounts.load_channels().await
}

/// Downloads stay: they belong to this computer, and the account's kept
/// collections wait until it signs in again (D23).
#[tauri::command]
#[specta::specta]
pub async fn sign_out(app: AppHandle, core: S<'_>) -> Result<()> {
    core.player.stop();
    let scope = core.account_scope();
    core.accounts.sign_out()?;
    // Once a write on its way has landed, nothing is saved under the scope
    // being purged, or under the next one, until switch_queue gives the
    // player the next account's queue.
    core.player.save_to(None);
    let _ = core.store.purge_scope(&scope);
    core.resolver_forget_all();
    core.switch_queue();
    after_auth_change(&app, &core);
    if let Some(d) = &core.downloads {
        d.account_changed();
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn begin_signin(app: AppHandle) -> Result<()> {
    crate::signin::open(&app)
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_signin(app: AppHandle) -> Result<()> {
    crate::signin::close(&app);
    Ok(())
}

impl Core {
    pub fn resolver_forget_all(&self) {
        self.resolver.clear_cache();
    }
}
