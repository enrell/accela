//! Inline images: the kitty graphics protocol (APC `G`, also what Ghostty and WezTerm speak)
//! and sixel (DCS `q`).
//!
//! Only direct (in-band) transmission is accepted: file, temp-file and shared-memory
//! media are refused so a (possibly remote) program can't make the terminal read local
//! files. Memory is capped; the oldest images are evicted first.
//!
//! Animations and placements relative to others are not implemented, and
//! a feature query (`e=`) says so.

use crate::util::base64_decode;
use std::collections::HashMap;
use std::sync::Arc;

pub const MAX_IMAGE_BYTES: usize = 64 << 20;
pub const MAX_TOTAL_BYTES: usize = 256 << 20;
pub const MAX_DIMENSION: u32 = 10_000;
const MAX_PLACEMENTS: usize = 4096;
const MAX_CELLS: u32 = 1000;

/// Stands for one cell of an image in the text (see [`Virtual`]).
pub const PLACEHOLDER: char = '\u{10EEEE}';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    Rgb,
    Rgba,
    Png,
}

#[derive(Clone, Debug)]
pub struct Image {
    pub id: u32,
    /// What the program calls it when it let us choose the id (`I=`); 0 if it didn't.
    pub number: u32,
    pub width: u32,
    pub height: u32,
    pub format: ImageFormat,
    pub data: Arc<Vec<u8>>,
    /// Changes whenever the image under this id is replaced (cache key for renderers).
    pub generation: u64,
}

/// Part of an image, in its pixels. Never empty, never outside the image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crop {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// How large a placement is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    /// One image pixel per screen pixel.
    Natural,
    /// As wide as its columns; the height follows.
    Columns,
    /// As tall as its rows; the width follows.
    Rows,
    /// Stretched over its columns and rows.
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub image_id: u32,
    pub placement_id: u32,
    /// Stable line id of the top row (moves with scrolling text).
    pub line: u64,
    pub col: usize,
    pub cols: usize,
    pub rows: usize,
    pub z: i32,
    pub alt_screen: bool,
    pub crop: Crop,
    pub scale: Scale,
    /// Pixels between the corner of the first cell and the image.
    pub offset: (u32, u32),
}

impl Placement {
    /// Size on the screen, in pixels, with cells of `cell` pixels.
    pub fn size(&self, cell: (f32, f32)) -> (f32, f32) {
        let (w, h) = (self.crop.width as f32, self.crop.height as f32);
        let (box_w, box_h) = (cell.0 * self.cols as f32, cell.1 * self.rows as f32);
        match self.scale {
            Scale::Natural => (w, h),
            Scale::Columns => (box_w, box_w * h / w),
            Scale::Rows => (box_h * w / h, box_h),
            Scale::Both => (box_w, box_h),
        }
    }

    /// Take rows off the top and the bottom, with the part of the image they show. False if
    /// nothing is left.
    fn cut(&mut self, above: usize, below: usize, cell: (f32, f32)) -> bool {
        if above + below == 0 {
            return true;
        }
        if above + below >= self.rows {
            return false;
        }
        let per_pixel = self.crop.height as f32 / self.size(cell).1.max(1.0);
        let hidden = (above as f32 * cell.1 - self.offset.1 as f32).max(0.0);
        if above > 0 {
            self.offset.1 = 0;
        }
        self.rows -= above + below;
        let shown = self.rows as f32 * cell.1 - self.offset.1 as f32;
        let skip = (hidden * per_pixel).round() as u32;
        if skip >= self.crop.height {
            return false;
        }
        self.crop.y += skip;
        self.crop.height = (self.crop.height - skip).min((shown * per_pixel).round().max(1.0) as u32);
        true
    }
}

/// An image the program draws by printing [`PLACEHOLDER`]s (`U=1`): each says which cell of
/// the image it is, so the image goes wherever a program that knows nothing about images
/// (tmux, an editor) moves the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Virtual {
    pub image_id: u32,
    pub placement_id: u32,
    pub cols: usize,
    pub rows: usize,
    pub z: i32,
}

/// Neighbouring placeholders on one row of the viewport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placeholders {
    pub row: usize,
    pub col: usize,
    pub width: usize,
    /// The cell of the image the first one shows.
    pub image_row: usize,
    pub image_col: usize,
    pub image: Virtual,
}

/// The number a diacritic stands for in a placeholder.
pub fn diacritic_value(c: char) -> Option<u32> {
    DIACRITICS.binary_search(&(c as u32)).ok().map(|i| i as u32)
}

pub struct Graphics {
    pub images: HashMap<u32, Image>,
    /// Per-image and total memory limits (bytes of decoded transfer data).
    pub max_image_bytes: usize,
    pub max_total_bytes: usize,
    pub placements: Vec<Placement>,
    pub virtuals: Vec<Virtual>,
    order: Vec<u32>,
    bytes: usize,
    generation: u64,
    next_auto_id: u32,
    /// Chunked kitty transfer in progress: (control of the first chunk, base64 so far).
    pending: Option<(Control, Vec<u8>)>,
}

impl Default for Graphics {
    fn default() -> Self {
        Self {
            images: HashMap::new(),
            max_image_bytes: MAX_IMAGE_BYTES,
            max_total_bytes: MAX_TOTAL_BYTES,
            placements: Vec::new(),
            virtuals: Vec::new(),
            order: Vec::new(),
            bytes: 0,
            generation: 0,
            next_auto_id: 0,
            pending: None,
        }
    }
}

/// What a command needs to know about the screen it was printed on.
#[derive(Clone, Copy, Debug)]
pub struct Screen {
    /// Stable line id of the first row.
    pub top: u64,
    pub rows: usize,
    pub cursor: (usize, usize),
    pub alt: bool,
    /// Size of a cell in pixels.
    pub cell: (u16, u16),
}

/// Parsed kitty control keys. Some letters mean different things to different actions.
#[derive(Clone, Debug, Default)]
pub struct Control {
    /// 0 if there was none, which means `t` or that this continues a chunked transfer.
    pub action: u8,
    pub format: u32,
    pub medium: u8,
    pub width: u32,
    pub height: u32,
    pub id: u32,
    pub number: u32,
    pub placement: u32,
    pub more: bool,
    pub quiet: u8,
    pub cols: u32,
    pub rows: u32,
    pub no_cursor_move: bool,
    pub delete: u8,
    pub z: i32,
    pub compression: u8,
    /// `x`, `y`, `w`, `h`: the part of the image to show; for deletions, a cell or ids.
    pub x: u32,
    pub y: u32,
    pub crop_width: u32,
    pub crop_height: u32,
    pub offset: (u32, u32),
    pub placeholder: bool,
    pub parent: u32,
    /// The action a feature query asks about.
    pub feature: u8,
}

