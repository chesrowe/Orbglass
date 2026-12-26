//! Plays a loot filter's sound file, so a player hears it before a drop
//! does.
//!
//! By Windows' own media player (`Windows.Media.Playback`), which reads mp3
//! and wav without a decoder of ours in the exe. The file is read here and
//! handed over as bytes: a path would have to be made a URL first, with
//! every space and accent in it spelled the way Windows wants.

use std::path::Path;

use anyhow::{Context, Result, ensure};
use windows::Media::Core::MediaSource;
use windows::Media::Playback::MediaPlayer;
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
use windows::core::HSTRING;

/// A drop's sound is a second or two; this is minutes of music, and more
/// than the window should read in one go.
const MAX_BYTES: u64 = 20 * 1024 * 1024;

/// The sound playing now. Another one, or dropping this, stops it.
#[derive(Default)]
pub struct Player(Option<MediaPlayer>);

impl Player {
    /// Plays the file at `volume` (0.0 to 1.0), instead of what was playing.
    pub fn play(&mut self, file: &Path, volume: f64) -> Result<()> {
        self.stop();
        let size = std::fs::metadata(file)
            .with_context(|| format!("reading {}", file.display()))?
            .len();
        ensure!(
            size <= MAX_BYTES,
            "the file is too large for a drop's sound"
        );
        let bytes = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
        let ending = file
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let kind = match ending.as_str() {
            "wav" => "audio/wav",
            "ogg" => "audio/ogg",
            _ => "audio/mpeg",
        };
        let stream = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::CreateDataWriter(&stream)?;
        writer.WriteBytes(&bytes)?;
        writer.StoreAsync()?.join()?;
        // Let go of, or the writer closes the stream with itself.
        writer.DetachStream()?;
        stream.Seek(0)?;
        let player = MediaPlayer::new()?;
        player.SetSource(&MediaSource::CreateFromStream(
            &stream,
            &HSTRING::from(kind),
        )?)?;
        player.SetVolume(volume.clamp(0.0, 1.0))?;
        player.Play()?;
        self.0 = Some(player);
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(player) = self.0.take() {
            // Closing is what frees it; one that can't be is gone already.
            let _ = player.Close();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}
