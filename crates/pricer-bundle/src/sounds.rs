//! The loot filter's own alert sounds (`PlayAlertSound 1` to `16`), read out
//! of the game so that the app can play one before the player picks it.
//!
//! They aren't in the bundles: the game keeps its sounds in FMOD's banks,
//! loose files beside them. A bank ends in an "FSB5" block: a header, a
//! small header per sound, their names, then their data. The sounds are
//! Vorbis, but not as an ogg file has it: FMOD leaves out Vorbis' three
//! headers, and of the one that can't be worked out (the "setup", 3 to 4 KB
//! of code books) keeps only its CRC-32. The setups are those libvorbis
//! writes, one for each quality and rate, so the ones this bank needs are
//! kept in `data/vorbis/`, found by that number.
//!
//! The layout is as python-fsb5 reads it (MIT, Simon Pinfold; HearthSim).
//! FMOD's own library could play the bank, but it is closed and licensed.

use std::path::Path;

use lewton::audio::{PreviousWindowRight, read_audio_packet_generic};
use lewton::header::{IdentHeader, read_header_ident, read_header_setup};
use lewton::samples::InterleavedSamples;

use crate::Error;

/// The bank with the filter's sounds, in the game's folder.
const BANK: &str = "FMOD/Desktop/Four_ItemFilter.bank";
/// Larger than the bank by far (2 MB at 1.0): something else, if larger.
const MAX_BANK: u64 = 64 * 1024 * 1024;
/// FMOD's word for Vorbis in the block's header.
const VORBIS: u32 = 15;
/// The kinds of a sound's extra records we read.
const FREQUENCY: u32 = 2;
const CHANNELS: u32 = 1;
const SETUP: u32 = 11;

/// A Vorbis setup, by its CRC-32, with the two block sizes that go with it
/// (as powers of two).
struct Setup {
    crc: u32,
    blocks: (u8, u8),
    packet: &'static [u8],
}

const SETUPS: &[Setup] = &[
    // Stereo at 44,100 Hz: all sixteen alert sounds, as of 1.0.1.
    Setup {
        crc: 2_767_611_644,
        blocks: (8, 11),
        packet: include_bytes!("../../../data/vorbis/2767611644.bin"),
    },
];

/// The game's alert sound `n` (1 to 16) as a WAV file's bytes.
pub fn alert(game_dir: &Path, n: u8) -> Result<Vec<u8>, Error> {
    let path = BANK
        .split('/')
        .fold(game_dir.to_path_buf(), |p, part| p.join(part));
    let io = |source| Error::Io {
        path: path.clone(),
        source,
    };
    let size = std::fs::metadata(&path).map_err(io)?.len();
    if size > MAX_BANK {
        return Err(Error::Format(format!("{BANK} is {size} bytes")));
    }
    let bank = std::fs::read(&path).map_err(io)?;
    wav(&bank, &format!("AlertSound_{n:02}"))
}

/// The sound `name` of a bank, as a WAV file's bytes.
fn wav(bank: &[u8], name: &str) -> Result<Vec<u8>, Error> {
    let sound = find(bank, name)?;
    let samples = decode(&sound)?;
    let channels = u32::from(sound.channels);
    let bytes = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend(b"RIFF");
    out.extend((36 + bytes).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes()); // plain samples
    out.extend((channels as u16).to_le_bytes());
    out.extend(sound.rate.to_le_bytes());
    out.extend((sound.rate * channels * 2).to_le_bytes());
    out.extend((channels as u16 * 2).to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(bytes.to_le_bytes());
    for s in samples {
        out.extend(s.to_le_bytes());
    }
    Ok(out)
}

/// One sound of a bank.
struct Sound<'a> {
    rate: u32,
    channels: u8,
    /// How long it is, in samples of each channel.
    length: usize,
    /// Which Vorbis setup it was packed with.
    setup: u32,
    data: &'a [u8],
}

