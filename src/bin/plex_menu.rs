use tao::event_loop::{ControlFlow, EventLoop};
use tao::platform::macos::EventLoopExtMacOS;
use tray_icon::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tray_icon::TrayIconBuilder;

use std::collections::HashMap;
use std::path::PathBuf;
#[cfg(target_os = "macos")]
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
use block2::RcBlock;
use tao::event::{Event, StartCause};
use tray_icon::menu::{ContextMenu, MenuEvent};

#[cfg(target_os = "macos")]
use objc2::runtime::AnyObject;
#[cfg(target_os = "macos")]
use objc2_app_kit::{
    NSFont, NSFontAttributeName, NSImage, NSMenu, NSMenuDidBeginTrackingNotification,
    NSMenuDidEndTrackingNotification, NSStringDrawing,
};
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
    rating_key: Option<String>,
    title: String,
    artist: String,
    album: String,
    user_rating: Option<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Playlist {
    name: String,
    rating_key: Option<String>,
}

trait PlexTrackKey {
    fn plex_track_key(&self) -> Option<String>;
    fn plex_track_title(&self) -> Option<String>;
}

impl PlexTrackKey for Track {
    fn plex_track_key(&self) -> Option<String> {
        self.rating_key.clone()
    }

    fn plex_track_title(&self) -> Option<String> {
        (!self.title.is_empty()).then_some(self.title.clone())
    }
}

impl PlexTrackKey for &Track {
    fn plex_track_key(&self) -> Option<String> {
        Track::plex_track_key(*self)
    }

    fn plex_track_title(&self) -> Option<String> {
        Track::plex_track_title(*self)
    }
}

impl PlexTrackKey for str {
    fn plex_track_key(&self) -> Option<String> {
        (!self.trim().is_empty()).then(|| self.trim().to_owned())
    }

    fn plex_track_title(&self) -> Option<String> {
        None
    }
}

impl PlexTrackKey for &str {
    fn plex_track_key(&self) -> Option<String> {
        str::plex_track_key(*self)
    }

    fn plex_track_title(&self) -> Option<String> {
        None
    }
}

impl PlexTrackKey for String {
    fn plex_track_key(&self) -> Option<String> {
        (!self.trim().is_empty()).then(|| self.trim().to_owned())
    }

    fn plex_track_title(&self) -> Option<String> {
        None
    }
}

impl PlexTrackKey for &String {
    fn plex_track_key(&self) -> Option<String> {
        String::plex_track_key(*self)
    }

    fn plex_track_title(&self) -> Option<String> {
        None
    }
}

trait PlexPlaylistKey {
    fn plex_playlist_key(&self) -> Option<String>;
    fn plex_playlist_name(&self) -> Option<String>;
}

impl PlexPlaylistKey for Playlist {
    fn plex_playlist_key(&self) -> Option<String> {
        self.rating_key.clone()
    }

    fn plex_playlist_name(&self) -> Option<String> {
        (!self.name.is_empty()).then_some(self.name.clone())
    }
}

impl PlexPlaylistKey for &Playlist {
    fn plex_playlist_key(&self) -> Option<String> {
        Playlist::plex_playlist_key(*self)
    }

    fn plex_playlist_name(&self) -> Option<String> {
        Playlist::plex_playlist_name(*self)
    }
}

impl PlexPlaylistKey for str {
    fn plex_playlist_key(&self) -> Option<String> {
        (!self.trim().is_empty()).then(|| self.trim().to_owned())
    }

    fn plex_playlist_name(&self) -> Option<String> {
        None
    }
}

impl PlexPlaylistKey for &str {
    fn plex_playlist_key(&self) -> Option<String> {
        str::plex_playlist_key(*self)
    }

    fn plex_playlist_name(&self) -> Option<String> {
        None
    }
}

impl PlexPlaylistKey for String {
    fn plex_playlist_key(&self) -> Option<String> {
        (!self.trim().is_empty()).then(|| self.trim().to_owned())
    }

    fn plex_playlist_name(&self) -> Option<String> {
        None
    }
}

