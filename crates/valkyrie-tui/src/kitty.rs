//! Pictures drawn by this TUI itself, with the Kitty graphics protocol (backlog #771,
//! DESIGN §8.4): asking the terminal whether it can, making a picture ready for it, and
//! the commands. What a session's own program draws doesn't come through here.

use anyhow::{Context, Result, bail};
use base64::Engine;
use image::imageops::FilterType;
use ratatui::layout::Rect;
use std::io::Cursor;

/// The question's id: an answer naming it is ours.
const ASK_ID: &str = "1986356271";

/// Asks for a one-pixel image to be checked, then for the terminal's attributes, which
/// every terminal answers: that one alone means it draws none.
pub(crate) fn ask() -> String {
    format!("\x1b_Gi={ASK_ID},s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c")
}

/// Takes the terminal's answers out of what's typed, so none reaches a session.
#[derive(Debug, Default)]
pub(crate) struct Answers {
    /// Questions whose last answer hasn't come.
    asked: u8,
    /// It said yes to the one being answered.
    yes: bool,
    /// An answer cut off by the read.
    held: Vec<u8>,
}

/// What a read holds from an ESC on.
enum Found {
    /// An answer this long, and whether it's the yes.
    Drawing(usize, bool),
    Attributes(usize),
    /// The start of one.
    Cut,
    Other,
}

impl Answers {
    pub(crate) fn asking(&mut self) {
        self.asked = self.asked.saturating_add(1);
    }

    /// What was typed, and whether the terminal draws if it has now said.
    pub(crate) fn take(&mut self, read: Vec<u8>) -> (Vec<u8>, Option<bool>) {
        if self.asked == 0 && self.held.is_empty() {
            return (read, None);
        }
        let mut bytes = std::mem::take(&mut self.held);
        bytes.extend(read);
        let (mut typed, mut said) = (Vec::with_capacity(bytes.len()), None);
        let mut i = 0;
        while i < bytes.len() {
            let found = match self.asked > 0 && bytes[i] == 0x1b {
                true => look(&bytes[i..]),
                false => Found::Other,
            };
            match found {
                Found::Drawing(len, yes) => {
                    self.yes |= yes;
                    i += len;
                }
                Found::Attributes(len) => {
                    said = Some(std::mem::take(&mut self.yes));
                    self.asked -= 1;
                    i += len;
                }
                Found::Cut => {
                    self.held = bytes.split_off(i);
                    break;
                }
                Found::Other => {
                    typed.push(bytes[i]);
                    i += 1;
                }
            }
        }
        (typed, said)
    }
}

fn look(from: &[u8]) -> Found {
    // Longer than any answer: not one, so never held back.
    const LONGEST: usize = 256;
    if let Some(rest) = from.strip_prefix(b"\x1b_G") {
        let Some(end) = rest.windows(2).position(|w| w == b"\x1b\\") else {
            return match from.len() < LONGEST {
                true => Found::Cut,
                false => Found::Other,
            };
        };
        let said = String::from_utf8_lossy(&rest[..end]);
        let (keys, word) = said.split_once(';').unwrap_or((&said, ""));
        let ours = keys
            .split(',')
            .any(|k| k.strip_prefix("i=") == Some(ASK_ID));
        return match ours {
            true => Found::Drawing(3 + end + 2, word == "OK"),
            false => Found::Other,
        };
    }
    if let Some(rest) = from.strip_prefix(b"\x1b[?") {
        let digits = |b: &u8| b.is_ascii_digit() || *b == b';';
        let end = rest.iter().position(|b| !digits(b));
        return match end {
            Some(end) if rest[end] == b'c' => Found::Attributes(3 + end + 1),
            None if from.len() < LONGEST => Found::Cut,
            _ => Found::Other,
        };
    }
    // Not a lone ESC or `ESC [`: that's a key, which can't wait for the next read.
    match from == b"\x1b_" {
        true => Found::Cut,
        false => Found::Other,
    }
}

/// A picture as the terminal takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ready {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// The picture's own size, which it may have been too big to keep.
    pub own: (u32, u32),
}

/// Terminals refuse a side longer than this.
const MAX_SIDE: u32 = 10_000;
/// One transmission through a session's daemon holds 12 MiB, in base64.
const MAX_PNG: usize = 8 << 20;
/// What decoding one may take: an agent's file could claim any size.
const MAX_DECODED: u64 = 512 << 20;

