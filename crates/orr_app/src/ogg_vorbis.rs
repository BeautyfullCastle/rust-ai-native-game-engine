//! Ogg Vorbis files as sounds: [`clip_from_ogg`] and `App::sound_file`.
//!
//! Supported: one Vorbis stream in an Ogg file, one channel (played on both sides) or two channels,
//! 8000 to 192000 Hz, at most [`MAX_LONG_FRAMES`] frames (10 minutes at 48000 Hz). The whole file is
//! decoded once: the file is small, the sound in memory is as large as that of a WAV file (8 bytes per
//! frame). The clip has exactly the frames that the encoder was given (the padding that Vorbis adds at
//! the ends is cut off), so a loop has no gap. Opus, MP3, FLAC and files with several streams are refused.
//!
//! The decoder is `lewton` (MIT OR Apache-2.0) on `ogg` (BSD-3-Clause). It is meant for the files that
//! a game ships, not for files that strangers send: every page has a checksum, but a file that was built
//! to harm the decoder is not a case that is tested.

use std::fmt;
use std::io::Cursor;

use lewton::audio::{read_audio_packet_generic, PreviousWindowRight};
use lewton::header::{read_header_ident, read_header_setup};
use ogg::PacketReader;
use orr_audio::{Clip, MAX_LONG_FRAMES};

/// Why an Ogg Vorbis file was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OggError(pub String);

impl fmt::Display for OggError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for OggError {}

fn bad(message: impl Into<String>) -> OggError {
    OggError(message.into())
}

/// Whether the bytes start like an Ogg file (whatever is inside).
pub(crate) fn is_ogg(bytes: &[u8]) -> bool {
    bytes.starts_with(b"OggS")
}

/// Reads an Ogg Vorbis file into a [`Clip`] (see the module docs for what is supported).
pub fn clip_from_ogg(bytes: &[u8]) -> Result<Clip, OggError> {
    let (rate, frames) = decode(bytes)?;
    Clip::from_stereo_long(rate, frames).map_err(|e| bad(e.to_string()))
}

