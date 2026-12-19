// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Cover art thumbnails for the browser and the decks.
//!
//! The art embedded in a file's tags is read, cropped square and scaled down on a
//! background thread, then kept as a small PNG in the data folder so later runs skip
//! the decoding. The UI thread asks with [`Artwork::get`] each frame; the first ask
//! queues the work and the thumbnail shows once it is ready.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use dj_ui::Image;

/// Thumbnails are this many pixels square: sharp at 2× for the largest place they
/// are drawn (the deck header, 40 logical pixels).
pub const THUMB: u32 = 96;

/// Thumbnails kept in memory; the least recently asked for go first.
const KEEP: usize = 800;

enum Entry {
    /// Queued or being made.
    Pending,
    Ready(Arc<Image>),
    /// The file has no art (or it couldn't be read).
    Missing,
}

struct State {
    entries: HashMap<PathBuf, Entry>,
    /// Paths in the order they were last asked for, oldest first.
    order: VecDeque<PathBuf>,
}

pub struct Artwork {
    state: RefCell<State>,
    requests: Sender<PathBuf>,
    results: Receiver<(PathBuf, Option<Arc<Image>>)>,
}

impl Artwork {
    /// Start the worker. Thumbnails are cached in `folder`.
    pub fn new(folder: PathBuf) -> Self {
        let (requests, queue) = mpsc::channel::<PathBuf>();
        let (done, results) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("artwork".into())
            .spawn(move || {
                // Newest requests first: what is on screen now matters more than what
                // was scrolled past.
                let mut pending: Vec<PathBuf> = Vec::new();
                loop {
                    if pending.is_empty() {
                        match queue.recv() {
                            Ok(path) => pending.push(path),
                            Err(_) => return,
                        }
                    }
                    pending.extend(queue.try_iter());
                    let Some(path) = pending.pop() else {
                        continue;
                    };
                    let thumb = thumbnail(&folder, &path).map(Arc::new);
                    if done.send((path, thumb)).is_err() {
                        return;
                    }
                }
            });
        if let Err(err) = spawned {
            tracing::warn!("artwork thread: {err}");
        }
        Self {
            state: RefCell::new(State {
                entries: HashMap::new(),
                order: VecDeque::new(),
            }),
            requests,
            results,
        }
    }

    /// Take in finished thumbnails. True if any arrived (the screen should redraw).
    pub fn pump(&self) -> bool {
        let mut state = self.state.borrow_mut();
        let mut any = false;
        for (path, thumb) in self.results.try_iter() {
            let entry = match thumb {
                Some(image) => Entry::Ready(image),
                None => Entry::Missing,
            };
            state.entries.insert(path, entry);
            any = true;
        }
        any
    }

    /// `path`'s thumbnail, if it is ready; asks for it if it was never asked for.
    pub fn get(&self, path: &Path) -> Option<Arc<Image>> {
        let mut state = self.state.borrow_mut();
        let found = match state.entries.get(path) {
            Some(Entry::Ready(image)) => Some(Some(Arc::clone(image))),
            Some(Entry::Pending | Entry::Missing) => Some(None),
            None => None,
        };
        match found {
            Some(image) => {
                if image.is_some() {
                    touch(&mut state.order, path);
                }
                image
            }
            None => {
                state.entries.insert(path.to_path_buf(), Entry::Pending);
                state.order.push_back(path.to_path_buf());
                while state.order.len() > KEEP {
                    if let Some(old) = state.order.pop_front()
                        && matches!(state.entries.get(&old), Some(Entry::Ready(_)))
                    {
                        state.entries.remove(&old);
                    }
                }
                let _ = self.requests.send(path.to_path_buf());
                None
            }
        }
    }
}

/// Move `path` to the back of the recently-asked order.
fn touch(order: &mut VecDeque<PathBuf>, path: &Path) {
    // Only the last few are checked: cheap, and good enough to keep what is on screen.
    let tail = order.len().saturating_sub(64);
    if let Some(i) = order.range(tail..).position(|p| p == path) {
        if let Some(p) = order.remove(tail + i) {
            order.push_back(p);
        }
    }
}

/// Where `path`'s thumbnail is cached: a hash of the path, its size and its mtime, so
/// a retagged file gets fresh art.
fn cache_file(folder: &Path, path: &Path) -> PathBuf {
    let meta = std::fs::metadata(path).ok();
    let mtime = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let size = meta.map_or(0, |m| m.len());
    let mut hash = Fnv::new();
    hash.write(path.to_string_lossy().as_bytes());
    hash.write(&size.to_le_bytes());
    hash.write(&mtime.to_le_bytes());
    folder.join(format!("{:016x}.png", hash.0))
}

