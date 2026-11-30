// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Serato DJ. Cues, loops and beatgrids are in each track's own tags (`Serato Markers2`
//! and `Serato BeatGrid`); crates are files in a `_Serato_/Subcrates` folder.
//!
//! The formats aren't published. This follows the descriptions by Jan Holthuis
//! (<https://github.com/Holzhaus/serato-tags>).

use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

use crate::{Bytes, ImportedCue, ImportedGrid, ImportedTrack, mp3};

/// Largest tag read: with artwork they run to several megabytes.
const MAX_TAG: u64 = 64 << 20;
/// Enough to hold an MP3's first frame, past any padding.
const FIRST_FRAME: u64 = 16 << 10;

/// What Serato has written into `path`, if anything. MP3 and FLAC files.
pub fn read(path: &Path) -> std::io::Result<Option<ImportedTrack>> {
    let mut file = File::open(path)?;
    let mut magic = [0; 4];
    if file.read_exact(&mut magic).is_err() {
        return Ok(None);
    }
    file.rewind()?;
    let found = match &magic {
        b"fLaC" => read_flac(&mut file)?,
        [b'I', b'D', b'3', _] => read_mp3(&mut file)?,
        _ => None,
    };
    Ok(found.filter(|t| !t.cues.is_empty() || t.grid.is_some() || t.flexible_grid))
}

/// A tag's payload by name.
#[derive(Default)]
struct Tags {
    markers: Option<Vec<u8>>,
    grid: Option<Vec<u8>>,
}

impl Tags {
    fn set(&mut self, name: &[u8], payload: &[u8]) {
        match name {
            b"Serato Markers2" => self.markers = Some(payload.to_vec()),
            b"Serato BeatGrid" => self.grid = Some(payload.to_vec()),
            _ => {}
        }
    }

    /// The track, with everything `lead_in` seconds earlier.
    fn track(self, lead_in: f64) -> Option<ImportedTrack> {
        if self.markers.is_none() && self.grid.is_none() {
            return None;
        }
        let mut track = ImportedTrack::default();
        if let Some(markers) = self.markers {
            track.cues = parse_markers(&markers);
        }
        if let Some(grid) = self.grid {
            match parse_grid(&grid) {
                Grid::None => {}
                Grid::Steady(grid) => track.grid = Some(grid),
                Grid::Flexible => track.flexible_grid = true,
            }
        }
        for cue in &mut track.cues {
            cue.start = (cue.start - lead_in).max(0.0);
            cue.end = cue.end.map(|end| end - lead_in);
        }
        track
            .cues
            .retain(|cue| cue.end.is_none_or(|end| end > cue.start));
        if let Some(grid) = &mut track.grid {
            grid.anchor -= lead_in;
        }
        Some(track)
    }
}

fn read_mp3(file: &mut File) -> std::io::Result<Option<ImportedTrack>> {
    let mut header = [0; 10];
    if file.read_exact(&mut header).is_err() {
        return Ok(None);
    }
    let size = synchsafe(&header[6..10]) as u64;
    let mut tag = Vec::new();
    file.take(size.min(MAX_TAG)).read_to_end(&mut tag)?;
    let tags = id3_tags(header[3], header[5], &tag);
    // The music starts after the tag (and its footer, if it has one).
    let footer = match header[5] & 0x10 != 0 {
        true => 10,
        false => 0,
    };
    file.seek(SeekFrom::Start(10 + size + footer))?;
    let mut audio = Vec::new();
    file.take(FIRST_FRAME).read_to_end(&mut audio)?;
    Ok(tags.track(mp3::lead_in(&audio)))
}

fn synchsafe(b: &[u8]) -> u32 {
    b.iter().fold(0, |value, &b| value << 7 | (b & 0x7f) as u32)
}