/// Reads little-endian numbers on from a place, refusing to run off the end:
/// a patch may change the file under us.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let part = self
            .at
            .checked_add(n)
            .and_then(|end| self.bytes.get(self.at..end))
            .ok_or_else(|| Error::Format("a sound bank ends early".into()))?;
        self.at += n;
        Ok(part)
    }

    fn u32(&mut self) -> Result<u32, Error> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64, Error> {
        Ok(u64::from(self.u32()?) | u64::from(self.u32()?) << 32)
    }
}

/// Finds a sound by its name.
fn find<'a>(bank: &'a [u8], name: &str) -> Result<Sound<'a>, Error> {
    let start = bank
        .windows(4)
        .position(|w| w == b"FSB5")
        .ok_or_else(|| Error::Format("no sounds in the sound bank".into()))?;
    let mut r = Reader {
        bytes: &bank[start..],
        at: 4,
    };
    let version = r.u32()?;
    let count = r.u32()? as usize;
    let headers_size = r.u32()? as usize;
    let names_size = r.u32()? as usize;
    let data_size = r.u32()? as usize;
    let format = r.u32()?;
    if format != VORBIS {
        return Err(Error::Format(format!(
            "the sound bank's sounds are of kind {format}, not Vorbis"
        )));
    }
    // What's left of the header: flags and hashes, one number longer in
    // the older version.
    r.take(if version == 0 { 36 } else { 32 })?;
    let headers = r.at;
    let names = headers + headers_size;
    let data = names + names_size;

    // The names come after the sounds' headers, but say which to stop at.
    let mut wanted = None;
    for i in 0..count {
        let mut n = Reader {
            bytes: r.bytes,
            at: names + i * 4,
        };
        let at = names + n.u32()? as usize;
        let rest = r.bytes.get(at..data).unwrap_or_default();
        if rest.split(|b| *b == 0).next() == Some(name.as_bytes()) {
            wanted = Some(i);
            break;
        }
    }
    let wanted = wanted.ok_or_else(|| Error::NotFound(name.to_owned()))?;

    let mut found: Option<(Sound, usize)> = None;
    let mut end = data_size;
    for i in 0..count {
        let bits = r.u64()?;
        let mut more = bits & 1 == 1;
        let mut rate = match bits >> 1 & 0xf {
            1 => 8000,
            2 => 11000,
            3 => 11025,
            4 => 16000,
            5 => 22050,
            6 => 24000,
            7 => 32000,
            9 => 48000,
            _ => 44100,
        };
        // Two bits for one, two, six or eight channels; then where its data
        // starts, in steps of 32 bytes.
        let mut channels = [1, 2, 6, 8][(bits >> 5 & 3) as usize];
        let offset = (bits >> 7 & 0x7ff_ffff) as usize * 32;
        let length = (bits >> 34) as usize;
        let mut setup = 0;
        while more {
            let bits = r.u32()?;
            more = bits & 1 == 1;
            let mut part = Reader {
                bytes: r.take((bits >> 1 & 0xff_ffff) as usize)?,
                at: 0,
            };
            match bits >> 25 {
                CHANNELS => channels = part.take(1)?[0],
                FREQUENCY => rate = part.u32()?,
                SETUP => setup = part.u32()?,
                _ => {}
            }
        }
        if i == wanted {
            let sound = Sound {
                rate,
                channels,
                length,
                setup,
                data: &[],
            };
            found = Some((sound, offset));
        } else if found.is_some() {
            // It ends where the next one starts.
            end = offset;
            break;
        }
    }
    let (mut sound, offset) = found.ok_or_else(|| Error::NotFound(name.to_owned()))?;
    sound.data = r
        .bytes
        .get(data + offset..data + end)
        .ok_or_else(|| Error::Format("a sound bank ends early".into()))?;
    Ok(sound)
}

