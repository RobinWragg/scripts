use serde_json::Value as JsonValue;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use unicode_normalization::UnicodeNormalization;

pub type BaseResult<T> = Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Debug, Default)]
pub struct AudioMetadata {
    pub artist: Option<String>,
    pub album: Option<String>,
    pub title: Option<String>,
}

pub fn remux_output_path(source_path: &Path) -> PathBuf {
    let mut output_path = source_path.to_path_buf();
    output_path.set_extension("mkv");
    output_path
}

pub fn probe_audio_metadata(source_path: &Path) -> BaseResult<AudioMetadata> {
    let output = Command::new("ffprobe")
        .arg("-v")
        .arg("error")
        .arg("-show_entries")
        .arg("format_tags=artist,album,title:stream_tags=artist,album,title")
        .arg("-of")
        .arg("json")
        .arg(source_path)
        .output()?;

    if !output.status.success() {
        return Ok(AudioMetadata::default());
    }

    let value: JsonValue = serde_json::from_slice(&output.stdout)?;
    let mut metadata = AudioMetadata::default();

    if let Some(format) = value.get("format") {
        if let Some(tags) = format.get("tags") {
            metadata.artist = json_tag(tags, "artist");
            metadata.album = json_tag(tags, "album");
            metadata.title = json_tag(tags, "title");
        }
    }

    if let Some(streams) = value.get("streams").and_then(JsonValue::as_array) {
        for stream in streams {
            let Some(tags) = stream.get("tags") else {
                continue;
            };
            if metadata.artist.is_none() {
                metadata.artist = json_tag(tags, "artist");
            }
            if metadata.album.is_none() {
                metadata.album = json_tag(tags, "album");
            }
            if metadata.title.is_none() {
                metadata.title = json_tag(tags, "title");
            }
        }
    }

    Ok(metadata)
}

pub fn probe_attached_artwork(source_path: &Path) -> BaseResult<bool> {
    let output = Command::new("ffprobe")
        .arg("-v")
        .arg("error")
        .arg("-select_streams")
        .arg("v")
        .arg("-show_entries")
        .arg("stream=index:stream_disposition=attached_pic")
        .arg("-of")
        .arg("json")
        .arg(source_path)
        .output()?;

    if !output.status.success() {
        return Ok(false);
    }

    let value: JsonValue = serde_json::from_slice(&output.stdout)?;
    let Some(streams) = value.get("streams").and_then(JsonValue::as_array) else {
        return Ok(false);
    };

    Ok(streams.iter().any(|stream| {
        stream
            .get("disposition")
            .and_then(|disposition| disposition.get("attached_pic"))
            .and_then(JsonValue::as_i64)
            == Some(1)
    }))
}

pub fn remux_audio_to_video(
    source_path: &Path,
    output_path: &Path,
    metadata: Option<&AudioMetadata>,
) -> BaseResult<()> {
    if source_path == output_path {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "source and output paths must be different",
        )
        .into());
    }

    let effective_metadata = match metadata {
        Some(metadata) => metadata.clone(),
        None => probe_audio_metadata(source_path).unwrap_or_default(),
    };
    let has_artwork = probe_attached_artwork(source_path).unwrap_or(false);
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg.arg("-y").arg("-v").arg("error");

    if has_artwork {
        ffmpeg
            .arg("-i")
            .arg(source_path)
            .arg("-map")
            .arg("0:a:0")
            .arg("-map")
            .arg("0:v:0")
            .arg("-map_metadata")
            .arg("0")
            .arg("-c")
            .arg("copy")
            .arg("-disposition:v:0")
            .arg("attached_pic");
    } else {
        ffmpeg
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("color=c=black:s=320x180:r=1")
            .arg("-i")
            .arg(source_path)
            .arg("-map")
            .arg("1:a:0")
            .arg("-map")
            .arg("0:v:0")
            .arg("-map_metadata")
            .arg("1")
            .arg("-c:a")
            .arg("copy")
            .arg("-c:v")
            .arg("mpeg4")
            .arg("-q:v")
            .arg("2")
            .arg("-shortest");
    }

    if let Some(artist) = effective_metadata.artist.as_ref() {
        ffmpeg.arg("-metadata").arg(format!("artist={artist}"));
    }
    if let Some(album) = effective_metadata.album.as_ref() {
        ffmpeg.arg("-metadata").arg(format!("album={album}"));
    }
    if let Some(title) = effective_metadata.title.as_ref() {
        ffmpeg.arg("-metadata").arg(format!("title={title}"));
    }

    let result = ffmpeg.arg(output_path).output();

    match result {
        Ok(result) if result.status.success() => Ok(()),
        Ok(result) => {
            let _ = fs::remove_file(output_path);
            let stderr = String::from_utf8_lossy(&result.stderr);
            Err(std::io::Error::new(
                std::io::ErrorKind::Other,
                format!("ffmpeg remux failed:\n{}", stderr.trim()),
            )
            .into())
        }
        Err(error) => {
            let _ = fs::remove_file(output_path);
            Err(error.into())
        }
    }
}