/// The Serato objects (GEOB frames) in an ID3v2.3 or v2.4 tag. Tags that Serato doesn't
/// write (other versions, unsynchronised, compressed frames) give nothing.
fn id3_tags(version: u8, flags: u8, tag: &[u8]) -> Tags {
    let mut tags = Tags::default();
    if !matches!(version, 3 | 4) || flags & 0xc0 != 0 {
        return tags;
    }
    let mut rest = Bytes(tag);
    while let Some(header) = rest.take(10) {
        let size = match version {
            4 => synchsafe(&header[4..8]),
            _ => u32::from_be_bytes([header[4], header[5], header[6], header[7]]),
        };
        // Zeros pad the tag out.
        if header[0] == 0 {
            break;
        }
        let Some(body) = rest.take(size as usize) else {
            break;
        };
        if header.starts_with(b"GEOB") && header[9] == 0 {
            if let Some((name, payload)) = geob(body) {
                tags.set(name, payload);
            }
        }
    }
    tags
}

/// A GEOB frame's description and data. Serato writes the text as Latin-1; Mixed In Key,
/// rewriting its tags, as UTF-8.
fn geob(body: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut body = Bytes(body);
    if !matches!(body.u8()?, 0 | 3) {
        return None;
    }
    let _mime = body.until_zero()?;
    let _file_name = body.until_zero()?;
    let description = body.until_zero()?;
    Some((description, body.0))
}

fn read_flac(file: &mut File) -> std::io::Result<Option<ImportedTrack>> {
    file.seek(SeekFrom::Start(4))?;
    loop {
        let mut header = [0; 4];
        if file.read_exact(&mut header).is_err() {
            return Ok(None);
        }
        let size = u32::from_be_bytes([0, header[1], header[2], header[3]]);
        // Vorbis comments.
        if header[0] & 0x7f == 4 {
            let mut block = Vec::new();
            file.take(size as u64).read_to_end(&mut block)?;
            return Ok(flac_tags(&block).track(0.0));
        }
        if header[0] & 0x80 != 0 {
            return Ok(None);
        }
        file.seek(SeekFrom::Current(size as i64))?;
    }
}

/// The Serato objects in a block of Vorbis comments: base64 of the same GEOB contents.
fn flac_tags(block: &[u8]) -> Tags {
    let mut tags = Tags::default();
    let mut rest = Bytes(block);
    // Vorbis lengths are little-endian.
    let length = |rest: &mut Bytes| rest.u32().map(u32::swap_bytes);
    let mut read = || -> Option<()> {
        let vendor = length(&mut rest)?;
        rest.take(vendor as usize)?;
        let count = length(&mut rest)?;
        for _ in 0..count {
            let size = length(&mut rest)?;
            let comment = rest.take(size as usize)?;
            let Some(at) = comment.iter().position(|&b| b == b'=') else {
                continue;
            };
            let (name, value) = (&comment[..at], &comment[at + 1..]);
            if !name.to_ascii_uppercase().starts_with(b"SERATO_") {
                continue;
            }
            let decoded = base64(value);
            let mut body = Bytes(&decoded);
            if let (Some(_mime), Some(_file), Some(description)) =
                (body.until_zero(), body.until_zero(), body.until_zero())
            {
                tags.set(description, body.0);
            }
        }
        Some(())
    };
    let _ = read();
    tags
}

/// The cues and loops in a `Serato Markers2` payload.
fn parse_markers(payload: &[u8]) -> Vec<ImportedCue> {
    let mut cues = Vec::new();
    let Some(text) = payload.get(2..) else {
        return cues;
    };
    let end = text.iter().position(|&b| b == 0).unwrap_or(text.len());
    let decoded = base64(&text[..end]);
    let Some(entries) = decoded.get(2..) else {
        return cues;
    };
    let mut rest = Bytes(entries);
    while let Some(kind) = rest.until_zero().filter(|kind| !kind.is_empty()) {
        let Some(body) = rest.u32().and_then(|size| rest.take(size as usize)) else {
            break;
        };
        let cue = match kind {
            b"CUE" => parse_cue(body),
            b"LOOP" => parse_loop(body),
            _ => None,
        };
        cues.extend(cue);
    }
    cues
}

fn parse_cue(body: &[u8]) -> Option<ImportedCue> {
    let mut body = Bytes(body);
    body.take(1)?;
    let slot = body.u8()?;
    let start = body.u32()?;
    body.take(1)?;
    let rgb = body.take(3)?;
    body.take(2)?;
    Some(ImportedCue {
        slot,
        start: start as f64 / 1000.0,
        end: None,
        name: text(body.0),
        color: Some(u32::from_be_bytes([0, rgb[0], rgb[1], rgb[2]])),
    })
}

