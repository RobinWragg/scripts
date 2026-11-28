use anyhow::{bail, Result};
use clap::Parser;
use scripts::{remux_audio_to_video, remux_output_path};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "audio2video")]
#[command(about = "Remux an audio file into an MKV video file")]
struct Args {
    /// Path to the audio file
    audio_file: PathBuf,
}

fn main() -> Result<()> {
    let args = Args::parse();

    if !args.audio_file.exists() {
        bail!("Audio file does not exist: {}", args.audio_file.display());
    }
    if !args.audio_file.is_file() {
        bail!("Path is not a file: {}", args.audio_file.display());
    }

    let output_path = remux_output_path(&args.audio_file);
    if output_path == args.audio_file {
        bail!(
            "Cannot remux in place: output path is the source path ({})",
            output_path.display()
        );
    }

    remux_audio_to_video(&args.audio_file, &output_path, None)
        .map_err(|error| anyhow::anyhow!("Failed to remux audio file: {error}"))?;

    println!("Remuxed audio to {}", output_path.display());
    Ok(())
}