fn json_tag(tags: &JsonValue, name: &str) -> Option<String> {
    let object = tags.as_object()?;
    object
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .and_then(|(_, value)| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

pub fn get_all_files(root_path: &PathBuf) -> BaseResult<Vec<PathBuf>> {
    let paths = fs::read_dir(root_path)?;
    let mut file_paths = vec![];

    for dir_entry in paths {
        let path = dir_entry?.path();
        if path.is_dir() {
            file_paths.append(&mut get_all_files(&path)?);
        } else {
            file_paths.push(path);
        }
    }

    Ok(file_paths)
}

pub fn common_prefix(names: &[String]) -> String {
    if names.is_empty() {
        return String::new();
    }

    let normalized: Vec<Vec<char>> = names
        .iter()
        .map(|s| s.nfc().collect::<Vec<char>>())
        .collect();

    let mut prefix = vec![];
    let first = &normalized[0];

    'outer: for i in 0..first.len() {
        let ch = first[i];
        for name in &normalized[1..] {
            if i >= name.len() || name[i] != ch {
                break 'outer;
            }
        }
        prefix.push(ch);
    }

    prefix.into_iter().collect()
}

pub fn common_suffix(names: &[String]) -> String {
    if names.is_empty() {
        return String::new();
    }

    let normalized: Vec<Vec<char>> = names
        .iter()
        .map(|s| s.nfc().collect::<Vec<char>>())
        .collect();

    let mut suffix = vec![];
    let first = &normalized[0];
    let first_len = first.len();

    'outer: for i in 0..first_len {
        let ch = first[first_len - 1 - i];
        for name in &normalized[1..] {
            if i >= name.len() || name[name.len() - 1 - i] != ch {
                break 'outer;
            }
        }
        suffix.push(ch);
    }

    suffix.into_iter().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_remux_output_path_replaces_extension() {
        assert_eq!(
            remux_output_path(Path::new("/tmp/episode.mp3")),
            PathBuf::from("/tmp/episode.mkv")
        );
        assert_eq!(
            remux_output_path(Path::new("/tmp/episode")),
            PathBuf::from("/tmp/episode.mkv")
        );
    }

    #[test]
    fn test_common_prefix_ascii() {
        let names = vec![
            "hello_world".to_string(),
            "hello_there".to_string(),
            "hello_rustaceans".to_string(),
        ];
        assert_eq!(common_prefix(&names), "hello_");
    }

    #[test]
    fn test_common_suffix_ascii() {
        let names = vec![
            "my_file.txt".to_string(),
            "your_file.txt".to_string(),
            "our_file.txt".to_string(),
        ];
        let c = common_suffix(&names);
        assert_eq!(&c, "_file.txt");
    }

    #[test]
    fn test_common_prefix_japanese() {
        let names = vec![
            "東京駅_地図".to_string(),
            "東京駅_構内".to_string(),
            "東京駅_案内".to_string(),
        ];
        assert_eq!(common_prefix(&names), "東京駅_");
    }

    #[test]
    fn test_common_suffix_japanese() {
        let names = vec![
            "案内図日本語".to_string(),
            "説明書日本語".to_string(),
            "手順日本語".to_string(),
        ];
        assert_eq!(common_suffix(&names), "日本語");
    }

    #[test]
    fn test_common_prefix_unicode_normalization() {
        // が = か + ゙
        let composed = "ひらがな_が".to_string(); // precomposed
        let decomposed = "ひらがな_が".to_string(); // decomposed
        let names = vec![composed, decomposed];
        assert_eq!(common_prefix(&names), "ひらがな_が");
    }

    #[test]
    fn test_common_suffix_unicode_normalization() {
        let composed = "説明が".to_string();
        let decomposed = "内容が".to_string();
        let names = vec![composed, decomposed];
        let c = common_suffix(&names);
        assert_eq!(&c, "が");
    }

    #[test]
    fn test_empty_input() {
        let names: Vec<String> = vec![];
        assert_eq!(common_prefix(&names), "");
        assert_eq!(common_suffix(&names), "");
    }

    #[test]
    fn test_no_common_prefix() {
        let names = vec!["abc".to_string(), "xyz".to_string()];
        assert_eq!(common_prefix(&names), "");
    }

    #[test]
    fn test_no_common_suffix() {
        let names = vec!["abc".to_string(), "xyz".to_string()];
        assert_eq!(common_suffix(&names), "");
    }
}