impl Control {
    fn parse(s: &[u8]) -> Control {
        let mut c = Control { format: 32, medium: b'd', ..Default::default() };
        for kv in s.split(|&b| b == b',') {
            let [k, b'=', v @ ..] = kv else { continue };
            let num = || std::str::from_utf8(v).ok().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
            let unum = || num().clamp(0, u32::MAX as i64) as u32;
            let ch = || v.first().copied().unwrap_or(0);
            match k {
                b'a' => c.action = ch(),
                b'f' => c.format = unum(),
                b't' => c.medium = ch(),
                b's' => c.width = unum(),
                b'v' => c.height = unum(),
                b'i' => c.id = unum(),
                b'I' => c.number = unum(),
                b'p' => c.placement = unum(),
                b'm' => c.more = num() == 1,
                b'q' => c.quiet = unum().min(2) as u8,
                b'c' => c.cols = unum(),
                b'r' => c.rows = unum(),
                b'C' => c.no_cursor_move = num() == 1,
                b'd' => c.delete = ch(),
                b'z' => c.z = num().clamp(i32::MIN as i64, i32::MAX as i64) as i32,
                b'o' => c.compression = ch(),
                b'x' => c.x = unum(),
                b'y' => c.y = unum(),
                b'w' => c.crop_width = unum(),
                b'h' => c.crop_height = unum(),
                b'X' => c.offset.0 = unum(),
                b'Y' => c.offset.1 = unum(),
                b'U' => c.placeholder = num() == 1,
                b'P' => c.parent = unum(),
                b'e' => c.feature = ch(),
                _ => {}
            }
        }
        c
    }
}

/// The answer to a feature query: the keys in it that mean something to us, with the values
/// that we support, for the action it asks about. Empty if we don't know the action.
fn supported(ctrl: &[u8], feature: u8) -> String {
    let (transmit, show) = (matches!(feature, b't' | b'T' | b'q'), matches!(feature, b'T' | b'p'));
    if !transmit && !show && feature != b'd' {
        return String::new();
    }
    let mut out = format!(",e={}", feature as char);
    for kv in ctrl.split(|&b| b == b',') {
        let [k, b'=', v @ ..] = kv else { continue };
        let Ok(v) = std::str::from_utf8(v) else { continue };
        let number = v.parse::<i64>().is_ok_and(|n| n != 0);
        let known = match k {
            b'f' => transmit && matches!(v, "24" | "100"),
            b'o' => transmit && v == "z",
            b's' | b'v' => transmit && number,
            b'C' | b'U' => show && v == "1",
            b'c' | b'r' | b'w' | b'h' | b'X' | b'Y' => show && number,
            b'x' | b'y' | b'z' | b'p' => !matches!(feature, b't' | b'q') && number,
            b'd' => feature == b'd' && matches!(v.as_bytes(), [d] if b"AiInNcCpPqQrRxXyYzZ".contains(d)),
            _ => false,
        };
        if known {
            out.push_str(&format!(",{}={v}", *k as char));
        }
    }
    out
}

/// What the terminal must do after a kitty command.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Reply to write back to the program.
    pub reply: Option<Vec<u8>>,
    /// Show this at the cursor (its line and column are not set yet)...
    pub place: Option<Placement>,
    /// ...and leave the cursor where it is.
    pub no_cursor_move: bool,
}

