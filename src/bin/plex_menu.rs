use tray_icon::{
    TrayIconBuilder, TrayIconEvent,
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem},
};

use anyhow::Result;
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;
use std::path::PathBuf;
#[cfg(target_os = "macos")]
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::current;
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
use block2::RcBlock;
use tray_icon::menu::{ContextMenu, MenuEvent};

#[cfg(target_os = "macos")]
use objc2::MainThreadMarker;
#[cfg(target_os = "macos")]
use objc2::runtime::AnyObject;
#[cfg(target_os = "macos")]
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
#[cfg(target_os = "macos")]
use objc2_app_kit::{
    NSFont, NSFontAttributeName, NSImage, NSMenu, NSMenuDidBeginTrackingNotification,
    NSMenuDidEndTrackingNotification, NSStringDrawing,
};
#[cfg(target_os = "macos")]
use objc2_foundation::NSTimer;
#[cfg(target_os = "macos")]
use objc2_foundation::{
    NSAttributedStringKey, NSDictionary, NSInteger, NSNotification, NSNotificationCenter, NSSize,
    NSString,
};

const POLL_INTERVAL: Duration = Duration::from_millis(1000);
const DEFAULT_SERVER_URL: &str = "http://127.0.0.1:32400";
const MENU_BAR_TITLE_MAX_WIDTH: f64 = 150.0;

fn plex_rating_for_menu(menu_rating: u8) -> Option<i16> {
    match menu_rating {
        0 => Some(-1),
        1 => Some(2),
        3 => Some(6),
        5 => Some(10),
        _ => None,
    }
}

fn menu_rating_for_plex(plex_rating: Option<u8>) -> Option<u8> {
    match plex_rating {
        None | Some(0) => Some(0),
        Some(2) => Some(1),
        Some(6) => Some(3),
        Some(10) => Some(5),
        _ => None,
    }
}

#[cfg(test)]
mod rating_tests {
    use super::*;

    #[test]
    fn maps_menu_ratings_to_plex() {
        assert_eq!(plex_rating_for_menu(0), Some(-1));
        assert_eq!(plex_rating_for_menu(1), Some(2));
        assert_eq!(plex_rating_for_menu(3), Some(6));
        assert_eq!(plex_rating_for_menu(5), Some(10));
        assert_eq!(plex_rating_for_menu(2), None);
        assert_eq!(plex_rating_for_menu(4), None);
    }

    #[test]
    fn maps_plex_ratings_to_menu() {
        assert_eq!(menu_rating_for_plex(None), Some(0));
        assert_eq!(menu_rating_for_plex(Some(0)), Some(0));
        assert_eq!(menu_rating_for_plex(Some(2)), Some(1));
        assert_eq!(menu_rating_for_plex(Some(6)), Some(3));
        assert_eq!(menu_rating_for_plex(Some(10)), Some(5));
        assert_eq!(menu_rating_for_plex(Some(8)), None);
    }
}

