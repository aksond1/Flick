//! Text recognition through the `tesseract` command.

use super::codes;
use crate::capture::Frame;
use anyhow::{Context, Result, bail};
use std::{
    io::{ErrorKind, Write},
    process::{Command, Stdio},
};

/// Tesseract reads text best with letters about 30 pixels high; screen text at
/// scale 1 is a third of that, so pictures are enlarged up to this many times,
/// less for big ones to keep recognition quick. 2x still misread small
/// Cyrillic ("HaTUCHITL" for "натисніть" at 12 px); 3x did not.
fn enlargement(frame: &Frame) -> u32 {
    match frame.width.max(frame.height) {
        0..=1200 => 3,
        1201..=2400 => 2,
        _ => 1,
    }
}

/// The contents of the QR codes and barcodes in `frame`, one per line, or
/// its text when there are none (or `zbarimg` is missing).
pub fn read(frame: &Frame) -> Result<String> {
    if let Some(found) = codes::scan(&gray_png(frame, 1)?)?
        && !found.is_empty()
    {
        return Ok(found.join("\n"));
    }
    recognize(frame)
}

/// Recognizes the text in `frame` with every installed language.
pub fn recognize(frame: &Frame) -> Result<String> {
    let langs = languages()?;
    let png = gray_png(frame, enlargement(frame))?;
    let mut child = Command::new("tesseract")
        .args(["stdin", "stdout", "-l", &langs, "--psm", "3"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("cannot start tesseract")?;
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || stdin.write_all(&png));
    let out = child.wait_with_output()?;
    let _ = writer.join();
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("tesseract failed ({}): {}", out.status, err.trim());
    }
    Ok(tidy(&String::from_utf8_lossy(&out.stdout)))
}

/// Installed languages joined for `-l`, without the script detection data.
fn languages() -> Result<String> {
    let out = match Command::new("tesseract").arg("--list-langs").output() {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            bail!(
                "text recognition needs tesseract and its language data (e.g. tesseract-data-eng)"
            )
        }
        r => r.context("cannot start tesseract")?,
    };
    let list = String::from_utf8_lossy(&out.stdout);
    let langs = parse_languages(&list);
    if langs.is_empty() {
        bail!("no tesseract languages are installed (e.g. tesseract-data-eng)");
    }
    Ok(langs.join("+"))
}

fn parse_languages(list: &str) -> Vec<&str> {
    list.lines()
        .skip_while(|l| !l.starts_with("List of available languages"))
        .skip(1)
        .map(str::trim)
        .filter(|l| !l.is_empty() && !["osd", "equ"].contains(l))
        .collect()
}

/// Drops the page break tesseract ends with, trailing spaces and runs of
/// empty lines, and fixes Cyrillic words read as Latin (`fix_scripts`).
fn tidy(text: &str) -> String {
    let mut out = String::new();
    let mut blank = false;
    for line in text
        .lines()
        .map(|l| l.trim_end_matches(['\x0c', ' ', '\t']))
    {
        if line.trim().is_empty() {
            blank = !out.is_empty();
            continue;
        }
        if blank {
            out.push('\n');
            blank = false;
        }
        out.push_str(&fix_scripts(line));
        out.push('\n');
    }
    out.truncate(out.trim_end().len());
    out
}

/// Latin letters that look like Cyrillic ones, with those (lowercase).
const LOOKALIKES: &[(char, char)] = &[
    ('a', 'а'),
    ('b', 'в'), // only as uppercase B
    ('c', 'с'),
    ('e', 'е'),
    ('h', 'н'), // only as uppercase H
    ('i', 'і'),
    ('k', 'к'),
    ('m', 'м'),
    ('n', 'п'), // only as uppercase N
    ('o', 'о'),
    ('p', 'р'),
    ('t', 'т'), // only as uppercase T
    ('x', 'х'),
    ('y', 'у'),
];

fn lookalike(c: char) -> Option<char> {
    if matches!(c, 'b' | 'h' | 'n' | 't') {
        return None;
    }
    let lower = c.to_ascii_lowercase();
    LOOKALIKES
        .iter()
        .find(|(l, _)| *l == lower)
        .map(|&(_, cyr)| cyr)
}

#[derive(Clone, Copy, PartialEq)]
enum Script {
    None,
    Latin,
    Cyrillic,
    /// Only Latin letters that look like Cyrillic ones.
    Either,
}

fn script(word: &str) -> Script {
    let mut letters = word.chars().filter(|c| c.is_alphabetic()).peekable();
    if letters.peek().is_none() {
        return Script::None;
    }
    let mut either = true;
    for c in letters {
        if ('\u{400}'..='\u{52f}').contains(&c) {
            return Script::Cyrillic;
        }
        either &= lookalike(c).is_some();
    }
    if either {
        Script::Either
    } else {
        Script::Latin
    }
}