/// The sample rate and the stereo frames of the file.
fn decode(bytes: &[u8]) -> Result<(u32, Vec<[f32; 2]>), OggError> {
    if !is_ogg(bytes) {
        return Err(bad("not an Ogg file: the OggS header is missing"));
    }
    let mut packets = PacketReader::new(Cursor::new(bytes));
    let mut serial = None;
    let mut ended = false;
    // The next packet of the only stream, or `None` at the end of the file.
    let mut next = || {
        let packet = packets.read_packet().map_err(|e| bad(format!("the Ogg file is cut off or damaged: {e}")))?;
        let Some(packet) = packet else {
            return if ended { Ok(None) } else { Err(bad("the Ogg file is cut off: its last page is missing")) };
        };
        if ended || *serial.get_or_insert(packet.stream_serial()) != packet.stream_serial() {
            return Err(bad("the Ogg file has more than one stream: only a single Vorbis stream is supported"));
        }
        ended = packet.last_in_stream();
        Ok(Some(packet))
    };
    let missing = || bad("the Ogg file ends before its sound starts");

    let first = next()?.ok_or_else(missing)?;
    if !first.data.starts_with(b"\x01vorbis") {
        let found = if first.data.starts_with(b"OpusHead") { "Opus" } else { "something else" };
        return Err(bad(format!("the Ogg file holds {found}, not Vorbis: only Ogg Vorbis is supported")));
    }
    let ident = read_header_ident(&first.data).map_err(|e| bad(format!("bad Vorbis header: {e}")))?;
    let (rate, channels) = (ident.audio_sample_rate, ident.audio_channels);
    if !(1..=2).contains(&channels) {
        return Err(bad(format!("{channels} channels: only mono and stereo are supported")));
    }
    if !(8_000..=192_000).contains(&rate) {
        return Err(bad(format!("{rate} Hz: the sample rate must be 8000 to 192000 Hz")));
    }
    // The tags (title, artist, cover) are not read, so odd text in them does not matter.
    if !next()?.ok_or_else(missing)?.data.starts_with(b"\x03vorbis") {
        return Err(bad("the Vorbis comment header is missing"));
    }
    let setup = next()?.ok_or_else(missing)?;
    let setup = read_header_setup(&setup.data, channels, (ident.blocksize_0, ident.blocksize_1)).map_err(|e| bad(format!("bad Vorbis setup header: {e}")))?;

    let mut window = PreviousWindowRight::new();
    let mut frames: Vec<[f32; 2]> = Vec::new();
    // The position (the frame count that a page states) of `frames[0]`, known after the first page.
    let mut origin: Option<u64> = None;
    while let Some(packet) = next()? {
        let sound: Vec<Vec<f32>> = read_audio_packet_generic(&ident, &setup, &packet.data, &mut window).map_err(|e| bad(format!("bad Vorbis packet: {e}")))?;
        let (left, right) = (&sound[0], &sound[usize::from(channels) - 1]);
        // A lossy file of a full-scale sound can go a little over 1.
        frames.extend(left.iter().zip(right).map(|(&l, &r)| [l.clamp(-1.0, 1.0), r.clamp(-1.0, 1.0)]));
        if packet.last_in_page() {
            let (position, count) = (packet.absgp_page(), frames.len() as u64);
            if packet.last_in_stream() {
                // The last block is longer than the sound that is left: the last page says where it ends.
                let length = position.saturating_sub(origin.unwrap_or(0));
                frames.truncate(usize::try_from(length).unwrap_or(usize::MAX));
            } else if origin.is_none() {
                // A first page that states fewer frames than it holds: the sound starts later than the data.
                frames.drain(..count.saturating_sub(position) as usize);
                origin = Some(position.saturating_sub(count));
            }
        }
        // Stops a file that is far too long early; `Clip` checks the exact limit.
        if frames.len() > MAX_LONG_FRAMES + (1 << 16) {
            break;
        }
    }
    if frames.is_empty() {
        return Err(bad("the Ogg file has no sound data"));
    }
    Ok((rate, frames))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1.5 seconds at 44100 Hz: left 440 Hz at 0.5, right 660 Hz at 0.25 (`tests/assets/make_ogg.py`).
    const STEREO: &[u8] = include_bytes!("../tests/assets/tone_stereo.ogg");
    /// 0.1 seconds at 22050 Hz, mono, 440 Hz at 0.5. All its sound is on one page.
    const MONO: &[u8] = include_bytes!("../tests/assets/blip_mono.ogg");

    fn refused(bytes: &[u8]) -> String {
        match clip_from_ogg(bytes) {
            Err(error) => error.0,
            Ok(_) => panic!("the file was accepted"),
        }
    }

    /// Where each page of an Ogg file starts.
    fn pages(bytes: &[u8]) -> Vec<usize> {
        (0..bytes.len()).filter(|&at| bytes[at..].starts_with(b"OggS")).collect()
    }

    /// The checksum of an Ogg page (CRC-32, polynomial 0x04c11db7, not reflected), written into the page.
    fn seal(page: &mut [u8]) {
        page[22..26].fill(0);
        let crc = page.iter().fold(0u32, |crc, &byte| (0..8).fold(crc ^ (u32::from(byte) << 24), |c, _| if c >> 31 == 1 { (c << 1) ^ 0x04c1_1db7 } else { c << 1 }));
        page[22..26].copy_from_slice(&crc.to_le_bytes());
    }

    /// The largest distance of one side to `level * sin(2 pi hz t)`.
    fn distance(frames: &[[f32; 2]], side: usize, rate: u32, hz: f64, level: f64) -> f64 {
        let wave = |i: usize| level * (std::f64::consts::TAU * hz * i as f64 / f64::from(rate)).sin();
        frames.iter().enumerate().map(|(i, f)| (f64::from(f[side]) - wave(i)).abs()).fold(0.0, f64::max)
    }

    #[test]
    fn a_file_decodes_to_exactly_the_frames_that_were_encoded() {
        let (rate, frames) = decode(STEREO).unwrap();
        assert_eq!((rate, frames.len()), (44_100, 66_150), "no padding at the ends");
        // Any shift in time or swap of the sides would be far off the sines.
        let (left, right) = (distance(&frames, 0, rate, 440.0, 0.5), distance(&frames, 1, rate, 660.0, 0.25));
        assert!(left < 0.03 && right < 0.03, "left {left} right {right}");
        assert!(clip_from_ogg(STEREO).is_ok());
    }

    #[test]
    fn a_short_mono_file_plays_on_both_sides_and_keeps_its_length() {
        assert_eq!(pages(MONO).len(), 3, "headers on two pages, all the sound on one");
        let (rate, frames) = decode(MONO).unwrap();
        assert_eq!((rate, frames.len()), (22_050, 2_205));
        assert!(frames.iter().all(|[l, r]| l == r));
        let far = distance(&frames, 0, rate, 440.0, 0.5);
        assert!(far < 0.05, "{far}");
    }

    #[test]
    fn a_first_page_that_starts_later_drops_the_frames_before_it() {
        // Every page of the sound states 100 frames less: the first 100 frames are before the start.
        let mut bytes = STEREO.to_vec();
        let mut starts = pages(STEREO);
        starts.push(bytes.len());
        for pair in starts.windows(2) {
            let page = &mut bytes[pair[0]..pair[1]];
            let position = u64::from_le_bytes(page[6..14].try_into().unwrap());
            if position != 0 {
                page[6..14].copy_from_slice(&(position - 100).to_le_bytes());
                seal(page);
            }
        }
        let (whole, cut) = (decode(STEREO).unwrap().1, decode(&bytes).unwrap().1);
        assert!(pages(STEREO).len() > 3, "the sound has more than one page");
        assert_eq!(cut, whole[100..]);
    }

    #[test]
    fn a_damaged_or_cut_file_is_refused_with_a_reason() {
        assert!(refused(b"RIFF").contains("OggS"));
        assert!(refused(b"").contains("OggS"));
        // Cut anywhere, also exactly between two pages.
        for end in pages(STEREO).into_iter().skip(1).chain((4..STEREO.len()).step_by(97)) {
            let why = refused(&STEREO[..end]);
            assert!(why.contains("cut off"), "{end}: {why}");
        }
        // One flipped bit anywhere fails the checksum of its page or its header.
        for at in (0..MONO.len()).step_by(13) {
            let mut bytes = MONO.to_vec();
            bytes[at] ^= 4;
            assert!(clip_from_ogg(&bytes).is_err(), "byte {at}");
        }
    }

    #[test]
    fn other_contents_are_refused_with_a_reason() {
        // Two streams one after the other, the second with another serial number.
        let mut two = [MONO, STEREO].concat();
        let mut starts = pages(&two);
        starts.push(two.len());
        for pair in starts.windows(2).filter(|pair| pair[0] >= MONO.len()) {
            let page = &mut two[pair[0]..pair[1]];
            page[14..18].copy_from_slice(&7u32.to_le_bytes());
            seal(page);
        }
        assert!(refused(&two).contains("more than one stream"));
        // The first page alone, with another content of the same length.
        let first = |change: &dyn Fn(&mut [u8])| {
            let mut bytes = MONO.to_vec();
            let end = pages(MONO)[1];
            change(&mut bytes[28..end]); // 27 bytes of page header and one segment length
            seal(&mut bytes[..end]);
            refused(&bytes)
        };
        assert!(first(&|p| p[..8].copy_from_slice(b"OpusHead")).contains("Opus"));
        assert!(first(&|p| p[..8].copy_from_slice(b"\x7fFLAC\x01\x00\x00")).contains("only Ogg Vorbis"));
        assert!(first(&|p| p[11] = 6).contains("6 channels"));
        assert!(first(&|p| p[12..16].copy_from_slice(&4_000u32.to_le_bytes())).contains("4000 Hz"));
    }
}