/// Read, or make and cache, `path`'s thumbnail. `None` if it has no art.
fn thumbnail(folder: &Path, path: &Path) -> Option<Image> {
    let file = cache_file(folder, path);
    let none = file.with_extension("none");
    if none.exists() {
        return None;
    }
    if let Some(image) = std::fs::read(&file)
        .ok()
        .and_then(|data| read_png(&data))
        .filter(|i| i.width == THUMB && i.height == THUMB)
    {
        return Some(image);
    }
    let made = match dj_loader::read_artwork(path) {
        Ok(Some(art)) => decode(&art.data).map(|image| square(&image, THUMB)),
        Ok(None) => None,
        Err(err) => {
            tracing::debug!("artwork for {}: {err}", path.display());
            None
        }
    };
    let _ = std::fs::create_dir_all(folder);
    match &made {
        Some(image) => {
            if let Err(err) = write_png(&file, image) {
                tracing::debug!("caching artwork for {}: {err}", path.display());
            }
        }
        None => {
            let _ = std::fs::write(&none, b"");
        }
    }
    made
}

/// Decode a JPEG or PNG into RGBA.
fn decode(data: &[u8]) -> Option<Image> {
    if data.starts_with(&[0x89, b'P', b'N', b'G']) {
        return read_png(data);
    }
    use zune_jpeg::zune_core::bytestream::ZCursor;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(data), options);
    let rgba = decoder.decode().ok()?;
    let (width, height) = decoder.dimensions()?;
    let image = Image {
        width: width as u32,
        height: height as u32,
        rgba,
    };
    (image.rgba.len() == width * height * 4).then_some(image)
}

fn read_png(data: &[u8]) -> Option<Image> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buffer).ok()?;
    let pixels = &buffer[..info.buffer_size()];
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => pixels.to_vec(),
        png::ColorType::Rgb => pixels
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => pixels
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Grayscale => pixels.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    Some(Image {
        width: info.width,
        height: info.height,
        rgba,
    })
}

fn write_png(file: &Path, image: &Image) -> anyhow::Result<()> {
    let out = BufWriter::new(std::fs::File::create(file)?);
    let mut encoder = png::Encoder::new(out, image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&image.rgba)?;
    Ok(())
}

/// The middle square of `image`, scaled to `size` by averaging the source pixels
/// under each target pixel (a box filter: art is only ever scaled down here).
fn square(image: &Image, size: u32) -> Image {
    let side = image.width.min(image.height).max(1);
    let (x0, y0) = ((image.width - side) / 2, (image.height - side) / 2);
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    let scale = side as f32 / size as f32;
    for ty in 0..size {
        let (sy0, sy1) = span(ty, scale, side);
        for tx in 0..size {
            let (sx0, sx1) = span(tx, scale, side);
            let mut sum = [0u32; 4];
            let mut n = 0;
            for sy in sy0..sy1 {
                let row = ((y0 + sy) * image.width) as usize;
                for sx in sx0..sx1 {
                    let i = (row + (x0 + sx) as usize) * 4;
                    for (c, s) in sum.iter_mut().enumerate() {
                        *s += u32::from(image.rgba[i + c]);
                    }
                    n += 1;
                }
            }
            let n = n.max(1);
            rgba.extend(sum.map(|s| (s / n) as u8));
        }
    }
    Image {
        width: size,
        height: size,
        rgba,
    }
}

/// The source pixels (start, end) under target pixel `t`.
fn span(t: u32, scale: f32, side: u32) -> (u32, u32) {
    let start = ((t as f32 * scale) as u32).min(side - 1);
    let end = (((t + 1) as f32 * scale).ceil() as u32).clamp(start + 1, side);
    (start, end)
}

/// FNV-1a: a stable hash for cache file names (std's hasher may change between Rust
/// versions, which would orphan the cache).
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn square_crops_the_middle_and_scales_down() {
        // 4×2: left half red, right half blue; the middle square is one of each.
        let mut rgba = Vec::new();
        for _ in 0..2 {
            for x in 0..4 {
                rgba.extend(match x {
                    0 | 1 => [255, 0, 0, 255],
                    _ => [0, 0, 255, 255],
                });
            }
        }
        let image = Image {
            width: 4,
            height: 2,
            rgba,
        };
        let out = square(&image, 2);
        assert_eq!((out.width, out.height), (2, 2));
        assert_eq!(&out.rgba[0..4], &[255, 0, 0, 255]);
        assert_eq!(&out.rgba[4..8], &[0, 0, 255, 255]);
    }

    #[test]
    fn png_round_trips() {
        let dir = std::env::temp_dir().join(format!("dj-artwork-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("t.png");
        let image = Image {
            width: 2,
            height: 1,
            rgba: vec![1, 2, 3, 255, 4, 5, 6, 128],
        };
        write_png(&file, &image).unwrap();
        assert_eq!(read_png(&std::fs::read(&file).unwrap()), Some(image));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