#[derive(Clone, Default)]
struct PlexConfig {
    server_url: String,
    token: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Track {
    rating_key: String,
    title: String,
    artist: String,
    album: String,
    user_rating: Option<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Playlist {
    name: String,
    rating_key: String,
}

trait PlexTrackKey {
    fn plex_track_key(&self) -> String;
    fn plex_track_title(&self) -> Option<String>;
}

impl PlexTrackKey for Track {
    fn plex_track_key(&self) -> String {
        self.rating_key.clone()
    }

    fn plex_track_title(&self) -> Option<String> {
        (!self.title.is_empty()).then_some(self.title.clone())
    }
}

impl PlexTrackKey for &Track {
    fn plex_track_key(&self) -> String {
        Track::plex_track_key(*self)
    }

    fn plex_track_title(&self) -> Option<String> {
        Track::plex_track_title(*self)
    }
}

impl PlexTrackKey for str {
    fn plex_track_key(&self) -> String {
        self.trim().to_owned()
    }

    fn plex_track_title(&self) -> Option<String> {
        None
    }
}

impl PlexTrackKey for &str {
    fn plex_track_key(&self) -> String {
        str::plex_track_key(*self)
    }

    fn plex_track_title(&self) -> Option<String> {
        None
    }
}

impl PlexTrackKey for String {
    fn plex_track_key(&self) -> String {
        self.trim().to_owned()
    }

    fn plex_track_title(&self) -> Option<String> {
        None
    }
}

impl PlexTrackKey for &String {
    fn plex_track_key(&self) -> String {
        String::plex_track_key(*self)
    }

    fn plex_track_title(&self) -> Option<String> {
        None
    }
}

trait PlexPlaylistKey {
    fn plex_playlist_key(&self) -> String;
    fn plex_playlist_name(&self) -> Option<String>;
}

impl PlexPlaylistKey for Playlist {
    fn plex_playlist_key(&self) -> String {
        self.rating_key.clone()
    }

    fn plex_playlist_name(&self) -> Option<String> {
        (!self.name.is_empty()).then_some(self.name.clone())
    }
}

impl PlexPlaylistKey for &Playlist {
    fn plex_playlist_key(&self) -> String {
        Playlist::plex_playlist_key(*self)
    }

    fn plex_playlist_name(&self) -> Option<String> {
        Playlist::plex_playlist_name(*self)
    }
}

impl PlexPlaylistKey for str {
    fn plex_playlist_key(&self) -> String {
        self.trim().to_owned()
    }

    fn plex_playlist_name(&self) -> Option<String> {
        None
    }
}

impl PlexPlaylistKey for &str {
    fn plex_playlist_key(&self) -> String {
        str::plex_playlist_key(*self)
    }

    fn plex_playlist_name(&self) -> Option<String> {
        None
    }
}

impl PlexPlaylistKey for String {
    fn plex_playlist_key(&self) -> String {
        self.trim().to_owned()
    }

    fn plex_playlist_name(&self) -> Option<String> {
        None
    }
}

impl PlexPlaylistKey for &String {
    fn plex_playlist_key(&self) -> String {
        String::plex_playlist_key(*self)
    }

    fn plex_playlist_name(&self) -> Option<String> {
        None
    }
}

// TODO: use dotenvy or whatever?
fn parse_dotenv(contents: &str) -> HashMap<String, String> {
    let mut values = HashMap::new();

    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }

        let value = value.trim();
        let value = if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            &value[1..value.len() - 1]
        } else {
            value
        };
        values.insert(key.to_owned(), value.to_owned());
    }

    values
}

// TODO: use dotenvy or whatever?
fn find_env_path() -> Option<PathBuf> {
    let manifest_env = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".env");
    if manifest_env.is_file() {
        return Some(manifest_env);
    }

    if let Ok(cwd) = std::env::current_dir() {
        let cwd_env = cwd.join(".env");
        if cwd_env.is_file() {
            return Some(cwd_env);
        }

        let mut directory = cwd.as_path();
        while let Some(parent) = directory.parent() {
            let candidate = parent.join(".env");
            if candidate.is_file() {
                return Some(candidate);
            }
            directory = parent;
        }
    }

    if let Ok(executable) = std::env::current_exe() {
        let mut directory = executable.parent();
        while let Some(current) = directory {
            let candidate = current.join(".env");
            if candidate.is_file() {
                return Some(candidate);
            }
            directory = current.parent();
        }
    }

    None
}

mod api {
    use super::{
        DEFAULT_SERVER_URL, Playlist, PlexConfig, PlexPlaylistKey, PlexTrackKey, Track,
        find_env_path, parse_dotenv,
    };
    use anyhow::Context;
    use curl::easy::{Easy, List};
    use indexmap::IndexMap;
    use serde_json::Value;
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;

    type PlaylistTrackCache = IndexMap<(String, String), bool>;

    static PLAYLIST_TRACK_CACHE: OnceLock<Mutex<PlaylistTrackCache>> = OnceLock::new();