/// `bytes`, a png, jpeg, webp or gif (its first frame), no larger than `within` pixels.
/// Slow for a large one: not on the key loop.
pub(crate) fn ready(bytes: &[u8], within: Option<(u32, u32)>) -> Result<Ready> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODED);
    reader.limits(limits);
    let mut picture = reader.decode().context("can't read the picture")?;
    let own = (picture.width(), picture.height());
    let (w, h) = within.unwrap_or((MAX_SIDE, MAX_SIDE));
    let (w, h) = (w.clamp(1, MAX_SIDE), h.clamp(1, MAX_SIDE));
    if own.0 > w || own.1 > h {
        picture = picture.resize(w, h, FilterType::Triangle);
    }
    loop {
        let mut png = Vec::new();
        picture.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)?;
        let (width, height) = (picture.width(), picture.height());
        if png.len() <= MAX_PNG {
            return Ok(Ready {
                png,
                width,
                height,
                own,
            });
        }
        if width.min(height) < 8 {
            bail!("the picture is too big to draw");
        }
        picture = picture.resize(width * 3 / 4, height * 3 / 4, FilterType::Triangle);
    }
}

/// Hands the terminal picture `id`, in the pieces the protocol asks for. Nothing shows
/// until it's placed.
pub(crate) fn send(id: u32, png: &[u8]) -> String {
    let data = base64::engine::general_purpose::STANDARD.encode(png);
    let mut out = String::with_capacity(data.len() + data.len() / 200 + 64);
    let mut rest = data.as_str();
    let mut first = true;
    while first || !rest.is_empty() {
        let (now, later) = rest.split_at(rest.len().min(4096));
        let more = u8::from(!later.is_empty());
        out.push_str(&match first {
            true => format!("\x1b_Ga=t,f=100,t=d,i={id},q=2,m={more};"),
            false => format!("\x1b_Gm={more};"),
        });
        out.push_str(now);
        out.push_str("\x1b\\");
        (rest, first) = (later, false);
    }
    out
}

/// Which part of a picture shows, in its pixels, and over which cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Place {
    pub on: Rect,
    pub from: (u32, u32),
    pub size: (u32, u32),
    /// Pixel for pixel, not stretched to the cells.
    pub exact: bool,
}

/// The whole of a `size` picture in `area`, never larger than it is. `cell` is one
/// cell in pixels.
pub(crate) fn whole(size: (u32, u32), area: Rect, cell: (u16, u16)) -> Place {
    let (cw, ch) = (f64::from(cell.0.max(1)), f64::from(cell.1.max(1)));
    let (w, h) = (f64::from(size.0.max(1)), f64::from(size.1.max(1)));
    let scale = (f64::from(area.width) * cw / w)
        .min(f64::from(area.height) * ch / h)
        .min(1.0);
    let cells =
        |px: f64, one: f64, most: u16| ((px * scale / one).round() as u16).clamp(1, most.max(1));
    Place {
        on: Rect {
            width: cells(w, cw, area.width),
            height: cells(h, ch, area.height),
            ..area
        },
        from: (0, 0),
        size,
        exact: false,
    }
}

/// As much of a `size` picture as `area` holds at one pixel to a pixel, from `at` on,
/// which stops at its edges.
pub(crate) fn part(size: (u32, u32), area: Rect, cell: (u16, u16), at: (u32, u32)) -> Place {
    let side = |px: u32, cells: u16, one: u16, at: u32| {
        let one = u32::from(one.max(1));
        let shown = px.min(u32::from(cells) * one).max(1);
        let on = shown.div_ceil(one).min(u32::from(cells)) as u16;
        (shown, on, at.min(px.saturating_sub(shown)))
    };
    let (w, width, x) = side(size.0, area.width, cell.0, at.0);
    let (h, height, y) = side(size.1, area.height, cell.1, at.1);
    Place {
        on: Rect {
            width,
            height,
            ..area
        },
        from: (x, y),
        size: (w, h),
        exact: true,
    }
}

/// Shows picture `id` at `place`, in place of where it was, with the cursor left alone.
pub(crate) fn place(id: u32, place: &Place) -> String {
    let Place { on, from, size, .. } = place;
    let cells = match place.exact {
        true => String::new(),
        false => format!("c={},r={},", on.width, on.height),
    };
    // Over what a program in the session drew.
    format!(
        "\x1b7\x1b[{};{}H\x1b_Ga=p,i={id},p=1,z=1,{cells}x={},y={},w={},h={},C=1,q=2\x1b\\\x1b8",
        on.y + 1,
        on.x + 1,
        from.0,
        from.1,
        size.0,
        size.1,
    )
}