/// With `eng+ukr` tesseract reads Cyrillic words made only of letters that
/// have Latin twins as Latin ("тексту" as "TekcTy", "в" as "B"). Such a word
/// becomes Cyrillic when Cyrillic surrounds it, or when one neighbor is
/// Cyrillic and the word looks Cyrillic itself: a single letter other than
/// "a" or "I", a capital after a small letter or several capitals with small
/// letters (small т, н, в, м, к, п come out as T, H, B, M, K, N). A capital A, C, E, I, O, P, X or Y inside a sentence is a
/// real capital, since the small Cyrillic twins are small, so "Copy" stays.
/// Lines without Cyrillic stay as they are.
fn fix_scripts(line: &str) -> String {
    let words: Vec<&str> = line.split(' ').collect();
    let mut scripts: Vec<Script> = words.iter().map(|w| script(w)).collect();
    if !scripts.contains(&Script::Cyrillic) {
        return line.to_owned();
    }
    let decided = |s: &[Script]| {
        s.iter()
            .copied()
            .find(|s| matches!(s, Script::Latin | Script::Cyrillic))
    };
    let mut out = Vec::with_capacity(words.len());
    for (i, word) in words.iter().enumerate() {
        if scripts[i] != Script::Either {
            out.push(word.to_string());
            continue;
        }
        let left = decided(&scripts[..i].iter().rev().copied().collect::<Vec<_>>());
        let right = decided(&scripts[i + 1..]);
        let cyr = |s| s == Some(Script::Cyrillic);
        let letters: Vec<char> = word.chars().filter(|c| c.is_alphabetic()).collect();
        let upper = |c: &char| c.is_uppercase();
        let shaped = (letters.len() == 1 && !matches!(letters[0], 'a' | 'I'))
            || letters
                .windows(2)
                .any(|p| p[0].is_lowercase() && p[1].is_uppercase())
            || letters.iter().filter(|c| upper(c)).count() > 1 && !letters.iter().all(upper);
        let starts = out
            .iter()
            .rev()
            .find(|w: &&String| !w.is_empty())
            .is_none_or(|w| w.ends_with(['.', '!', '?']));
        let capital = !starts && "ACEIOPXY".contains(letters[0]);
        let convert = !capital
            && (cyr(left) || cyr(right))
            && ((left.is_none() || cyr(left)) && (right.is_none() || cyr(right)) || shaped);
        if !convert {
            out.push(word.to_string());
            continue;
        }
        scripts[i] = Script::Cyrillic;
        let caps = letters.len() > 1 && letters.iter().all(|c| c.is_uppercase());
        let mut first = true;
        let converted: String = word
            .chars()
            .map(|c| {
                let Some(cyr) = lookalike(c) else { return c };
                let upper = caps || (first && starts && c.is_uppercase());
                first = false;
                if upper {
                    cyr.to_uppercase().next().unwrap()
                } else {
                    cyr
                }
            })
            .collect();
        out.push(converted);
    }
    out.join(" ")
}

/// A grayscale PNG enlarged `factor` times with bilinear filtering.
fn gray_png(frame: &Frame, factor: u32) -> Result<Vec<u8>> {
    let (w, h) = (frame.width as usize, frame.height as usize);
    let gray: Vec<f32> = frame
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| 0.114 * p[0] as f32 + 0.587 * p[1] as f32 + 0.299 * p[2] as f32)
        .collect();
    let (ow, oh) = (w * factor as usize, h * factor as usize);
    let f = factor as f32;
    let mut pixels = Vec::with_capacity(ow * oh);
    for y in 0..oh {
        let sy = ((y as f32 + 0.5) / f - 0.5).clamp(0.0, (h - 1) as f32);
        let (y0, ty) = (sy as usize, sy.fract());
        let y1 = (y0 + 1).min(h - 1);
        for x in 0..ow {
            let sx = ((x as f32 + 0.5) / f - 0.5).clamp(0.0, (w - 1) as f32);
            let (x0, tx) = (sx as usize, sx.fract());
            let x1 = (x0 + 1).min(w - 1);
            let top = gray[y0 * w + x0] * (1.0 - tx) + gray[y0 * w + x1] * tx;
            let bottom = gray[y1 * w + x0] * (1.0 - tx) + gray[y1 * w + x1] * tx;
            pixels.push((top * (1.0 - ty) + bottom * ty).round() as u8);
        }
    }
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, ow as u32, oh as u32);
    enc.set_color(png::ColorType::Grayscale);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(&pixels)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_skip_osd() {
        let list = "List of available languages in \"/usr/share/tessdata/\" (4):\neng\nosd\nukr\n";
        assert_eq!(parse_languages(list), ["eng", "ukr"]);
    }

    #[test]
    fn tidy_text() {
        assert_eq!(tidy("\n Привіт  \n\n\n\nworld\n\x0c"), " Привіт\n\nworld");
        assert_eq!(tidy(" \n\x0c"), "");
    }

    #[test]
    fn cyrillic_lookalikes() {
        assert_eq!(
            fix_scripts("Розпізнавання TekcTy B Flick."),
            "Розпізнавання тексту в Flick."
        );
        assert_eq!(
            fix_scripts("TemHa Tema -- кнопка Copy text."),
            "Темна тема -- кнопка Copy text."
        );
        assert_eq!(fix_scripts("Він сказав: TAK."), "Він сказав: ТАК.");
        assert_eq!(fix_scripts("Mac OK a I"), "Mac OK a I");
        assert_eq!(fix_scripts("Натисніть Copy text"), "Натисніть Copy text");
        assert_eq!(fix_scripts("Пише Hello world"), "Пише Hello world");
        assert_eq!(
            fix_scripts("меню Ta натисніть кнопку Copy B панелі."),
            "меню та натисніть кнопку Copy в панелі."
        );
        assert_eq!(
            fix_scripts("Натисніть KHONKy Copy text у панелі."),
            "Натисніть кнопку Copy text у панелі."
        );
    }

    #[test]
    fn enlarged_gray() {
        let frame = Frame {
            width: 2,
            height: 1,
            data: vec![0, 0, 0, 0, 255, 255, 255, 0],
        };
        let png = gray_png(&frame, 2).unwrap();
        assert_eq!(enlargement(&frame), 3);
        let decoder = png::Decoder::new(std::io::Cursor::new(png));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (4, 2));
        assert_eq!(&buf[..4], [0, 64, 191, 255]);
    }
}