impl PlexPlaylistKey for &String {
    fn plex_playlist_key(&self) -> Option<String> {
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
        find_env_path, parse_dotenv, Playlist, PlexConfig, PlexPlaylistKey, PlexTrackKey, Track,
        DEFAULT_SERVER_URL,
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

    fn plex_get_json(config: &PlexConfig, path: &str) -> Result<Value, String> {
        let response = plex_request(config, path, "GET")?;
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
            rating_key: (!rating_key.is_empty()).then_some(rating_key),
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

    fn track_matches(track: &Track, playlist_track: &Track) -> bool {
        if let (Some(track_key), Some(playlist_key)) = (
            track.rating_key.as_deref(),
            playlist_track.rating_key.as_deref(),
        ) {
            if track_key == playlist_key {
                return true;
            }
        }

        !track.title.is_empty()
            && normalized(&track.title) == normalized(&playlist_track.title)
            && (track.artist.is_empty()
                || playlist_track.artist.is_empty()
                || normalized(&track.artist) == normalized(&playlist_track.artist))
            && (track.album.is_empty()
                || playlist_track.album.is_empty()
                || normalized(&track.album) == normalized(&playlist_track.album))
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

    fn playlist_membership(
        config: &PlexConfig,
        track: &Track,
        playlist_key: &str,
    ) -> Result<(bool, Option<String>), String> {
        let items = plex_get_json(
            config,
            &format!("/playlists/{}/items", percent_encode(playlist_key)),
        )?;

        for playlist_track in metadata_array(&items) {
            let track_from_playlist = track_from_metadata(playlist_track);
            if track_matches(track, &track_from_playlist) {
                let item_id = string_field(playlist_track, "playlistItemID");
                let item_id = (!item_id.is_empty()).then_some(item_id).or_else(|| {
                    let id = string_field(playlist_track, "id");
                    (!id.is_empty()).then_some(id)
                });
                return Ok((true, item_id));
            }
        }

        Ok((false, None))
    }

    fn get_playlist_membership(
        track: impl PlexTrackKey,
        playlist: impl PlexPlaylistKey,
    ) -> Result<bool, String> {
        let config = load_plex_config();
        let track_key = track
            .plex_track_key()
            .ok_or_else(|| "Track has no Plex rating key".to_owned())?;
        let playlist_key = playlist
            .plex_playlist_key()
            .ok_or_else(|| "Playlist has no Plex rating key".to_owned())?;

        let track = Track {
            rating_key: Some(track_key),
            title: track.plex_track_title().unwrap_or_default(),
            ..Track::default()
        };
        let (included, _) = playlist_membership(&config, &track, &playlist_key)?;
        Ok(included)
    }

    fn toggle_playlist_membership(
        track: impl PlexTrackKey,
        playlist: impl PlexPlaylistKey,
    ) -> Result<bool, String> {
        let config = load_plex_config();
        let track_key = track
            .plex_track_key()
            .ok_or_else(|| "Track has no Plex rating key".to_owned())?;
        let playlist_key = playlist
            .plex_playlist_key()
            .ok_or_else(|| "Playlist has no Plex rating key".to_owned())?;

        let track = Track {
            rating_key: Some(track_key.clone()),
            title: track.plex_track_title().unwrap_or_default(),
            ..Track::default()
        };
        let (included, item_id) = playlist_membership(&config, &track, &playlist_key)?;

        if included {
            let item_id = item_id.ok_or_else(|| {
                "Plex returned the playlist item but not its playlist item ID".to_owned()
            })?;
            plex_request(
                &config,
                &format!(
                    "/playlists/{}/items/{}",
                    percent_encode(&playlist_key),
                    percent_encode(&item_id)
                ),
                "DELETE",
            )?;
            Ok(false)
        } else {
            let machine_identifier = plex_get_json(&config, "/identity")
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
                &config,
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
        let config = load_plex_config();
        let track_key = track
            .plex_track_key()
            .ok_or_else(|| "Track has no Plex rating key".to_owned())?;
        let metadata = plex_get_json(
            &config,
            &format!("/library/metadata/{}", percent_encode(&track_key)),
        )?;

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
        let track_key = track
            .plex_track_key()
            .ok_or_else(|| "Track has no Plex rating key".to_owned())?;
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

    fn get_current_track() -> Result<Option<Track>, String> {
        let config = load_plex_config();
        let sessions = plex_get_json(&config, "/status/sessions")?;

        for session in metadata_array(&sessions) {
            let media_type = session["type"].as_str();
            if media_type.is_some() && media_type != Some("track") {
                continue;
            }
            let playing = session["Player"]["state"].as_str() == Some("playing")
                || session["player"]["state"].as_str() == Some("playing");
            if playing {
                let track = track_from_metadata(session);
                if !track.title.is_empty() {
                    return Ok(Some(track));
                }
            }
        }

        Ok(None)
    }

    fn get_playlists() -> Result<Vec<Playlist>, String> {
        let config = load_plex_config();
        let playlists = plex_get_json(&config, "/playlists?playlistType=audio")?;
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
            result.push(Playlist {
                name,
                rating_key: (!rating_key.is_empty()).then_some(rating_key),
            });
        }

        Ok(result)
    }
}

const QUIT_ITEM_ID: &str = "quit";

fn main() {
    let mut event_loop = EventLoop::new();
    event_loop.set_dock_visibility(false);

    let song_item = MenuItem::with_id("song", "Song: none", false, None);
    let artist_item = MenuItem::with_id("artist", "Artist: none", false, None);
    let album_item = MenuItem::with_id("album", "Album: none", false, None);
    let status_item = MenuItem::with_id("status", "Status: Connecting", false, None);
    let unrated_item = CheckMenuItem::with_id("rating:unrated", "-", true, true, None);
    let one_star_item = CheckMenuItem::with_id("rating:one", "★", true, false, None);
    let three_star_item = CheckMenuItem::with_id("rating:three", "★★★", true, false, None);
    let five_star_item = CheckMenuItem::with_id("rating:five", "★★★★★", true, false, None);
    let playlists_item = MenuItem::with_id("playlists", "Playlists: none", false, None);
    let quit_item = MenuItem::with_id(QUIT_ITEM_ID, "Quit", true, None);

    let menu = Menu::new();
    menu.append_items(&[
        &song_item,
        &artist_item,
        &album_item,
        &status_item,
        &PredefinedMenuItem::separator(),
        &unrated_item,
        &one_star_item,
        &three_star_item,
        &five_star_item,
        &PredefinedMenuItem::separator(),
        &playlists_item,
        &PredefinedMenuItem::separator(),
        &quit_item,
    ])
    .expect("failed to build the Plex Menu menu");

    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_title(">Plex")
        .with_tooltip("Plex Menu")
        .build()
        .expect("failed to create the macOS menu bar item");

    event_loop.run(move |_event, _event_loop, control_flow| {
        while let Ok(menu_event) = MenuEvent::receiver().try_recv() {
            match menu_event.id().as_ref() {
                QUIT_ITEM_ID => {
                    *control_flow = ControlFlow::Exit;
                }
                rating_id if rating_id.starts_with("rating:") => {
                    unrated_item.set_checked(true);
                    one_star_item.set_checked(true);
                    three_star_item.set_checked(true);
                    five_star_item.set_checked(true);
                }
                playlist_id if playlist_id.starts_with("playlist-toggle:") => {}
                _ => {}
            }
        }
    });
}