/// Takes picture `id` off the screen; `forget` drops its data too.
pub(crate) fn clear(id: u32, forget: bool) -> String {
    let how = if forget { 'I' } else { 'i' };
    format!("\x1b_Ga=d,d={how},i={id},q=2\x1b\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked() -> Answers {
        let mut a = Answers::default();
        a.asking();
        a
    }

    fn yes() -> Vec<u8> {
        format!("\x1b_Gi={ASK_ID};OK\x1b\\").into_bytes()
    }

    #[test]
    fn a_terminals_answers_arent_typed() {
        let read = [b"a".to_vec(), yes(), b"b\x1b[?62;4cc".to_vec()].concat();
        let mut a = asked();
        assert_eq!(a.take(read.clone()), (b"abc".to_vec(), Some(true)));
        // Every place the read can be cut, but after a lone ESC or `ESC [`, a key's.
        for cut in 1..read.len() {
            if read[..cut].ends_with(b"\x1b") || read[..cut].ends_with(b"\x1b[") {
                continue;
            }
            let mut a = asked();
            let (mut typed, one) = a.take(read[..cut].to_vec());
            let (rest, two) = a.take(read[cut..].to_vec());
            typed.extend(rest);
            assert_eq!((typed, one.or(two)), (b"abc".to_vec(), Some(true)), "{cut}");
        }
    }

    #[test]
    fn one_that_draws_none_says_only_what_it_is() {
        let mut a = asked();
        assert_eq!(a.take(b"\x1b[?6c".to_vec()), (vec![], Some(false)));
        // Refusing the picture isn't a yes.
        let mut a = asked();
        let no = format!("\x1b_Gi={ASK_ID};EINVAL:x\x1b\\\x1b[?6c");
        assert_eq!(a.take(no.into_bytes()), (vec![], Some(false)));
    }

    #[test]
    fn keys_go_through_as_they_are() {
        for keys in [
            &b"\x1b"[..],
            b"\x1b[A",
            b"\x1b[",
            b"\x1b[?1u",
            b"j\x1b_Gi=3;OK\x1b\\",
        ] {
            assert_eq!(
                asked().take(keys.to_vec()),
                (keys.to_vec(), None),
                "{keys:?}"
            );
        }
        // Nothing asked, nothing looked for.
        let read = b"\x1b[?6c".to_vec();
        assert_eq!(Answers::default().take(read.clone()), (read, None));
    }

    fn encoded(w: u32, h: u32, format: image::ImageFormat) -> Vec<u8> {
        let mut out = Vec::new();
        image::DynamicImage::new_rgb8(w, h)
            .write_to(&mut Cursor::new(&mut out), format)
            .unwrap();
        out
    }

    #[test]
    fn every_kind_kept_is_made_a_png_that_fits() {
        use image::ImageFormat::{Gif, Jpeg, Png, WebP};
        for format in [Png, Jpeg, WebP, Gif] {
            let r = ready(&encoded(300, 100, format), Some((150, 150))).unwrap();
            assert!(r.png.starts_with(b"\x89PNG"), "{format:?}");
            assert_eq!((r.width, r.height, r.own), (150, 50, (300, 100)));
        }
        let small = ready(&encoded(20, 10, Png), Some((150, 150))).unwrap();
        assert_eq!((small.width, small.height), (20, 10), "never enlarged");
        assert!(ready(b"\x89PNG\r\n\x1a\nrest", None).is_err());
        // A header that claims more than there's room for.
        let mut bomb = encoded(1, 1, Png);
        bomb[16..24].copy_from_slice(&[0, 1, 0, 0, 0, 1, 0, 0]);
        assert!(ready(&bomb, None).is_err());
    }

    #[test]
    fn a_picture_goes_in_pieces_a_terminal_takes() {
        let png: Vec<u8> = (0..9000u32).map(|i| i as u8).collect();
        let sent = send(7, &png);
        let pieces: Vec<&str> = sent.split_terminator("\x1b\\").collect();
        assert_eq!(pieces.len(), 3);
        assert!(pieces[0].starts_with("\x1b_Ga=t,f=100,t=d,i=7,q=2,m=1;"));
        assert!(pieces[1].starts_with("\x1b_Gm=1;") && pieces[2].starts_with("\x1b_Gm=0;"));
        let data: String = pieces
            .iter()
            .map(|p| p.split_once(';').unwrap().1)
            .inspect(|d| assert!(d.len() <= 4096))
            .collect();
        let back = base64::engine::general_purpose::STANDARD.decode(data);
        assert_eq!(back.unwrap(), png);
    }

    #[test]
    fn it_fits_whole_or_shows_a_part_at_full_size() {
        let area = Rect::new(5, 2, 40, 20);
        // 400 by 400 pixels of room.
        let wide = whole((800, 400), area, (10, 20));
        assert_eq!(wide.on, Rect::new(5, 2, 40, 10));
        assert_eq!(whole((100, 40), area, (10, 20)).on, Rect::new(5, 2, 10, 2));
        let p = part((800, 300), area, (10, 20), (9999, 50));
        assert_eq!((p.on.width, p.on.height), (40, 15));
        assert_eq!((p.from, p.size), ((400, 0), (400, 300)));
        assert!(place(7, &p).contains("\x1b[3;6H\x1b_Ga=p,i=7,p=1,z=1,x=400,y=0,w=400,h=300,"));
        assert!(place(7, &wide).contains(",z=1,c=40,r=10,x=0,y=0,w=800,h=400,"));
    }
}
