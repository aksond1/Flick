//! QR codes and barcodes through the `zbarimg` command (package `zbar`).

use anyhow::{Context, Result, bail};
use gtk::glib;
use std::{
    io::{ErrorKind, Write},
    process::{Command, Stdio},
};

/// The contents of the codes in a PNG, top to bottom and left to right, or
/// `None` when `zbarimg` is not installed.
pub fn scan(png: &[u8]) -> Result<Option<Vec<String>>> {
    // DataBar is not met on screens, and its decoder floods stderr on text.
    let child = Command::new("zbarimg")
        .args(["--xml", "-q", "--nodbus"])
        .args(["-Sdatabar.disable", "-Sdatabar-exp.disable", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match child {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        r => r.context("cannot start zbarimg")?,
    };
    let mut stdin = child.stdin.take().unwrap();
    let png = png.to_vec();
    let writer = std::thread::spawn(move || stdin.write_all(&png));
    let out = child.wait_with_output()?;
    let _ = writer.join();
    // 4 means no code was found.
    match out.status.code() {
        Some(0) => Ok(Some(parse(&String::from_utf8_lossy(&out.stdout)))),
        Some(4) => Ok(Some(Vec::new())),
        _ => bail!("zbarimg failed ({})", out.status),
    }
}

/// Reads the symbols of zbarimg's XML. Data that is not plain text comes as
/// base64 with a newline on each side.
fn parse(xml: &str) -> Vec<String> {
    let mut found: Vec<(Bounds, String)> = Vec::new();
    for symbol in xml.split("<symbol ").skip(1) {
        let Some(data) = between(symbol, "<data", "</data>") else {
            continue;
        };
        let (attrs, body) = data.split_once('>').unwrap_or(("", data));
        let Some(body) = between(body, "<![CDATA[", "]]>") else {
            continue;
        };
        let text = if attrs.contains("format='base64'") {
            let bytes = glib::base64_decode(body.trim());
            String::from_utf8_lossy(&bytes).into_owned()
        } else {
            body.to_owned()
        };
        found.push((bounds(symbol), text));
    }
    reading_order(found)
}

/// Smallest x, smallest y and largest y of a symbol's polygon.
type Bounds = (i32, i32, i32);

/// Codes whose vertical extents overlap form a row, read left to right; rows
/// go top to bottom. Sorting by the top alone put codes side by side in the
/// order of a pixel or two.
fn reading_order(mut found: Vec<(Bounds, String)>) -> Vec<String> {
    found.sort_by_key(|&((_, top, _), _)| top);
    let mut rows: Vec<(i32, Vec<(Bounds, String)>)> = Vec::new();
    for code in found {
        let (_, top, bottom) = code.0;
        match rows.last_mut() {
            Some((end, row)) if top < *end => {
                *end = (*end).max(bottom);
                row.push(code);
            }
            _ => rows.push((bottom, vec![code])),
        }
    }
    rows.into_iter()
        .flat_map(|(_, mut row)| {
            row.sort_by_key(|&((left, _, _), _)| left);
            row.into_iter().map(|(_, t)| t)
        })
        .collect()
}

fn between<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let from = s.find(start)? + start.len();
    let to = s[from..].find(end)? + from;
    Some(&s[from..to])
}

fn bounds(symbol: &str) -> Bounds {
    let points = between(symbol, "points='", "'").unwrap_or("");
    points
        .split_whitespace()
        .filter_map(|p| {
            let (x, y) = p.split_once(',')?;
            Some((x.parse::<i32>().ok()?, y.parse::<i32>().ok()?))
        })
        .fold((i32::MAX, i32::MAX, i32::MIN), |(l, t, b), (x, y)| {
            (l.min(x), t.min(y), b.max(y))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_symbols_in_reading_order() {
        let xml = "<barcodes xmlns='http://zbar.sourceforge.net/2008/barcode'>
<source href='-'>
<index num='0'>
<symbol type='QR-Code' quality='1' orientation='UP'><polygon points='+143,+11 +143,+99 +231,+99 +231,+11'/><data format='base64' length='37'><![CDATA[
0JTRgNGD0LPQuNC5INC60L7QtArQtNCy0LAg0YDRj9C00LrQuA==
]]></data></symbol>
<symbol type='QR-Code' quality='1' orientation='UP'><polygon points='+17,+17 +16,+115 +116,+116 +115,+16'/><data><![CDATA[plain ascii text]]></data></symbol>
<symbol type='EAN-13' quality='399' orientation='UP' configs='EMIT_CHECK'><polygon points='+424,+200 +44,+201'/><data><![CDATA[5901234123457]]></data></symbol>
</index>
</source>
</barcodes>";
        assert_eq!(
            parse(xml),
            ["plain ascii text", "Другий код\nдва рядки", "5901234123457"]
        );
    }

    #[test]
    fn nothing_found() {
        assert!(parse("<barcodes>\n</barcodes>").is_empty());
    }
}