fn parse_loop(body: &[u8]) -> Option<ImportedCue> {
    let mut body = Bytes(body);
    body.take(1)?;
    let slot = body.u8()?;
    let (start, end) = (body.u32()?, body.u32()?);
    // Unused, colour (alpha, RGB), unused, locked.
    body.take(4)?;
    body.take(4)?;
    body.take(4)?;
    (end > start).then(|| ImportedCue {
        slot,
        start: start as f64 / 1000.0,
        end: Some(end as f64 / 1000.0),
        name: text(body.0),
        // Every loop has the same colour in Serato, so it says nothing.
        color: None,
    })
}

/// UTF-8 up to a zero byte.
fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

#[derive(Debug, PartialEq)]
enum Grid {
    None,
    Steady(ImportedGrid),
    /// Several tempos.
    Flexible,
}

/// A `Serato BeatGrid` payload.
fn parse_grid(payload: &[u8]) -> Grid {
    let mut rest = Bytes(payload);
    let (Some(_), Some(count)) = (rest.take(2), rest.u32()) else {
        return Grid::None;
    };
    match count {
        0 => Grid::None,
        // The last marker, here the only one, has the tempo.
        1 => match (rest.f32(), rest.f32()) {
            (Some(anchor), Some(bpm)) if anchor.is_finite() && (20.0..=500.0).contains(&bpm) => {
                Grid::Steady(ImportedGrid {
                    bpm: bpm as f64,
                    anchor: anchor as f64,
                })
            }
            _ => Grid::None,
        },
        _ => Grid::Flexible,
    }
}

/// Base64 as Serato writes it: split into lines, and cut short rather than padded.
/// Anything else in it ends it.
fn base64(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut held) = (0u32, 0);
    for &c in text {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'\n' | b'\r' => continue,
            _ => break,
        };
        bits = bits << 6 | value as u32;
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push((bits >> held) as u8);
        }
    }
    out
}

/// A crate: its name (`House / Deep` for a crate inside another) and its tracks' paths
/// as Serato wrote them, from the drive's top folder and without its leading slash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crate {
    pub name: String,
    pub tracks: Vec<PathBuf>,
}

/// The crates in a music folder's or drive's `_Serato_` folder.
pub fn read_crates(folder: &Path) -> Vec<Crate> {
    let Ok(entries) = std::fs::read_dir(folder.join("_Serato_").join("Subcrates")) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "crate"))
        .collect();
    paths.sort();
    paths
        .iter()
        .filter_map(|path| {
            let name = path.file_stem()?.to_string_lossy().replace("%%", " / ");
            let bytes = std::fs::read(path).ok()?;
            Some(Crate {
                name,
                tracks: parse_crate(&bytes),
            })
        })
        .collect()
}

