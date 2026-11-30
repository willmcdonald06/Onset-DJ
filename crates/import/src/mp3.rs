// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where an MP3 starts.
//!
//! An MP3 can begin with a frame that holds no music (the Xing or Info header), and
//! encoders add about 25 ms of silence, whose exact length LAME (and FFmpeg) writes into
//! that header. Onset's decoder skips the header frame and trims the silence, so time
//! zero is the first sample of the original. Programs that do neither count from the
//! start of the file: their positions are later by [`lead_in`].
//!
//! Measured on a real Serato library: files with a LAME header were 51.4 ms later,
//! relative to files without one, than Onset. The rule here gives 51.2 ms at 44.1 kHz.

/// The decoder's own delay, which Onset's decoder trims with the encoder's.
const DECODER_DELAY: u32 = 529;

/// Seconds at the start of an MP3 that Onset leaves out: the header frame and, where the
/// header gives its length, the encoder's silence. `audio` starts at or before the first
/// MP3 frame (after any ID3 tag). Zero for a file without a header.
pub fn lead_in(audio: &[u8]) -> f64 {
    header_lead_in(audio).unwrap_or(0.0)
}

fn header_lead_in(audio: &[u8]) -> Option<f64> {
    // The first frame header: 11 set bits, layer III. Tags can be padded with zeros.
    let start = audio
        .windows(4)
        .position(|w| w[0] == 0xff && w[1] & 0xe6 == 0xe2 && w[2] & 0xf0 != 0xf0)?;
    let frame = &audio[start..];
    let version = frame[1] >> 3 & 3;
    let mono = frame[3] >> 6 == 3;
    let rates: [u32; 3] = match version {
        3 => [44_100, 48_000, 32_000],
        2 => [22_050, 24_000, 16_000],
        0 => [11_025, 12_000, 8_000],
        _ => return None,
    };
    let rate = *rates.get((frame[2] >> 2 & 3) as usize)?;
    let (samples, side_info) = match (version, mono) {
        (3, false) => (1152, 32),
        (3, true) => (1152, 17),
        (_, false) => (576, 17),
        (_, true) => (576, 9),
    };
    let tag = frame.get(4 + side_info..)?;
    if !matches!(tag.get(..4)?, b"Xing" | b"Info") {
        return None;
    }
    let delay = encoder_delay(tag).map_or(0, |delay| delay + DECODER_DELAY);
    Some((samples + delay) as f64 / rate as f64)
}

/// The encoder's delay, in samples, from the LAME extension of a Xing or Info header.
fn encoder_delay(tag: &[u8]) -> Option<u32> {
    let flags = u32::from_be_bytes(tag.get(4..8)?.try_into().ok()?);
    let fields = [(1, 4), (2, 4), (4, 100), (8, 4)];
    let skip: usize = fields
        .iter()
        .filter(|(flag, _)| flags & flag != 0)
        .map(|(_, size)| size)
        .sum();
    let extension = tag.get(8 + skip..)?;
    if !matches!(extension.get(..4)?, b"LAME" | b"Lavf" | b"Lavc") {
        return None;
    }
    let delays = extension.get(21..24)?;
    Some((delays[0] as u32) << 4 | delays[1] as u32 >> 4)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A stereo 44.1 kHz MPEG-1 frame holding an Info header by `encoder`.
    pub(crate) fn info_frame(encoder: &[u8; 4], delay: u32) -> Vec<u8> {
        let mut frame = vec![0xff, 0xfb, 0xe0, 0x00];
        frame.extend([0; 32]);
        frame.extend(b"Info");
        frame.extend(0xfu32.to_be_bytes());
        frame.extend([0; 4 + 4 + 100 + 4]);
        frame.extend(encoder);
        frame.extend([0; 17]);
        frame.extend([(delay >> 4) as u8, (delay << 4) as u8, 0]);
        frame.resize(1044, 0);
        frame
    }

    #[test]
    fn a_lame_header_gives_the_frame_and_the_delays() {
        let lead = lead_in(&info_frame(b"LAME", 576));
        assert!((lead - (1152.0 + 576.0 + 529.0) / 44_100.0).abs() < 1e-9);
        assert!((lead - 0.0512).abs() < 0.0001, "{lead}");
        // Zeros left after the tag don't matter.
        let mut padded = vec![0; 500];
        padded.extend(info_frame(b"Lavc", 1105));
        assert!((lead_in(&padded) - (1152.0 + 1105.0 + 529.0) / 44_100.0).abs() < 1e-9);
    }

    #[test]
    fn other_headers_give_only_the_frame_and_no_header_gives_nothing() {
        assert!((lead_in(&info_frame(b"ABCD", 576)) - 1152.0 / 44_100.0).abs() < 1e-9);
        let mut plain = vec![0xff, 0xfb, 0xe0, 0x00];
        plain.resize(1044, 7);
        assert_eq!(lead_in(&plain), 0.0);
        assert_eq!(lead_in(&[]), 0.0);
        assert_eq!(lead_in(&[0xff; 64]), 0.0);
    }

    #[test]
    fn truncated_headers_dont_panic() {
        let frame = info_frame(b"LAME", 576);
        for n in 0..frame.len() {
            lead_in(&frame[..n]);
        }
    }

    #[test]
    fn agrees_with_the_test_files() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-data");
        let bytes = std::fs::read(folder.join("tone-48k-mono.mp3")).unwrap();
        // Encoded by FFmpeg with LAME, so it has a header with a delay.
        let lead = lead_in(&bytes);
        assert!((0.04..0.07).contains(&lead), "{lead}");
    }
}