    fn playlist_track_cache() -> &'static Mutex<PlaylistTrackCache> {
        PLAYLIST_TRACK_CACHE.get_or_init(|| Mutex::new(PlaylistTrackCache::new()))
    }

    fn load_plex_config() -> PlexConfig {
        let mut config = PlexConfig {
            server_url: DEFAULT_SERVER_URL.to_owned(),
            token: None,
        };

        let mut dotenv = HashMap::new();
        if let Some(path) = find_env_path() {
            if let Ok(contents) = std::fs::read_to_string(&path) {
                dotenv = parse_dotenv(&contents);
            }
        }

        let dotenv_server_url = dotenv
            .get("PLEX_SERVER_URL")
            .or_else(|| dotenv.get("PLEX_URL"))
            .or_else(|| dotenv.get("PLEX_SERVER"));
        if let Some(server_url) = dotenv_server_url {
            let server_url = server_url.trim().trim_end_matches('/');
            if !server_url.is_empty() {
                config.server_url = server_url.to_owned();
            }
        }
        let dotenv_token = dotenv
            .get("PLEX_TOKEN")
            .or_else(|| dotenv.get("PLEX_API_TOKEN"));
        if let Some(token) = dotenv_token {
            let token = token.trim();
            if !token.is_empty() {
                config.token = Some(token.to_owned());
            }
        }

        if let Ok(server_url) = std::env::var("PLEX_SERVER_URL")
            .or_else(|_| std::env::var("PLEX_URL"))
            .or_else(|_| std::env::var("PLEX_SERVER"))
        {
            let server_url = server_url.trim().trim_end_matches('/');
            if !server_url.is_empty() {
                config.server_url = server_url.to_owned();
            }
        }
        if let Ok(token) = std::env::var("PLEX_TOKEN").or_else(|_| std::env::var("PLEX_API_TOKEN"))
        {
            let token = token.trim();
            if !token.is_empty() {
                config.token = Some(token.to_owned());
            }
        }

        config
    }

    fn plex_request(config: &PlexConfig, path: &str, method: &str) -> anyhow::Result<Vec<u8>> {
        let url = format!("{}{}", config.server_url, path);
        let mut easy = Easy::new();
        easy.url(&url)?;
        easy.custom_request(method)
            .context("Failed to set custom request")?;
        easy.follow_location(true)
            .context("Failed to set follow location")?;
        easy.timeout(Duration::from_secs(4))
            .context("Failed to set timeout")?;
        easy.useragent("Plex Menu/1.0")
            .context("Failed to set user agent")?;

        let mut headers = List::new();
        headers
            .append("Accept: application/json")
            .context("Failed to append Accept header")?;
        headers
            .append("X-Plex-Client-Identifier: com.robinwragg.plex-menu")
            .context("Failed to append X-Plex-Client-Identifier header")?;
        if let Some(token) = &config.token {
            headers
                .append(&format!("X-Plex-Token: {token}"))
                .context("Failed to append X-Plex-Token header")?;
        }
        easy.http_headers(headers)
            .context("Failed to set HTTP headers")?;

        let mut response = Vec::new();
        {
            let mut transfer = easy.transfer();
            transfer
                .write_function(|data| {
                    response.extend_from_slice(data);
                    Ok(data.len())
                })
                .context("Failed to write to transfer")?;
            transfer
                .perform()
                .context("Failed to perform HTTP transfer")?;
        }

        let status = easy
            .response_code()
            .context("Failed to get response code")?;
        if !(200..300).contains(&status) {
            return Err(anyhow::anyhow!("Plex returned HTTP {status} on {url}"));
        }

        Ok(response)
    }

    fn plex_get_json(path: &str) -> anyhow::Result<Value> {
        let response = plex_request(&load_plex_config(), path, "GET")
            .map_err(|error| anyhow::anyhow!(error))?;
        Ok(serde_json::from_slice(&response)?)
    }

    fn metadata_array(value: &Value) -> &[Value] {
        value["MediaContainer"]["Metadata"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    fn string_field(value: &Value, name: &str) -> String {
        match &value[name] {
            Value::String(value) => value.trim().to_owned(),
            Value::Number(value) => value.to_string(),
            _ => String::new(),
        }
    }

    fn track_from_metadata(value: &Value) -> Track {
        let rating_key = string_field(value, "ratingKey");
        let user_rating = match &value["userRating"] {
            Value::Number(value) => value
                .as_f64()
                .map(|rating| rating.round().clamp(0.0, 10.0) as u8)
                .filter(|rating| *rating > 0),
            Value::String(value) => value
                .trim()
                .parse::<f64>()
                .ok()
                .map(|rating| rating.round().clamp(0.0, 10.0) as u8)
                .filter(|rating| *rating > 0),
            _ => None,
        };

        Track {
            rating_key,
            title: string_field(value, "title"),
            artist: string_field(value, "grandparentTitle"),
            album: string_field(value, "parentTitle"),
            user_rating,
        }
    }

    fn normalized(value: &str) -> String {
        value
            .trim()
            .to_lowercase()
            .chars()
            .filter(|character| !character.is_whitespace())
            .collect()
    }

    fn is_smart_playlist(value: &Value) -> bool {
        match &value["smart"] {
            Value::Bool(value) => *value,
            Value::Number(value) => value.as_i64() != Some(0),
            Value::String(value) => {
                let value = value.trim().to_lowercase();
                matches!(value.as_str(), "1" | "true" | "yes")
            }
            _ => false,
        }
    }

    fn percent_encode(value: &str) -> String {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let mut encoded = String::new();
        for byte in value.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                encoded.push(byte as char);
            } else {
                encoded.push('%');
                encoded.push(HEX[(byte >> 4) as usize] as char);
                encoded.push(HEX[(byte & 0x0f) as usize] as char);
            }
        }
        encoded
    }

    pub fn playlist_contains_track_cached(
        track_key: &str,
        playlist_key: &str,
    ) -> anyhow::Result<bool> {
        let track_key = track_key.trim();
        let playlist_key = playlist_key.trim();
        let cache_key = (track_key.to_owned(), playlist_key.to_owned());

        {
            let cache = playlist_track_cache()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let cached = cache.get(&cache_key).copied();
            if let Some(contains_track) = cached {
                return Ok(contains_track);
            }
        }

        println!(
            "Cache miss for track '{}' in playlist '{}'",
            track_key, playlist_key
        );
        let contains_track = playlist_contains_track(track_key, playlist_key)?;

        let mut cache = playlist_track_cache()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.insert(cache_key, contains_track);

        Ok(contains_track)
    }

    pub fn delete_oldest_playlist_cache_entry() {
        let mut cache = playlist_track_cache()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if !cache.is_empty() {
            cache.shift_remove_index(0);
        }
    }

    pub fn delete_entire_playlist_cache() {
        let mut cache = playlist_track_cache()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        cache.clear();
    }

    fn playlist_item_id(track_key: &str, playlist_key: &str) -> anyhow::Result<Option<String>> {
        let items = plex_get_json(&format!(
            "/playlists/{}/items",
            percent_encode(playlist_key)
        ))?;

        for playlist_track in metadata_array(&items) {
            let track_from_playlist = track_from_metadata(playlist_track);
            if track_key == track_from_playlist.rating_key {
                let item_id = string_field(playlist_track, "playlistItemID");
                if !item_id.is_empty() {
                    return Ok(Some(item_id));
                }
            }
        }

        Ok(None)
    }

    fn playlist_contains_track(track_key: &str, playlist_key: &str) -> anyhow::Result<bool> {
        Ok(playlist_item_id(track_key, playlist_key)?.is_some())
    }

    pub fn toggle_playlist_membership(
        track: impl PlexTrackKey,
        playlist: impl PlexPlaylistKey,
    ) -> anyhow::Result<bool> {
        let track_key = track.plex_track_key();
        let playlist_key = playlist.plex_playlist_key();

        let playlist_item_id =
            playlist_item_id(&track_key, &playlist_key).context("Failed to find playlist item")?;

        if let Some(playlist_item_id) = playlist_item_id {
            println!(
                "Removing track {} (playlist item {}) from playlist {}",
                track_key, playlist_item_id, playlist_key
            );
            plex_request(
                &load_plex_config(),
                &format!(
                    "/playlists/{}/items/{}",
                    percent_encode(&playlist_key),
                    percent_encode(&playlist_item_id)
                ),
                "DELETE",
            )
            .context("Failed when calling plex_request to delete playlist item")?;
            Ok(false)
        } else {
            println!("Adding track {} to playlist {}", track_key, playlist_key);
            let machine_identifier = plex_get_json("/identity")
                .ok()
                .and_then(|identity| {
                    identity["MediaContainer"]["machineIdentifier"]
                        .as_str()
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| "local".to_owned());
            let uri = format!(
                "server://{}/com.plexapp.plugins.library/library/metadata/{}",
                machine_identifier, track_key
            );
            plex_request(
                &load_plex_config(),
                &format!(
                    "/playlists/{}/items?uri={}",
                    percent_encode(&playlist_key),
                    percent_encode(&uri)
                ),
                "PUT",
            )
            .context("Failed when calling plex_request to add playlist item")?;
            Ok(true)
        }
    }

    pub fn get_star_rating(track: impl PlexTrackKey) -> anyhow::Result<Option<u8>> {
        let track_key = track.plex_track_key();
        let metadata = plex_get_json(&format!("/library/metadata/{}", percent_encode(&track_key)))?;

        Ok(metadata_array(&metadata)
            .first()
            .and_then(|item| match &item["userRating"] {
                Value::Number(value) => value
                    .as_f64()
                    .map(|rating| rating.round().clamp(0.0, 10.0) as u8)
                    .filter(|rating| *rating > 0),
                Value::String(value) => value
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .map(|rating| rating.round().clamp(0.0, 10.0) as u8)
                    .filter(|rating| *rating > 0),
                _ => None,
            }))
    }

    pub fn set_star_rating(track: impl PlexTrackKey, rating: i16) -> anyhow::Result<()> {
        if rating < -1 || rating > 10 {
            anyhow::bail!("Plex ratings must be -1 or between 0 and 10");
        }

        let config = load_plex_config();
        let track_key = track.plex_track_key();
        plex_request(
            &config,
            &format!(
                "/:/rate?key={}&identifier=com.plexapp.plugins.library&rating={}",
                percent_encode(&track_key),
                rating
            ),
            "PUT",
        )?;
        Ok(())
    }

    pub fn get_current_track() -> anyhow::Result<Option<Track>> {
        let sessions = plex_get_json("/status/sessions")?;
        let sessions = metadata_array(&sessions);
        let sessions: Vec<&Value> = sessions
            .iter()
            .filter(|s| s["Player"]["title"] == "bmo.local")
            .collect();

        if sessions.len() > 1 {
            return Err(anyhow::anyhow!(
                "Multiple sessions found for user: {:?}",
                sessions
            ));
        }

        if sessions.is_empty() || sessions[0]["type"] != "track" {
            return Ok(None);
        }

        let track = track_from_metadata(sessions[0]);
        Ok(Some(track))
    }

    pub fn get_playlists() -> anyhow::Result<Vec<Playlist>> {
        let playlists = plex_get_json("/playlists?playlistType=audio")?;

        let mut result = Vec::new();
        for playlist in metadata_array(&playlists) {
            if is_smart_playlist(playlist) {
                continue;
            }
            let name = string_field(playlist, "title");
            if name.is_empty() {
                continue;
            }
            let rating_key = string_field(playlist, "ratingKey");
            result.push(Playlist { name, rating_key });
        }

        Ok(result)
    }
}