/// Width/height from a PNG header, without decoding.
pub fn png_size(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 24 || &data[..8] != b"\x89PNG\r\n\x1a\n" || &data[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(data[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(data[20..24].try_into().ok()?);
    Some((w, h))
}

impl Graphics {
    pub fn total_bytes(&self) -> usize {
        self.bytes
    }

    /// Store an image, evicting others past the memory cap: first those that aren't shown,
    /// then the oldest. Returns its id.
    pub fn insert(&mut self, mut id: u32, width: u32, height: u32, format: ImageFormat, data: Vec<u8>) -> u32 {
        while id == 0 {
            // Auto ids live in the upper range so they rarely meet client ids.
            self.next_auto_id = self.next_auto_id.wrapping_add(1) & 0x7fff_ffff;
            let next = 0x8000_0000 | self.next_auto_id;
            id = if self.images.contains_key(&next) { 0 } else { next };
        }
        // Another program may be using the same id: what it had on screen is not this image.
        self.remove_image(id);
        self.generation += 1;
        self.bytes += data.len();
        let image = Image { id, number: 0, width, height, format, data: Arc::new(data), generation: self.generation };
        self.images.insert(id, image);
        self.order.push(id);
        while self.bytes > self.max_total_bytes && self.order.len() > 1 {
            let others = &self.order[..self.order.len() - 1];
            let victim = others.iter().find(|&&i| !self.is_shown(i)).unwrap_or(&others[0]);
            self.remove_image(*victim);
        }
        id
    }

    fn is_shown(&self, id: u32) -> bool {
        self.placements.iter().any(|p| p.image_id == id) || self.virtuals.iter().any(|v| v.image_id == id)
    }

    /// Forget an image and wherever it was shown.
    fn remove_image(&mut self, id: u32) {
        if let Some(img) = self.images.remove(&id) {
            self.bytes -= img.data.len();
            self.order.retain(|&i| i != id);
            self.placements.retain(|p| p.image_id != id);
            self.virtuals.retain(|v| v.image_id != id);
        }
    }

    pub fn place(&mut self, p: Placement) {
        if p.placement_id != 0 {
            self.placements.retain(|q| !(q.image_id == p.image_id && q.placement_id == p.placement_id));
        }
        if self.placements.len() >= MAX_PLACEMENTS {
            self.placements.remove(0);
        }
        self.placements.push(p);
    }

    fn place_virtual(&mut self, v: Virtual) {
        self.virtuals.retain(|o| (o.image_id, o.placement_id) != (v.image_id, v.placement_id));
        if self.virtuals.len() >= MAX_PLACEMENTS {
            self.virtuals.remove(0);
        }
        self.virtuals.push(v);
    }

    /// What a placeholder refers to: any placement will do if it doesn't name one.
    pub fn find_virtual(&self, image_id: u32, placement_id: u32) -> Option<&Virtual> {
        self.virtuals.iter().find(|v| v.image_id == image_id && (placement_id == 0 || v.placement_id == placement_id))
    }

    /// Drop placements whose lines no longer exist.
    pub fn prune(&mut self, first_line: u64) {
        self.placements.retain(|p| p.line + p.rows as u64 > first_line);
    }

    /// The text of lines `from..to` of a screen moved by `by` lines (negative: up). What left
    /// the range is cut off. Images that were only partly in it stay where they are.
    pub fn shift(&mut self, alt: bool, from: u64, to: u64, by: i64, cell: (u16, u16)) {
        let cell = (cell.0.max(1) as f32, cell.1.max(1) as f32);
        self.placements.retain_mut(|p| {
            let end = p.line + p.rows as u64;
            if p.alt_screen != alt || p.line < from || end > to {
                return true;
            }
            let (first, last) = (p.line as i64 + by, end as i64 + by);
            let above = (from as i64 - first).clamp(0, p.rows as i64) as usize;
            let below = (last - to as i64).clamp(0, p.rows as i64) as usize;
            p.line = (first + above as i64) as u64;
            p.cut(above, below, cell)
        });
    }

    pub fn clear(&mut self) {
        self.images.clear();
        self.placements.clear();
        self.virtuals.clear();
        self.order.clear();
        self.bytes = 0;
        self.pending = None;
    }

    /// Handle one APC payload (without the leading `G`).
    pub fn kitty(&mut self, payload: &[u8], screen: &Screen) -> Outcome {
        let (ctrl_s, data) = match payload.iter().position(|&b| b == b';') {
            Some(i) => (&payload[..i], &payload[i + 1..]),
            None => (payload, &[][..]),
        };
        let mut ctrl = Control::parse(ctrl_s);
        if ctrl.feature != 0 && ctrl.action == b'q' {
            let keys = supported(ctrl_s, ctrl.feature);
            return Outcome { reply: self.reply_with(&ctrl, &keys, "OK"), ..Default::default() };
        }

        // Anything that isn't more of the same leaves the transfer waiting, except a deletion.
        let continues = self.pending.as_ref().is_some_and(|(first, _)| {
            ctrl.action == 0 || ctrl.action == first.action || (ctrl.action == b't' && first.action == b'T')
        });
        if ctrl.action == b'd' {
            self.pending = None;
        }
        let too_large = self.max_image_bytes * 4 / 3 + 4;
        if let Some((first, mut buf)) = self.pending.take_if(|_| continues) {
            if buf.len() + data.len() > too_large {
                return self.error(&first, "EFBIG:image too large");
            }
            buf.extend_from_slice(data);
            if ctrl.more {
                self.pending = Some((first, buf));
                return Outcome::default();
            }
            return self.finish(first, &buf, screen);
        }
        if ctrl.action == 0 {
            ctrl.action = b't';
        }
        if ctrl.more && matches!(ctrl.action, b't' | b'T' | b'q') {
            if data.len() > too_large {
                return self.error(&ctrl, "EFBIG:image too large");
            }
            self.pending = Some((ctrl, data.to_vec()));
            return Outcome::default();
        }
        self.finish(ctrl, data, screen)
    }

    fn reply(&self, c: &Control, msg: &str) -> Option<Vec<u8>> {
        self.reply_with(c, "", msg)
    }

    fn reply_with(&self, c: &Control, keys: &str, msg: &str) -> Option<Vec<u8>> {
        let is_err = msg != "OK";
        if (c.id == 0 && c.number == 0) || (c.quiet >= 1 && !is_err) || c.quiet >= 2 {
            return None;
        }
        let mut s = String::from("\x1b_G");
        if c.id != 0 {
            s.push_str(&format!("i={}", c.id));
        }
        if c.number != 0 {
            s.push_str(&format!("{}I={}", if c.id != 0 { "," } else { "" }, c.number));
        }
        if c.placement != 0 && c.feature == 0 {
            s.push_str(&format!(",p={}", c.placement));
        }
        s.push_str(&format!("{keys};{msg}\x1b\\"));
        Some(s.into_bytes())
    }

    fn error(&self, c: &Control, msg: &str) -> Outcome {
        Outcome { reply: self.reply(c, msg), ..Default::default() }
    }

    fn finish(&mut self, mut c: Control, b64: &[u8], screen: &Screen) -> Outcome {
        if c.id != 0 && c.number != 0 {
            return self.error(&c, "EINVAL:both an image id and a number");
        }
        if c.parent != 0 && matches!(c.action, b'T' | b'p') {
            return self.error(&c, "ENOTSUP:relative placements are not supported");
        }
        match c.action {
            b't' | b'T' | b'q' => {
                let (format, width, height, data) = match self.load(&c, b64) {
                    Ok(image) => image,
                    Err(why) => return self.error(&c, why),
                };
                if c.action == b'q' {
                    return Outcome { reply: self.reply(&c, "OK"), ..Default::default() };
                }
                let id = self.insert(c.id, width, height, format, data);
                if c.number != 0 {
                    // The program learns the id from the reply.
                    c.id = id;
                    self.images.get_mut(&id).expect("just stored").number = c.number;
                }
                if c.action == b'T' {
                    return self.show(id, &c, screen);
                }
                Outcome { reply: self.reply(&c, "OK"), ..Default::default() }
            }
            b'p' => match self.find(&c) {
                Some(id) => {
                    c.id = id;
                    self.show(id, &c, screen)
                }
                None => self.error(&c, "ENOENT:no such image"),
            },
            b'd' => {
                self.delete(&c, screen);
                Outcome::default()
            }
            _ => self.error(&c, "EINVAL:unsupported action"),
        }
    }

    /// Decode and check what was transmitted.
    fn load(&self, c: &Control, b64: &[u8]) -> Result<(ImageFormat, u32, u32, Vec<u8>), &'static str> {
        if c.medium != b'd' {
            return Err("EBADF:only direct transmission is allowed");
        }
        let bpp = match c.format {
            24 => 3,
            32 => 4,
            100 => 0,
            _ => return Err("EINVAL:unsupported format"),
        };
        let fits = |w: u32, h: u32| w > 0 && h > 0 && w <= MAX_DIMENSION && h <= MAX_DIMENSION;
        if bpp != 0 && !fits(c.width, c.height) {
            return Err("EINVAL:bad dimensions");
        }
        let size = c.width as usize * c.height as usize * bpp;
        if size > self.max_image_bytes {
            return Err("EFBIG:image too large");
        }
        let mut data = base64_decode(b64, self.max_image_bytes).ok_or("EINVAL:bad base64 data or image too large")?;
        match c.compression {
            0 => {}
            b'z' => {
                // Never more than the image needs, whatever the data claims to hold.
                let limit = if bpp == 0 { self.max_image_bytes } else { size };
                data = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&data, limit)
                    .map_err(|_| "EINVAL:bad compressed data or image too large")?;
            }
            _ => return Err("ENOTSUP:compression not supported"),
        }
        if bpp == 0 {
            return match png_size(&data) {
                Some((w, h)) if fits(w, h) => Ok((ImageFormat::Png, w, h, data)),
                _ => Err("EBADPNG:invalid PNG"),
            };
        }
        if data.len() < size {
            return Err("ENODATA:insufficient image data");
        }
        data.truncate(size);
        Ok((if bpp == 3 { ImageFormat::Rgb } else { ImageFormat::Rgba }, c.width, c.height, data))
    }

    /// The image a command is about, by id or by number (the newest with it).
    fn find(&self, c: &Control) -> Option<u32> {
        if c.number != 0 {
            return self.order.iter().rev().copied().find(|id| self.images[id].number == c.number);
        }
        self.images.contains_key(&c.id).then_some(c.id)
    }

    fn show(&mut self, id: u32, c: &Control, screen: &Screen) -> Outcome {
        let img = &self.images[&id];
        let (cw, ch) = (screen.cell.0.max(1) as u32, screen.cell.1.max(1) as u32);
        let mut crop = Crop { x: 0, y: 0, width: img.width, height: img.height };
        if !c.placeholder {
            if c.x >= img.width || c.y >= img.height {
                return self.error(c, "EINVAL:nothing to show outside the image");
            }
            let part = |start: u32, len: u32, all: u32| if len == 0 { all - start } else { len.min(all - start) };
            (crop.x, crop.y) = (c.x, c.y);
            crop.width = part(c.x, c.crop_width, img.width);
            crop.height = part(c.y, c.crop_height, img.height);
        }
        let offset = if c.placeholder { (0, 0) } else { (c.offset.0.min(cw - 1), c.offset.1.min(ch - 1)) };
        let (w, h) = (crop.width as u64, crop.height as u64);
        let cells = |pixels: u64, cell: u32| pixels.div_ceil(cell as u64).clamp(1, MAX_CELLS as u64) as usize;
        let (cols, rows) = (c.cols.min(MAX_CELLS), c.rows.min(MAX_CELLS));
        let (scale, cols, rows) = match (cols, rows) {
            (0, 0) => (Scale::Natural, cells(w + offset.0 as u64, cw), cells(h + offset.1 as u64, ch)),
            (cols, 0) => (Scale::Columns, cols as usize, cells((cols as u64 * cw as u64 * h).div_ceil(w), ch)),
            (0, rows) => (Scale::Rows, cells((rows as u64 * ch as u64 * w).div_ceil(h), cw), rows as usize),
            (cols, rows) => (Scale::Both, cols as usize, rows as usize),
        };
        let reply = self.reply(c, "OK");
        if c.placeholder {
            self.place_virtual(Virtual { image_id: id, placement_id: c.placement, cols, rows, z: c.z });
            return Outcome { reply, ..Default::default() };
        }
        let place = Placement {
            image_id: id,
            placement_id: c.placement,
            line: 0,
            col: 0,
            cols,
            rows,
            z: c.z,
            alt_screen: screen.alt,
            crop,
            scale,
            offset,
        };
        Outcome { reply, place: Some(place), no_cursor_move: c.no_cursor_move }
    }

    /// `a=d`. Capital letters also free the images that are no longer shown anywhere.
    fn delete(&mut self, c: &Control, screen: &Screen) {
        let what = if c.delete == 0 { b'a' } else { c.delete };
        let mut gone: Vec<u32> = Vec::new();
        match what.to_ascii_lowercase() {
            // By image: the only ones that reach placeholders, which have no place of their own.
            kind @ (b'i' | b'n' | b'r') => {
                let ids: Vec<u32> = match kind {
                    b'r' => self.images.keys().copied().filter(|id| (c.x..=c.y).contains(id)).collect(),
                    b'n' if c.number == 0 => Vec::new(),
                    b'i' => self.find(&Control { number: 0, ..c.clone() }).into_iter().collect(),
                    _ => self.find(c).into_iter().collect(),
                };
                let pid = if kind == b'r' { 0 } else { c.placement };
                let hit = |image: u32, placement: u32| ids.contains(&image) && (pid == 0 || placement == pid);
                self.placements.retain(|p| !hit(p.image_id, p.placement_id));
                self.virtuals.retain(|v| !hit(v.image_id, v.placement_id));
                gone = ids;
            }
            kind => {
                let (x, y) = if kind == b'c' {
                    (screen.cursor.1 as u64 + 1, screen.cursor.0 as u64 + 1)
                } else {
                    (c.x as u64, c.y as u64)
                };
                let end = screen.top + screen.rows as u64;
                self.placements.retain(|p| {
                    let (first, last) = (p.line, p.line + p.rows as u64);
                    let in_col = x > p.col as u64 && x <= (p.col + p.cols) as u64;
                    let in_row = y > 0 && (first..last).contains(&(screen.top + y - 1));
                    let hit = match kind {
                        b'a' => first < end && last > screen.top,
                        b'c' | b'p' => in_col && in_row,
                        b'q' => in_col && in_row && p.z == c.z,
                        b'x' => in_col && first < end && last > screen.top,
                        b'y' => in_row,
                        b'z' => p.z == c.z,
                        _ => false,
                    } && p.alt_screen == screen.alt;
                    if hit {
                        gone.push(p.image_id);
                    }
                    !hit
                });
            }
        }
        if what.is_ascii_uppercase() {
            for id in gone {
                if !self.is_shown(id) {
                    self.remove_image(id);
                }
            }
        }
    }
}

/// The diacritics that number the rows and columns of placeholders, in order:
/// `rowcolumn-diacritics.txt` of the protocol's specification.
#[rustfmt::skip]
const DIACRITICS: [u32; 297] = [
    0x0305, 0x030D, 0x030E, 0x0310, 0x0312, 0x033D, 0x033E, 0x033F, 0x0346, 0x034A, 0x034B, 0x034C, 0x0350,
    0x0351, 0x0352, 0x0357, 0x035B, 0x0363, 0x0364, 0x0365, 0x0366, 0x0367, 0x0368, 0x0369, 0x036A, 0x036B,
    0x036C, 0x036D, 0x036E, 0x036F, 0x0483, 0x0484, 0x0485, 0x0486, 0x0487, 0x0592, 0x0593, 0x0594, 0x0595,
    0x0597, 0x0598, 0x0599, 0x059C, 0x059D, 0x059E, 0x059F, 0x05A0, 0x05A1, 0x05A8, 0x05A9, 0x05AB, 0x05AC,
    0x05AF, 0x05C4, 0x0610, 0x0611, 0x0612, 0x0613, 0x0614, 0x0615, 0x0616, 0x0617, 0x0657, 0x0658, 0x0659,
    0x065A, 0x065B, 0x065D, 0x065E, 0x06D6, 0x06D7, 0x06D8, 0x06D9, 0x06DA, 0x06DB, 0x06DC, 0x06DF, 0x06E0,
    0x06E1, 0x06E2, 0x06E4, 0x06E7, 0x06E8, 0x06EB, 0x06EC, 0x0730, 0x0732, 0x0733, 0x0735, 0x0736, 0x073A,
    0x073D, 0x073F, 0x0740, 0x0741, 0x0743, 0x0745, 0x0747, 0x0749, 0x074A, 0x07EB, 0x07EC, 0x07ED, 0x07EE,
    0x07EF, 0x07F0, 0x07F1, 0x07F3, 0x0816, 0x0817, 0x0818, 0x0819, 0x081B, 0x081C, 0x081D, 0x081E, 0x081F,
    0x0820, 0x0821, 0x0822, 0x0823, 0x0825, 0x0826, 0x0827, 0x0829, 0x082A, 0x082B, 0x082C, 0x082D, 0x0951,
    0x0953, 0x0954, 0x0F82, 0x0F83, 0x0F86, 0x0F87, 0x135D, 0x135E, 0x135F, 0x17DD, 0x193A, 0x1A17, 0x1A75,
    0x1A76, 0x1A77, 0x1A78, 0x1A79, 0x1A7A, 0x1A7B, 0x1A7C, 0x1B6B, 0x1B6D, 0x1B6E, 0x1B6F, 0x1B70, 0x1B71,
    0x1B72, 0x1B73, 0x1CD0, 0x1CD1, 0x1CD2, 0x1CDA, 0x1CDB, 0x1CE0, 0x1DC0, 0x1DC1, 0x1DC3, 0x1DC4, 0x1DC5,
    0x1DC6, 0x1DC7, 0x1DC8, 0x1DC9, 0x1DCB, 0x1DCC, 0x1DD1, 0x1DD2, 0x1DD3, 0x1DD4, 0x1DD5, 0x1DD6, 0x1DD7,
    0x1DD8, 0x1DD9, 0x1DDA, 0x1DDB, 0x1DDC, 0x1DDD, 0x1DDE, 0x1DDF, 0x1DE0, 0x1DE1, 0x1DE2, 0x1DE3, 0x1DE4,
    0x1DE5, 0x1DE6, 0x1DFE, 0x20D0, 0x20D1, 0x20D4, 0x20D5, 0x20D6, 0x20D7, 0x20DB, 0x20DC, 0x20E1, 0x20E7,
    0x20E9, 0x20F0, 0x2CEF, 0x2CF0, 0x2CF1, 0x2DE0, 0x2DE1, 0x2DE2, 0x2DE3, 0x2DE4, 0x2DE5, 0x2DE6, 0x2DE7,
    0x2DE8, 0x2DE9, 0x2DEA, 0x2DEB, 0x2DEC, 0x2DED, 0x2DEE, 0x2DEF, 0x2DF0, 0x2DF1, 0x2DF2, 0x2DF3, 0x2DF4,
    0x2DF5, 0x2DF6, 0x2DF7, 0x2DF8, 0x2DF9, 0x2DFA, 0x2DFB, 0x2DFC, 0x2DFD, 0x2DFE, 0x2DFF, 0xA66F, 0xA67C,
    0xA67D, 0xA6F0, 0xA6F1, 0xA8E0, 0xA8E1, 0xA8E2, 0xA8E3, 0xA8E4, 0xA8E5, 0xA8E6, 0xA8E7, 0xA8E8, 0xA8E9,
    0xA8EA, 0xA8EB, 0xA8EC, 0xA8ED, 0xA8EE, 0xA8EF, 0xA8F0, 0xA8F1, 0xAAB0, 0xAAB2, 0xAAB3, 0xAAB7, 0xAAB8,
    0xAABE, 0xAABF, 0xAAC1, 0xFE20, 0xFE21, 0xFE22, 0xFE23, 0xFE24, 0xFE25, 0xFE26, 0x10A0F, 0x10A38, 0x1D185,
    0x1D186, 0x1D187, 0x1D188, 0x1D189, 0x1D1AA, 0x1D1AB, 0x1D1AC, 0x1D1AD, 0x1D242, 0x1D243, 0x1D244
];

/// Sixel decoder (DCS P1;P2;P3 q ... ST) producing an RGBA bitmap.
pub struct Sixel {
    palette: Vec<[u8; 4]>,
    color: usize,
    x: usize,
    y: usize,
    /// Extent actually drawn (or declared by raster attributes).
    width: usize,
    height: usize,
    /// Allocated size; grows geometrically so wide images stay linear-time.
    stride: usize,
    alloc_h: usize,
    pixels: Vec<[u8; 4]>,
    transparent_bg: bool,
    state: SixelState,
    params: Vec<u32>,
    failed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SixelState {
    Data,
    Repeat,
    Color,
    Raster,
}

/// Enough for a 4K-wide image; larger sixels are rejected instead of allocated.
const SIXEL_MAX_PIXELS: usize = 3840 * 2400;

impl Sixel {
    pub fn new(p2: u16) -> Self {
        // VT340 default palette (first 16), the rest black.
        const VT340: [[u8; 3]; 16] = [
            [0, 0, 0],
            [51, 51, 204],
            [204, 36, 36],
            [51, 204, 51],
            [204, 51, 204],
            [51, 204, 204],
            [204, 204, 51],
            [120, 120, 120],
            [69, 69, 69],
            [87, 87, 153],
            [153, 69, 69],
            [87, 153, 87],
            [153, 87, 153],
            [87, 153, 153],
            [153, 153, 87],
            [204, 204, 204],
        ];
        let mut palette = vec![[0, 0, 0, 255]; 256];
        for (i, c) in VT340.iter().enumerate() {
            palette[i] = [c[0], c[1], c[2], 255];
        }
        Sixel {
            palette,
            color: 0,
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            stride: 0,
            alloc_h: 0,
            pixels: Vec::new(),
            transparent_bg: p2 == 1,
            state: SixelState::Data,
            params: Vec::new(),
            failed: false,
        }
    }

    fn ensure(&mut self, w: usize, h: usize) -> bool {
        if w > self.stride || h > self.alloc_h {
            let need = (w.max(self.stride), h.max(self.alloc_h));
            if need.0.saturating_mul(need.1) > SIXEL_MAX_PIXELS {
                self.failed = true;
                return false;
            }
            // Double the growing dimension(s), falling back to the exact size at the cap.
            let mut nw = if w > self.stride { w.max(self.stride * 2).max(64) } else { self.stride };
            let mut nh = if h > self.alloc_h { h.max(self.alloc_h * 2).max(6) } else { self.alloc_h };
            if nw.saturating_mul(nh) > SIXEL_MAX_PIXELS {
                (nw, nh) = need;
            }
            let bg = if self.transparent_bg { [0, 0, 0, 0] } else { self.palette[0] };
            let mut px = vec![bg; nw * nh];
            for row in 0..self.alloc_h {
                px[row * nw..row * nw + self.stride]
                    .copy_from_slice(&self.pixels[row * self.stride..(row + 1) * self.stride]);
            }
            self.pixels = px;
            self.stride = nw;
            self.alloc_h = nh;
        }
        self.width = self.width.max(w);
        self.height = self.height.max(h);
        true
    }

    fn sixel(&mut self, b: u8, repeat: usize) {
        let bits = b - 0x3f;
        let repeat = repeat.clamp(1, 4096);
        if !self.ensure(self.x + repeat, self.y + 6) {
            return;
        }
        let color = self.palette[self.color];
        for bit in 0..6 {
            if bits & (1 << bit) != 0 {
                let row = (self.y + bit) * self.stride;
                for x in self.x..self.x + repeat {
                    self.pixels[row + x] = color;
                }
            }
        }
        self.x += repeat;
    }

    fn end_params(&mut self) {
        match self.state {
            SixelState::Color => {
                let p = &self.params;
                if let Some(&reg) = p.first() {
                    self.color = (reg as usize).min(255);
                    if p.len() >= 5 {
                        let (u, a, b, c) = (p[1], p[2].min(360), p[3].min(100), p[4].min(100));
                        let rgb = if u == 1 { hls(a, b, c) } else { [pct(a), pct(b), pct(c)] };
                        self.palette[self.color] = [rgb[0], rgb[1], rgb[2], 255];
                    }
                }
            }
            SixelState::Raster => {
                // "Pan;Pad;Ph;Pv: pre-size the image.
                if let (Some(&w), Some(&h)) = (self.params.get(2), self.params.get(3)) {
                    self.ensure(w as usize, h as usize);
                }
            }
            _ => {}
        }
        self.params.clear();
    }

    pub fn put(&mut self, b: u8) {
        if self.failed {
            return;
        }
        match (self.state, b) {
            (SixelState::Repeat | SixelState::Color | SixelState::Raster, b'0'..=b'9') => {
                if self.params.is_empty() {
                    self.params.push(0);
                }
                let last = self.params.last_mut().expect("non-empty");
                *last = last.saturating_mul(10).saturating_add((b - b'0') as u32);
            }
            (SixelState::Repeat | SixelState::Color | SixelState::Raster, b';') => self.params.push(0),
            (SixelState::Repeat, 0x3f..=0x7e) => {
                let n = self.params.first().copied().unwrap_or(1) as usize;
                self.params.clear();
                self.state = SixelState::Data;
                self.sixel(b, n);
            }
            _ => {
                if self.state != SixelState::Data {
                    self.end_params();
                    self.state = SixelState::Data;
                }
                match b {
                    0x3f..=0x7e => self.sixel(b, 1),
                    b'!' => self.state = SixelState::Repeat,
                    b'#' => self.state = SixelState::Color,
                    b'"' => self.state = SixelState::Raster,
                    b'$' => self.x = 0,
                    b'-' => {
                        self.x = 0;
                        self.y += 6;
                    }
                    _ => {}
                }
            }
        }
    }

    /// Finish and return (width, height, RGBA bytes), or `None` if empty or too large.
    pub fn finish(mut self) -> Option<(u32, u32, Vec<u8>)> {
        if self.state != SixelState::Data {
            self.end_params();
        }
        if self.failed || self.width == 0 || self.height == 0 {
            return None;
        }
        let mut bytes = Vec::with_capacity(self.width * self.height * 4);
        for row in 0..self.height {
            let start = row * self.stride;
            bytes.extend(self.pixels[start..start + self.width].iter().flatten());
        }
        Some((self.width as u32, self.height as u32, bytes))
    }
}

fn pct(v: u32) -> u8 {
    ((v.min(100) * 255 + 50) / 100) as u8
}

fn hls(h: u32, l: u32, s: u32) -> [u8; 3] {
    // Sixel HLS: hue 0 = blue, rotated 120° relative to the usual HSL.
    let (h, l, s) = (((h + 240) % 360) as f32, l as f32 / 100.0, s as f32 / 100.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let f = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    [f(r), f(g), f(b)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::base64_encode;

    fn kitty(g: &mut Graphics, s: &str) -> Outcome {
        let screen = Screen { top: 100, rows: 10, cursor: (0, 0), alt: false, cell: (10, 20) };
        let mut out = g.kitty(s.as_bytes(), &screen);
        if let Some(p) = &mut out.place {
            p.line = 100;
            g.place(*p);
        }
        out
    }

    fn text(o: Outcome) -> String {
        String::from_utf8(o.reply.unwrap_or_default()).unwrap()
    }

    fn cells(o: &Outcome) -> (u32, u32, usize, usize, Scale) {
        let p = o.place.unwrap();
        (p.image_id, p.placement_id, p.cols, p.rows, p.scale)
    }

    /// A stored image of `w` x `h` pixels.
    fn image(g: &mut Graphics, id: u32, w: u32, h: u32) {
        g.insert(id, w, h, ImageFormat::Rgb, vec![0; (w * h * 3) as usize]);
    }

    #[test]
    fn transmit_and_display_rgba() {
        let mut g = Graphics::default();
        let px = base64_encode(&[255u8; 2 * 2 * 4]);
        let out = kitty(&mut g, &format!("a=T,f=32,s=2,v=2,i=7;{px}"));
        assert_eq!(out.reply.as_deref(), Some(&b"\x1b_Gi=7;OK\x1b\\"[..]));
        assert_eq!(cells(&out), (7, 0, 1, 1, Scale::Natural));
        assert_eq!(g.images[&7].format, ImageFormat::Rgba);
    }

    #[test]
    fn chunked_transfer() {
        let mut g = Graphics::default();
        let px = base64_encode(&[1u8; 4 * 4 * 3]);
        let (a, b) = px.split_at(20);
        assert_eq!(kitty(&mut g, &format!("a=t,f=24,s=4,v=4,i=1,m=1;{a}")), Outcome::default());
        let out = kitty(&mut g, &format!("m=0;{b}"));
        assert!(out.reply.unwrap().ends_with(b";OK\x1b\\"));
        assert_eq!(g.images[&1].data.len(), 48);
    }

    #[test]
    fn query_does_not_store() {
        let mut g = Graphics::default();
        let px = base64_encode(&[0u8; 3]);
        let out = kitty(&mut g, &format!("a=q,f=24,s=1,v=1,i=31;{px}"));
        assert_eq!(out.reply.as_deref(), Some(&b"\x1b_Gi=31;OK\x1b\\"[..]));
        assert!(g.images.is_empty());
    }

    #[test]
    fn rejects_file_and_shm_media() {
        let mut g = Graphics::default();
        for t in ["f", "t", "s"] {
            let out = kitty(&mut g, &format!("a=T,t={t},f=100,i=2;{}", base64_encode(b"/etc/passwd")));
            assert!(String::from_utf8(out.reply.unwrap()).unwrap().contains("EBADF"));
        }
        assert!(g.images.is_empty());
    }

    #[test]
    fn validates_sizes_and_formats() {
        let mut g = Graphics::default();
        let short = base64_encode(&[0u8; 5]);
        let r = |o: Outcome| String::from_utf8(o.reply.unwrap()).unwrap();
        assert!(r(kitty(&mut g, &format!("a=t,f=32,s=2,v=2,i=1;{short}"))).contains("ENODATA"));
        assert!(r(kitty(&mut g, &format!("a=t,f=32,s=0,v=2,i=1;{short}"))).contains("EINVAL"));
        assert!(r(kitty(&mut g, &format!("a=t,f=100,i=1;{short}"))).contains("EBADPNG"));
        assert!(r(kitty(&mut g, "a=t,f=24,s=1,v=1,i=1;!!!!")).contains("EINVAL"));
        assert!(r(kitty(&mut g, &format!("a=t,f=32,s=99999,v=1,i=1;{short}"))).contains("EINVAL"));
    }

    #[test]
    fn quiet_modes() {
        let mut g = Graphics::default();
        let px = base64_encode(&[0u8; 3]);
        assert!(kitty(&mut g, &format!("a=t,f=24,s=1,v=1,i=1,q=1;{px}")).reply.is_none());
        assert!(kitty(&mut g, "a=t,f=24,s=1,v=1,i=1,q=1;AA").reply.is_some());
        assert!(kitty(&mut g, "a=t,f=24,s=1,v=1,i=1,q=2;AA").reply.is_none());
        // No id: never reply.
        assert!(kitty(&mut g, &format!("a=t,f=24,s=1,v=1;{px}")).reply.is_none());
    }

    #[test]
    fn chunked_transfer_is_capped() {
        let mut g = Graphics { max_image_bytes: 30, ..Default::default() };
        let chunk = "A".repeat(32);
        assert_eq!(kitty(&mut g, &format!("a=t,f=24,s=10,v=1,i=4,m=1;{chunk}")), Outcome::default());
        let out = kitty(&mut g, &format!("m=0;{chunk}"));
        assert!(String::from_utf8(out.reply.unwrap()).unwrap().contains("EFBIG"));
        assert!(g.images.is_empty());
    }

    #[test]
    fn png_header() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend_from_slice(&640u32.to_be_bytes());
        png.extend_from_slice(&480u32.to_be_bytes());
        assert_eq!(png_size(&png), Some((640, 480)));
        assert_eq!(png_size(b"not a png at all, sorry!"), None);
        let mut g = Graphics::default();
        let out = kitty(&mut g, &format!("a=T,f=100,i=3;{}", base64_encode(&png)));
        assert_eq!(cells(&out), (3, 0, 64, 24, Scale::Natural));
    }

    #[test]
    fn delete_and_put() {
        let mut g = Graphics::default();
        let px = base64_encode(&[0u8; 3]);
        kitty(&mut g, &format!("a=t,f=24,s=1,v=1,i=5;{px}"));
        assert_eq!(cells(&kitty(&mut g, "a=p,i=5,c=3,r=2")), (5, 0, 3, 2, Scale::Both));
        assert!(kitty(&mut g, "a=p,i=99").reply.unwrap().windows(6).any(|w| w == b"ENOENT"));
        kitty(&mut g, "a=d,d=I,i=5");
        assert!(g.images.is_empty());
    }

    #[test]
    fn compressed_data() {
        let mut g = Graphics::default();
        let pack = |d: &[u8]| base64_encode(&miniz_oxide::deflate::compress_to_vec_zlib(d, 6));
        let px = pack(&[7u8; 40 * 40 * 4]);
        assert!(text(kitty(&mut g, &format!("a=t,f=32,s=40,v=40,i=1,o=z;{px}"))).contains("OK"));
        assert_eq!(*g.images[&1].data, vec![7u8; 40 * 40 * 4]);
        // In chunks, as programs send it.
        let (a, b) = px.split_at(8);
        kitty(&mut g, &format!("a=t,f=32,s=40,v=40,i=2,o=z,m=1,q=2;{a}"));
        kitty(&mut g, &format!("m=0,q=2;{b}"));
        assert_eq!(g.images[&2].data.len(), 40 * 40 * 4);
        // A bomb: holds far more than the image it claims to be.
        let bomb = pack(&vec![0u8; 1 << 20]);
        assert!(text(kitty(&mut g, &format!("a=t,f=32,s=1,v=1,i=3,o=z;{bomb}"))).contains("EINVAL"));
        assert!(text(kitty(&mut g, "a=t,f=32,s=1,v=1,i=3,o=z;AAAA")).contains("EINVAL"));
        assert!(!g.images.contains_key(&3));
    }

    #[test]
    fn part_of_an_image() {
        let mut g = Graphics::default();
        image(&mut g, 1, 100, 80);
        let p = kitty(&mut g, "a=p,i=1,x=10,y=20,w=30,h=500,X=3,Y=99").place.unwrap();
        assert_eq!(p.crop, Crop { x: 10, y: 20, width: 30, height: 60 });
        assert_eq!((p.cols, p.rows, p.offset), (4, 4, (3, 19)));
        assert!(text(kitty(&mut g, "a=p,i=1,x=100")).contains("EINVAL"));
    }

    #[test]
    fn one_side_given_keeps_the_proportions() {
        let mut g = Graphics::default();
        image(&mut g, 1, 200, 100);
        let p = kitty(&mut g, "a=p,i=1,c=10").place.unwrap();
        assert_eq!((p.cols, p.rows, p.scale, p.size((10.0, 20.0))), (10, 3, Scale::Columns, (100.0, 50.0)));
        let p = kitty(&mut g, "a=p,i=1,r=10").place.unwrap();
        assert_eq!((p.cols, p.rows, p.scale, p.size((10.0, 20.0))), (40, 10, Scale::Rows, (400.0, 200.0)));
    }

    #[test]
    fn numbers_name_the_newest() {
        let mut g = Graphics::default();
        let a = text(kitty(&mut g, "a=t,f=24,s=1,v=1,I=13;AAAA"));
        let b = text(kitty(&mut g, "a=t,f=24,s=1,v=1,I=13;AAAA"));
        assert_ne!(a, b);
        assert!(b.starts_with("\x1b_Gi=") && b.ends_with(",I=13;OK\x1b\\"), "{b:?}");
        let newest = *g.order.last().unwrap();
        assert_eq!(cells(&kitty(&mut g, "a=p,I=13")).0, newest);
        kitty(&mut g, "a=d,d=N,I=13");
        assert!(!g.images.contains_key(&newest) && g.images.len() == 1);
        assert!(text(kitty(&mut g, "a=p,i=1,I=13")).contains("EINVAL"));
    }

    #[test]
    fn feature_queries() {
        let mut g = Graphics::default();
        let mut ask = |q: &str| text(kitty(&mut g, q));
        assert_eq!(ask("a=q,i=31,e=T,U=1,C=1"), "\x1b_Gi=31,e=T,U=1,C=1;OK\x1b\\");
        assert_eq!(ask("a=q,i=32,e=t,t=f,o=z"), "\x1b_Gi=32,e=t,o=z;OK\x1b\\");
        assert_eq!(ask("a=q,i=33,e=f,r=1"), "\x1b_Gi=33;OK\x1b\\");
        assert_eq!(ask("a=q,i=34,e=p,k=2,P=1,z=-1"), "\x1b_Gi=34,e=p,z=-1;OK\x1b\\");
    }

    #[test]
    fn deletions_reach_what_they_name() {
        // Image 1 at the first cell, z=1; image 2 below it, z=2; image 3 for placeholders.
        let setup = || {
            let mut g = Graphics::default();
            for id in 1..=3 {
                image(&mut g, id, 20, 20);
            }
            kitty(&mut g, "a=p,i=1,p=5,z=1");
            let mut p = kitty(&mut g, "a=p,i=2,z=2").place.unwrap();
            g.placements.pop();
            p.line = 103;
            g.place(p);
            assert!(kitty(&mut g, "a=p,i=3,U=1,c=2,r=1").place.is_none());
            g
        };
        let left = |what: &str| {
            let mut g = setup();
            kitty(&mut g, &format!("a=d,{what}"));
            let mut shown: Vec<u32> = g.placements.iter().map(|p| p.image_id).collect();
            shown.extend(g.virtuals.iter().map(|v| v.image_id));
            let mut stored: Vec<u32> = g.images.keys().copied().collect();
            stored.sort();
            (shown, stored)
        };
        assert_eq!(left("d=a"), (vec![3], vec![1, 2, 3]));
        assert_eq!(left("d=A"), (vec![3], vec![3]));
        assert_eq!(left("d=i,i=3"), (vec![1, 2], vec![1, 2, 3]));
        assert_eq!(left("d=I,i=3"), (vec![1, 2], vec![1, 2]));
        assert_eq!(left("d=I,i=1,p=9"), (vec![1, 2, 3], vec![1, 2, 3]));
        assert_eq!(left("d=I,i=1,p=5"), (vec![2, 3], vec![2, 3]));
        assert_eq!(left("d=c"), (vec![2, 3], vec![1, 2, 3]));
        assert_eq!(left("d=P,x=2,y=1"), (vec![2, 3], vec![2, 3]));
        assert_eq!(left("d=p,x=3,y=1"), (vec![1, 2, 3], vec![1, 2, 3]));
        assert_eq!(left("d=q,x=1,y=4,z=1"), (vec![1, 2, 3], vec![1, 2, 3]));
        assert_eq!(left("d=q,x=1,y=4,z=2"), (vec![1, 3], vec![1, 2, 3]));
        assert_eq!(left("d=x,x=1"), (vec![3], vec![1, 2, 3]));
        assert_eq!(left("d=y,y=4"), (vec![1, 3], vec![1, 2, 3]));
        assert_eq!(left("d=z,z=1"), (vec![2, 3], vec![1, 2, 3]));
        assert_eq!(left("d=R,x=2,y=3"), (vec![1], vec![1]));
    }

    #[test]
    fn commands_between_chunks() {
        let mut g = Graphics::default();
        image(&mut g, 9, 1, 1);
        kitty(&mut g, "a=t,f=24,s=2,v=1,i=1,m=1;AAAA");
        // Another command doesn't disturb the transfer...
        assert!(kitty(&mut g, "a=p,i=9").place.is_some());
        kitty(&mut g, "m=0;AAAA");
        assert!(g.images.contains_key(&1));
        // ...but a deletion ends it.
        kitty(&mut g, "a=t,f=24,s=2,v=1,i=2,m=1;AAAA");
        kitty(&mut g, "a=d");
        kitty(&mut g, "m=0;AAAA");
        assert!(!g.images.contains_key(&2));
    }

    #[test]
    fn sending_an_image_again_takes_the_old_one_off_the_screen() {
        let mut g = Graphics::default();
        kitty(&mut g, "a=T,f=24,s=1,v=1,i=1;AAAA");
        assert_eq!(g.placements.len(), 1);
        kitty(&mut g, "a=t,f=24,s=1,v=1,i=1;AAAA");
        assert!(g.placements.is_empty());
    }

    #[test]
    fn images_that_are_not_shown_go_first() {
        let mut g = Graphics { max_total_bytes: 1000, ..Default::default() };
        image(&mut g, 1, 10, 10);
        kitty(&mut g, "a=p,i=1");
        image(&mut g, 2, 10, 10);
        image(&mut g, 3, 10, 10);
        image(&mut g, 4, 10, 10);
        assert!(g.images.contains_key(&1) && !g.images.contains_key(&2));
    }

    #[test]
    fn diacritics() {
        assert_eq!(DIACRITICS.len(), 297);
        assert!(DIACRITICS.is_sorted());
        for (i, c) in DIACRITICS.iter().map(|c| char::from_u32(*c).unwrap()).enumerate() {
            assert_eq!(diacritic_value(c), Some(i as u32));
            assert_eq!(unicode_width::UnicodeWidthChar::width(c), Some(0), "{c:?}");
        }
        assert_eq!(diacritic_value('\u{301}'), None);
    }

    #[test]
    fn memory_cap_evicts_oldest() {
        let mut g = Graphics { max_total_bytes: 1000, ..Default::default() };
        for id in 1..=6 {
            g.insert(id, 1, 1, ImageFormat::Rgba, vec![0u8; 300]);
        }
        assert!(g.total_bytes() <= 1000);
        assert!(!g.images.contains_key(&1) && g.images.contains_key(&6));
    }

    #[test]
    fn sixel_decodes_colors_and_repeats() {
        let mut s = Sixel::new(1);
        // Register 1 = pure red (RGB percent), two full columns, newline, one column of register 2.
        for &b in b"#1;2;100;0;0#1!2~-#2;2;0;100;0~" {
            s.put(b);
        }
        let (w, h, px) = s.finish().unwrap();
        assert_eq!((w, h), (2, 12));
        assert_eq!(&px[0..4], &[255, 0, 0, 255]);
        assert_eq!(&px[4..8], &[255, 0, 0, 255]);
        let row6 = 6 * 2 * 4;
        assert_eq!(&px[row6..row6 + 4], &[0, 255, 0, 255]);
        // Transparent background where nothing was drawn.
        assert_eq!(&px[row6 + 4..row6 + 8], &[0, 0, 0, 0]);
    }

    #[test]
    fn sixel_without_raster_attributes_grows_and_crops() {
        let mut s = Sixel::new(1);
        for _ in 0..1000 {
            s.put(b'~');
        }
        s.put(b'-');
        s.put(b'@');
        let (w, h, px) = s.finish().unwrap();
        assert_eq!((w, h), (1000, 12));
        assert_eq!(px.len(), 1000 * 12 * 4);
    }

    #[test]
    fn oversized_sixel_is_rejected_without_allocating() {
        let mut s = Sixel::new(1);
        for &b in b"\"1;1;99999;99999~" {
            s.put(b);
        }
        assert!(s.finish().is_none());
        // Repeat counts are clamped too.
        let mut s = Sixel::new(1);
        for &b in b"!4294967295~" {
            s.put(b);
        }
        assert_eq!(s.finish().map(|(w, h, _)| (w, h)), Some((4096, 6)));
    }
}
