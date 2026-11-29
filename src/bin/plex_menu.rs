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

const POLL_INTERVAL: Duration = Duration::from_millis(500);
const DEFAULT_SERVER_URL: &str = "http://127.0.0.1:32400";
const MENU_BAR_TITLE_MAX_WIDTH: f64 = 150.0;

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
    use curl::easy::{Easy, List};
    use serde_json::Value;
    use std::collections::HashMap;
    use std::time::Duration;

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

    fn plex_request(config: &PlexConfig, path: &str, method: &str) -> Result<Vec<u8>, String> {
        let url = format!("{}{}", config.server_url, path);
        let mut easy = Easy::new();
        easy.url(&url).map_err(|error| error.to_string())?;
        easy.custom_request(method)
            .map_err(|error| error.to_string())?;
        easy.follow_location(true)
            .map_err(|error| error.to_string())?;
        easy.timeout(Duration::from_secs(4))
            .map_err(|error| error.to_string())?;
        easy.useragent("Plex Menu/1.0")
            .map_err(|error| error.to_string())?;

        let mut headers = List::new();
        headers
            .append("Accept: application/json")
            .map_err(|error| error.to_string())?;
        headers
            .append("X-Plex-Client-Identifier: com.robinwragg.plex-menu")
            .map_err(|error| error.to_string())?;
        if let Some(token) = &config.token {
            headers
                .append(&format!("X-Plex-Token: {token}"))
                .map_err(|error| error.to_string())?;
        }
        easy.http_headers(headers)
            .map_err(|error| error.to_string())?;

        let mut response = Vec::new();
        {
            let mut transfer = easy.transfer();
            transfer
                .write_function(|data| {
                    response.extend_from_slice(data);
                    Ok(data.len())
                })
                .map_err(|error| error.to_string())?;
            transfer.perform().map_err(|error| error.to_string())?;
        }

        let status = easy.response_code().map_err(|error| error.to_string())?;
        if !(200..300).contains(&status) {
            return Err(format!("Plex returned HTTP {status}"));
        }

        Ok(response)
    }

    fn plex_get_json(path: &str) -> Result<Value, String> {
        let response = plex_request(&load_plex_config(), path, "GET")?;
        serde_json::from_slice(&response).map_err(|error| error.to_string())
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
            Value::Number(value) => value.as_f64().map(|rating| rating.round() as u8),
            Value::String(value) => value
                .trim()
                .parse::<f64>()
                .ok()
                .map(|rating| rating.round() as u8),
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

    pub fn playlist_contains_track(track_key: &str, playlist_key: &str) -> Result<bool, String> {
        let items = plex_get_json(&format!(
            "/playlists/{}/items",
            percent_encode(playlist_key)
        ))?;

        for playlist_track in metadata_array(&items) {
            let track_from_playlist = track_from_metadata(playlist_track);
            if track_key == track_from_playlist.rating_key {
                let item_id = string_field(playlist_track, "playlistItemID");
                if !item_id.is_empty() {
                    return Ok(true);
                }
            }
        }

        Ok(false)
    }

    fn toggle_playlist_membership(
        track: impl PlexTrackKey,
        playlist: impl PlexPlaylistKey,
    ) -> Result<bool, String> {
        let track_key = track.plex_track_key();
        let playlist_key = playlist.plex_playlist_key();

        let contains_track = playlist_contains_track(&track_key, &playlist_key)?;

        if contains_track {
            plex_request(
                &load_plex_config(),
                &format!(
                    "/playlists/{}/items/{}",
                    percent_encode(&playlist_key),
                    percent_encode(&track_key)
                ),
                "DELETE",
            )?;
            Ok(false)
        } else {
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
            )?;
            Ok(true)
        }
    }

    fn get_star_rating(track: impl PlexTrackKey) -> Result<Option<u8>, String> {
        let track_key = track.plex_track_key();
        let metadata = plex_get_json(&format!("/library/metadata/{}", percent_encode(&track_key)))?;

        Ok(metadata_array(&metadata)
            .first()
            .and_then(|item| match &item["userRating"] {
                Value::Number(value) => value
                    .as_f64()
                    .map(|rating| rating.round().clamp(0.0, 10.0) as u8),
                Value::String(value) => value
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .map(|rating| rating.round().clamp(0.0, 10.0) as u8),
                _ => None,
            }))
    }

    fn set_star_rating(track: impl PlexTrackKey, rating: u8) -> Result<(), String> {
        let config = load_plex_config();
        let track_key = track.plex_track_key();
        let rating = rating.min(10);
        plex_request(
            &config,
            &format!(
                "/:/rate?key={}&rating={}",
                percent_encode(&track_key),
                rating
            ),
            "PUT",
        )?;
        Ok(())
    }

    pub fn get_current_track() -> Result<Option<Track>, String> {
        let sessions = plex_get_json("/status/sessions")?;
        let sessions = metadata_array(&sessions);
        let sessions: Vec<&Value> = sessions
            .iter()
            .filter(|s| s["User"]["title"] == "robin.9727")
            .collect();

        if sessions.len() > 1 {
            return Err("Multiple sessions found for user".to_owned());
        }

        if sessions.is_empty() || sessions[0]["type"] != "track" {
            return Ok(None);
        }

        // println!(
        //     "Player state: {:?}",
        //     sessions[0]["Player"]["state"].as_str()
        // );

        let track = track_from_metadata(sessions[0]);
        Ok(Some(track))
    }

    pub fn get_playlists() -> Result<Vec<Playlist>, String> {
        let config = load_plex_config();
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
struct State {
    track: Option<Track>,
    playlists: Vec<(Playlist, bool)>,
}

fn get_new_state(prev_state: &State, force_full_fetch: bool) -> Result<State, String> {
    // Hold onto the previous state if no new track is playing
    let current_track = {
        let playing_track = api::get_current_track()?;
        if let Some(pt) = playing_track {
            Some(pt)
        } else if let Some(pst) = prev_state.track.clone() {
            Some(pst)
        } else {
            None
        }
    };

    let should_fetch_playlists = force_full_fetch || current_track != prev_state.track;

    let playlists = if let Some(track) = &current_track
        && should_fetch_playlists
    {
        // Playlists
        let mut playlist_map = Vec::new();
        let playlists = api::get_playlists()?;
        for p in playlists {
            let contains = api::playlist_contains_track(&track.rating_key, &p.rating_key)?;
            playlist_map.push((p, contains));
        }
        playlist_map
    } else {
        Vec::new()
    };

    Ok(State {
        track: current_track,
        playlists,
    })
}

fn build_menu(state: State) -> Result<Menu> {
    let menu = Menu::new();

    if let Some(track) = &state.track {
        menu.append_items(&[
            &MenuItem::with_id("track_title", &track.title, false, None),
            &MenuItem::with_id("track_artist", &track.artist, false, None),
            &MenuItem::with_id("track_album", &track.album, false, None),
            &PredefinedMenuItem::separator(),
        ])?;

        menu.append(&CheckMenuItem::with_id(
            "rating:1",
            "★ (ratings todo)",
            true,
            true, // checked
            None,
        ))?;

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
        menu.append_items(&[&MenuItem::with_id("no_info", "(no info)", true, None)])?;
    }

    menu.append(&MenuItem::with_id(QUIT_ITEM_ID, "Quit", true, None))?;
    Ok(menu)
}

#[tokio::main]
async fn main() {
    let mtm = MainThreadMarker::new().expect("Plex Menu must run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    tokio::spawn(async {
        let mut prev_state = State {
            track: None,
            playlists: Vec::new(),
        };
        loop {
            let start_time = std::time::Instant::now();
            let new_state = match get_new_state(&prev_state, false) {
                Ok(state) => state,
                Err(err) => {
                    eprintln!("Error getting new state: {}", err);
                    break;
                }
            };
            println!("Time taken to get new state: {:?}", start_time.elapsed());

            prev_state = new_state;
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    });

    let quit_item = MenuItem::with_id(QUIT_ITEM_ID, "Quit", true, None);
    let menu = build_menu(State {
        track: None,
        playlists: Vec::new(),
    })
    .unwrap();

    let app_ref = app.clone();
    let tray_menu = RefCell::new(Some(menu));
    let tray_icon = RefCell::new(None);
    let timer_block = RcBlock::new(move |_timer: NonNull<NSTimer>| {
        if tray_icon.borrow().is_none() {
            let menu = tray_menu.borrow_mut().take().unwrap();
            *tray_icon.borrow_mut() = Some(
                TrayIconBuilder::new()
                    .with_menu(Box::new(menu))
                    .with_title("Plex")
                    .with_tooltip("Plex Menu")
                    .build()
                    .unwrap(),
            );
        }

        while let Ok(event) = MenuEvent::receiver().try_recv() {
            match event {
                MenuEvent { id } if id.0.starts_with("rating:") => {
                    println!("Rating selected: {:?}", id);
                }
                MenuEvent { id } if id.0.starts_with("playlist") => {
                    println!("Playlist selected: {:?}", id);
                }
                MenuEvent { id } if id == quit_item.id() => {
                    app_ref.terminate(None);
                }
                MenuEvent { id } => {
                    println!("Unhandled MenuEvent: {:?}", id);
                    let menu = build_menu(State {
                        track: Some(Track {
                            rating_key: "key".to_string(),
                            title: "title".to_string(),
                            artist: "artist".to_string(),
                            album: "album".to_string(),
                            user_rating: Some(3),
                        }),
                        playlists: Vec::new(),
                    })
                    .unwrap();

                    if let Some(tray) = tray_icon.borrow().as_ref() {
                        tray.set_menu(Some(Box::new(menu)));
                    } else {
                        *tray_menu.borrow_mut() = Some(menu);
                    }
                }
            }
        }
    });

    let _timer =
        unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.1, true, &timer_block) };
    app.run();
}