/// The track paths in a crate file: a list of (4-letter name, size, value), where a
/// track (`otrk`) holds a list of its own with its path (`ptrk`, UTF-16).
fn parse_crate(bytes: &[u8]) -> Vec<PathBuf> {
    fn fields(bytes: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
        let mut rest = Bytes(bytes);
        std::iter::from_fn(move || {
            let name = rest.take(4)?;
            let size = rest.u32()?;
            Some((name, rest.take(size as usize)?))
        })
    }
    fields(bytes)
        .filter(|(name, _)| *name == b"otrk")
        .filter_map(|(_, track)| fields(track).find(|(name, _)| *name == b"ptrk"))
        .map(|(_, path)| {
            let units = path
                .chunks_exact(2)
                .map(|b| u16::from_be_bytes([b[0], b[1]]));
            let text: String = char::decode_utf16(units)
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect();
            PathBuf::from(text)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(bytes: &[u8]) -> Vec<u8> {
        const ALPHABET: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = Vec::new();
        for (i, chunk) in bytes.chunks(3).enumerate() {
            if i > 0 && i % 18 == 0 {
                out.push(b'\n');
            }
            let mut b = [0; 4];
            b[1..1 + chunk.len()].copy_from_slice(chunk);
            let bits = u32::from_be_bytes(b);
            for k in 0..=chunk.len() {
                out.push(ALPHABET[(bits >> (18 - 6 * k)) as usize & 63]);
            }
        }
        out
    }

    fn entry(kind: &[u8], body: &[u8]) -> Vec<u8> {
        let mut out = kind.to_vec();
        out.push(0);
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(body);
        out
    }

    fn cue(slot: u8, ms: u32, name: &str) -> Vec<u8> {
        let mut body = vec![0, slot];
        body.extend(ms.to_be_bytes());
        body.extend([0, 0xcc, 0x88, 0x00, 0, 0]);
        body.extend(name.as_bytes());
        body.push(0);
        entry(b"CUE", &body)
    }

    fn looped(slot: u8, start: u32, end: u32) -> Vec<u8> {
        let mut body = vec![0, slot];
        body.extend(start.to_be_bytes());
        body.extend(end.to_be_bytes());
        body.extend([0xff; 4]);
        body.extend([0, 0x27, 0xaa, 0xe1, 0, 0, 0, 0]);
        body.extend(b"Break\0");
        entry(b"LOOP", &body)
    }

    fn markers() -> Vec<u8> {
        let mut entries = vec![1, 1];
        entries.extend(entry(b"COLOR", &[0, 0xff, 0xff, 0xff]));
        entries.extend(cue(0, 1_000, "Drop é"));
        entries.extend(cue(3, 61_500, ""));
        entries.extend(looped(0, 30_000, 32_000));
        entries.push(0);
        let mut payload = vec![1, 1];
        payload.extend(encode(&entries));
        payload.resize(470.max(payload.len() + 1), 0);
        payload
    }

    fn grid() -> Vec<u8> {
        let mut payload = vec![1, 0, 0, 0, 0, 1];
        payload.extend(0.25f32.to_be_bytes());
        payload.extend(128.0f32.to_be_bytes());
        payload.push(0x37);
        payload
    }

    fn object(name: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut body = b"application/octet-stream\0\0".to_vec();
        body.extend(name);
        body.push(0);
        body.extend(payload);
        body
    }

    fn mp3_file(version: u8) -> Vec<u8> {
        let mut tag = Vec::new();
        for (name, payload) in [
            (&b"Serato Markers2"[..], markers()),
            (b"Serato BeatGrid", grid()),
        ] {
            // Latin-1 in one version's file, UTF-8 in the other's.
            let mut body = vec![(version - 3) * 3];
            body.extend(object(name, &payload));
            let size = body.len() as u32;
            let size = match version {
                4 => (size & 0x7f) | (size & 0x3f80) << 1,
                _ => size,
            };
            tag.extend(b"GEOB");
            tag.extend(size.to_be_bytes());
            tag.extend([0, 0]);
            tag.extend(body);
        }
        tag.resize(tag.len() + 100, 0);
        let size = tag.len() as u32;
        let mut file = vec![b'I', b'D', b'3', version, 0, 0];
        file.extend([
            (size >> 21) as u8 & 0x7f,
            (size >> 14) as u8 & 0x7f,
            (size >> 7) as u8 & 0x7f,
            size as u8 & 0x7f,
        ]);
        file.extend(tag);
        file.extend(crate::mp3::tests::info_frame(b"LAME", 576));
        file
    }

    fn flac_file() -> Vec<u8> {
        let comment = |name: &str, object: &[u8]| {
            let mut c = format!("{name}=").into_bytes();
            c.extend(encode(object));
            c
        };
        let comments = [
            b"TITLE=A".to_vec(),
            comment("SERATO_MARKERS_V2", &object(b"Serato Markers2", &markers())),
            comment("serato_beatgrid", &object(b"Serato BeatGrid", &grid())),
        ];
        let mut block = Vec::new();
        block.extend(4u32.to_le_bytes());
        block.extend(b"test");
        block.extend((comments.len() as u32).to_le_bytes());
        for c in comments {
            block.extend((c.len() as u32).to_le_bytes());
            block.extend(c);
        }
        let mut file = b"fLaC".to_vec();
        file.extend([0, 0, 0, 34]);
        file.extend([0; 34]);
        file.push(0x84);
        file.extend(&(block.len() as u32).to_be_bytes()[1..]);
        file.extend(block);
        file
    }

    fn read_bytes(name: &str, bytes: &[u8]) -> Option<ImportedTrack> {
        let path = std::env::temp_dir().join(format!("dj-serato-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let track = read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        track
    }

    #[test]
    fn reads_cues_loops_and_the_grid_from_mp3s() {
        let lead = (1152.0 + 576.0 + 529.0) / 44_100.0;
        for version in [3, 4] {
            let track = read_bytes(&format!("v{version}.mp3"), &mp3_file(version)).unwrap();
            assert_eq!(track.cues.len(), 3);
            let [drop, second, l] = &track.cues[..] else {
                unreachable!()
            };
            assert_eq!((drop.slot, drop.name.as_str()), (0, "Drop é"));
            assert_eq!(drop.color, Some(0xCC8800));
            assert!((drop.start - (1.0 - lead)).abs() < 1e-9);
            assert_eq!((second.slot, second.name.as_str()), (3, ""));
            assert_eq!(l.name, "Break");
            assert!((l.end.unwrap() - l.start - 2.0).abs() < 1e-9);
            let grid = track.grid.unwrap();
            assert_eq!(grid.bpm, 128.0);
            assert!((grid.anchor - (0.25 - lead)).abs() < 1e-6);
        }
    }

    #[test]
    fn reads_flacs_with_no_shift() {
        let track = read_bytes("a.flac", &flac_file()).unwrap();
        assert_eq!(track.cues.len(), 3);
        assert_eq!(track.cues[0].start, 1.0);
        assert_eq!(track.grid.unwrap().anchor, 0.25);
    }

    #[test]
    fn files_without_serato_tags_give_nothing() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-data");
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            assert_eq!(read(&path).unwrap(), None, "{}", path.display());
        }
        assert_eq!(read_bytes("empty.mp3", b""), None);
    }

    #[test]
    fn damaged_files_never_panic() {
        for (name, file) in [("cut.mp3", mp3_file(4)), ("cut.flac", flac_file())] {
            for n in (0..file.len()).step_by(7) {
                read_bytes(name, &file[..n]);
            }
            // Every byte of the tags, turned over.
            for i in (0..file.len().min(1200)).step_by(3) {
                let mut damaged = file.clone();
                damaged[i] ^= 0xff;
                read_bytes(name, &damaged);
            }
        }
    }

    #[test]
    fn grids_with_several_tempos_are_noticed() {
        let mut two = vec![1, 0, 0, 0, 0, 2];
        two.extend([0; 16]);
        assert_eq!(parse_grid(&two), Grid::Flexible);
        assert_eq!(parse_grid(&[1, 0, 0, 0, 0, 0, 5]), Grid::None);
        assert_eq!(parse_grid(&[1, 0]), Grid::None);
    }

    #[test]
    fn reads_crates_and_nested_names() {
        let field = |name: &[u8; 4], value: &[u8]| {
            let mut out = name.to_vec();
            out.extend((value.len() as u32).to_be_bytes());
            out.extend(value);
            out
        };
        let utf16 =
            |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_be_bytes).collect() };
        let mut bytes = field(b"vrsn", &utf16("1.0/Serato ScratchLive Crate"));
        for path in ["Users/a/Music/é.mp3", "Users/a/Music/b.mp3"] {
            bytes.extend(field(b"otrk", &field(b"ptrk", &utf16(path))));
        }
        let folder = std::env::temp_dir().join(format!("dj-crates-{}", std::process::id()));
        let subcrates = folder.join("_Serato_/Subcrates");
        std::fs::create_dir_all(&subcrates).unwrap();
        std::fs::write(subcrates.join("House%%Deep.crate"), &bytes).unwrap();
        assert_eq!(
            read_crates(&folder),
            [Crate {
                name: "House / Deep".into(),
                tracks: vec!["Users/a/Music/é.mp3".into(), "Users/a/Music/b.mp3".into()],
            }]
        );
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(read_crates(&folder).is_empty());
        for n in 0..bytes.len() {
            parse_crate(&bytes[..n]);
        }
    }
}