const QUIT_ITEM_ID: &str = "quit";

// TODO: makes more sense if the option is around the whole state instead of the track.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct State {
    track: Track,
    playlists: Vec<(Playlist, bool)>,
}

fn get_new_state() -> anyhow::Result<Option<State>> {
    let mut playing_track = if let Some(track) = api::get_current_track()? {
        track
    } else {
        return Ok(None);
    };
    playing_track.user_rating = api::get_star_rating(&playing_track)?;

    // Playlists
    let mut playlists_state = Vec::new();
    let playlists = api::get_playlists()?;
    for p in playlists {
        let contains =
            api::playlist_contains_track_cached(&playing_track.rating_key, &p.rating_key)?;
        playlists_state.push((p, contains));
    }

    api::delete_oldest_playlist_cache_entry();

    Ok(Some(State {
        track: playing_track,
        playlists: playlists_state,
    }))
}

fn build_menu(state: Option<State>) -> Result<Menu> {
    let menu = Menu::new();

    if let Some(state) = state {
        let selected_rating = menu_rating_for_plex(state.track.user_rating);
        menu.append_items(&[
            &MenuItem::with_id("track_artist", &state.track.artist, false, None),
            &MenuItem::with_id("track_album", &state.track.album, false, None),
            &PredefinedMenuItem::separator(),
        ])?;

        menu.append_items(&[
            &CheckMenuItem::with_id("rating:0", "-", true, selected_rating == Some(0), None),
            &CheckMenuItem::with_id("rating:1", "★", true, selected_rating == Some(1), None),
            &CheckMenuItem::with_id("rating:3", "★★★", true, selected_rating == Some(3), None),
            &CheckMenuItem::with_id("rating:5", "★★★★★", true, selected_rating == Some(5), None),
        ])?;

        menu.append(&PredefinedMenuItem::separator())?;

        let mut playlists = state.playlists.clone();
        playlists.sort_by_key(|p| p.0.name.clone());
        for playlist in playlists {
            menu.append(&CheckMenuItem::with_id(
                &format!("playlist:{}", playlist.0.rating_key),
                &playlist.0.name,
                true,
                playlist.1, // checked
                None,
            ))?;
        }
    } else {
        menu.append_items(&[&MenuItem::with_id("no_info", "No info", false, None)])?;
    };

    menu.append_items(&[
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id(QUIT_ITEM_ID, "Quit", true, None),
    ])?;

    Ok(menu)
}