/// The sound's samples, the channels' in turn.
fn decode(sound: &Sound) -> Result<Vec<i16>, Error> {
    let setup = SETUPS.iter().find(|s| s.crc == sound.setup);
    let setup = setup.ok_or_else(|| {
        Error::Format(format!(
            "a sound packed in a way we don't know ({})",
            sound.setup
        ))
    })?;
    let bad = |what: &str| Error::Format(format!("a sound's {what} doesn't read"));
    let ident = ident(sound, setup).ok_or_else(|| bad("header"))?;
    let books = read_header_setup(
        setup.packet,
        sound.channels,
        (ident.blocksize_0, ident.blocksize_1),
    )
    .map_err(|_| bad("setup"))?;
    let mut window = PreviousWindowRight::new();
    let mut out: Vec<i16> = Vec::new();
    // As long as the header says, and no more: a wrong one can't have us
    // take memory without end, as every step reads some of the data.
    let whole = sound.length.saturating_mul(usize::from(sound.channels));
    let mut data = sound.data;
    // Each packet has its length ahead of it; a length of 0 ends them.
    while let [a, b, rest @ ..] = data {
        let size = usize::from(u16::from_le_bytes([*a, *b]));
        if size == 0 || size > rest.len() || out.len() >= whole {
            break;
        }
        let (packet, rest) = rest.split_at(size);
        data = rest;
        let part: InterleavedSamples<i16> =
            read_audio_packet_generic(&ident, &books, packet, &mut window)
                .map_err(|_| bad("data"))?;
        out.extend(part.samples);
    }
    out.truncate(whole);
    Ok(out)
}

/// Vorbis' first header, which FMOD leaves out: the version, the channels
/// and rate, three bit rates (unknown) and the block sizes.
fn ident(sound: &Sound, setup: &Setup) -> Option<IdentHeader> {
    let mut packet = b"\x01vorbis\0\0\0\0".to_vec();
    packet.push(sound.channels);
    packet.extend(sound.rate.to_le_bytes());
    packet.extend([0; 12]);
    packet.push(setup.blocks.0 | setup.blocks.1 << 4);
    packet.push(1);
    read_header_ident(&packet).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TONE: &[u8] = include_bytes!("../../../fixtures/sounds/tone.bank");

    #[test]
    fn a_sound_is_found_by_name_and_unpacked() {
        let wav = wav(TONE, "AlertSound_03").unwrap();
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(wav[22..24], [2, 0], "stereo");
        assert_eq!(wav[24..28], 44_100u32.to_le_bytes());
        assert_eq!(wav.len(), 44 + 8820 * 4);
        // The tones that went in: 441 Hz at half loudness on the left, 882
        // at a quarter on the right (their edges aside, where packing
        // rounds them off).
        let sample = |i: usize, side: usize| {
            let at = 44 + i * 4 + side * 2;
            f64::from(i16::from_le_bytes([wav[at], wav[at + 1]])) / 32768.0
        };
        for i in 1000..7000 {
            let turn = i as f64 / 100.0 * std::f64::consts::TAU;
            assert!((sample(i, 0) - 0.5 * turn.sin()).abs() < 0.02, "{i}");
            let right = 0.25 * (turn * 2.0).sin();
            assert!((sample(i, 1) - right).abs() < 0.02, "{i}");
        }
    }

    #[test]
    fn what_doesnt_read_is_an_error() {
        assert!(matches!(
            wav(TONE, "AlertSound_16"),
            Err(Error::NotFound(_))
        ));
        assert!(wav(b"nothing here", "AlertSound_03").is_err());
        // Cut short anywhere, or with a number changed: an error or a
        // shorter sound, never a panic.
        for end in (0..TONE.len()).step_by(7) {
            let _ = wav(&TONE[..end], "AlertSound_03");
        }
        for at in 16..400 {
            let mut bank = TONE.to_vec();
            bank[at] ^= 0xff;
            let _ = wav(&bank, "AlertSound_03");
        }
    }

    /// The setups are the ones they are kept as: the number is a CRC-32.
    #[test]
    fn the_setups_are_whole() {
        for s in SETUPS {
            let mut crc = u32::MAX;
            for b in s.packet {
                crc ^= u32::from(*b);
                for _ in 0..8 {
                    crc = if crc & 1 == 1 {
                        crc >> 1 ^ 0xedb8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            assert_eq!(!crc, s.crc);
        }
    }
}