#[tokio::main]
async fn main() {
    let mtm = MainThreadMarker::new().expect("Plex Menu must run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let ui_state_master = Arc::new(Mutex::new(None::<State>));
    let ui_state_for_menu = Arc::clone(&ui_state_master);
    let ui_state_for_tokio = Arc::clone(&ui_state_master);
    tokio::spawn(async move {
        let mut prev_state = None;
        loop {
            tokio::time::sleep(POLL_INTERVAL).await;

            let start_time = std::time::Instant::now();
            let new_state = match get_new_state() {
                Ok(state) => state,
                Err(err) => {
                    eprintln!("Error getting new state: {}", err);
                    continue;
                }
            };

            println!(
                "Time taken to get new state: {}ms",
                start_time.elapsed().as_millis()
            );

            if new_state != prev_state {
                *ui_state_for_tokio.lock().unwrap() = new_state.clone();
            }
            prev_state = new_state;
        }
    });

    let menu = build_menu(None).unwrap();

    let app_ref = app.clone();
    let tray_menu = RefCell::new(Some(menu));
    let tray_icon = RefCell::new(Some(
        TrayIconBuilder::new()
            .with_menu(Box::new(tray_menu.borrow_mut().take().unwrap()))
            .with_title("Plex")
            .with_tooltip("Plex Menu")
            .build()
            .unwrap(),
    ));

    let timer_block = RcBlock::new(move |_timer: NonNull<NSTimer>| {
        // update UI
        if let Some(state) = ui_state_for_menu.lock().unwrap().clone() {
            let track_title = state.track.title.clone();

            tray_icon
                .borrow()
                .as_ref()
                .unwrap()
                .set_title(Some(track_title));

            let menu = build_menu(Some(state)).unwrap();
            tray_icon
                .borrow()
                .as_ref()
                .unwrap()
                .set_menu(Some(Box::new(menu)));
        }

        while let Ok(event) = MenuEvent::receiver().try_recv() {
            match event {
                MenuEvent { id } if id.0.starts_with("rating:") => {
                    let state = ui_state_for_menu.lock().unwrap().clone().unwrap();
                    let menu_rating = id.0["rating:".len()..].parse::<u8>();
                    let menu_rating = match menu_rating {
                        Ok(rating) => rating,
                        Err(error) => {
                            eprintln!("Invalid rating menu item {:?}: {}", id, error);
                            continue;
                        }
                    };
                    let Some(plex_rating) = plex_rating_for_menu(menu_rating) else {
                        eprintln!("Unsupported rating menu item: {:?}", id);
                        continue;
                    };
                    println!("Setting {} rating for {}", menu_rating, state.track.title);
                    if let Err(error) = api::set_star_rating(&state.track, plex_rating) {
                        panic!("{:?}", error);
                    }
                }
                MenuEvent { id } if id.0.starts_with("playlist:") => {
                    let state = ui_state_for_menu.lock().unwrap().clone().unwrap();
                    let playlist_key = &id.0["playlist:".len()..];
                    assert!(
                        state
                            .playlists
                            .into_iter()
                            .find(|p| p.0.rating_key == playlist_key)
                            .is_some()
                    );
                    println!(
                        "Toggling {} in playlist {}",
                        state.track.title, playlist_key
                    );
                    if let Err(e) = api::toggle_playlist_membership(
                        state.track.rating_key.clone(),
                        &id.0["playlist:".len()..],
                    ) {
                        panic!("{:?}", e);
                    }
                    api::delete_entire_playlist_cache();
                }
                MenuEvent { id } if id == "quit" => {
                    app_ref.terminate(None);
                }
                MenuEvent { id } => {
                    println!("Unhandled MenuEvent: {:?}", id);
                }
            }
        }
    });

    let _timer =
        unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.5, true, &timer_block) };
    app.run();
}
