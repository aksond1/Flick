//! Annotations on the frozen frame. Coordinates and sizes are frame pixels, so
//! the screen and the exported image are drawn by the same code.
use super::color::Color;
use crate::capture::Frame;
use anyhow::{Context as _, Result};
use gtk::{cairo, pango};

#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    Stroke {
        points: Vec<(f64, f64)>,
        width: f64,
        color: Color,
    },
    Text {
        /// Top left corner.
        at: (f64, f64),
        text: String,
        family: String,
        size: f64,
        color: Color,
    },
    /// Hides everything before it; being an operation, it can be undone.
    Clear,
    /// Puts `with` in place of the operation at index `target`, or removes it
    /// when `None`; how a text is changed after it was written, undoably.
    Replace {
        target: usize,
        with: Option<Box<Op>>,
    },
}

impl Op {
    fn translate(&mut self, dx: f64, dy: f64) {
        match self {
            Op::Stroke { points, .. } => {
                for p in points {
                    *p = (p.0 + dx, p.1 + dy);
                }
            }
            Op::Text { at, .. } => *at = (at.0 + dx, at.1 + dy),
            Op::Replace { with: Some(op), .. } => op.translate(dx, dy),
            Op::Replace { with: None, .. } | Op::Clear => {}
        }
    }
}

#[derive(Debug, Default)]
pub struct Document {
    ops: Vec<Op>,
    undone: Vec<Op>,
    /// Grows with every change, so a picture of the document can be reused.
    revision: u64,
    /// The sum of all translations; a picture made before one is only shifted.
    moved: (f64, f64),
    /// Not drawn while it is being changed.
    hidden: Option<usize>,
}

impl Document {
    pub fn push(&mut self, op: Op) {
        self.ops.push(op);
        self.undone.clear();
        self.revision += 1;
    }

    pub fn undo(&mut self) {
        self.undone.extend(self.ops.pop());
        self.revision += 1;
    }

    pub fn redo(&mut self) {
        self.ops.extend(self.undone.pop());
        self.revision += 1;
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Moves every annotation, also those that undo or redo bring back, so
    /// they follow a moved region. Not a change of its own: it cannot be undone.
    pub fn translate(&mut self, dx: f64, dy: f64) {
        for op in self.ops.iter_mut().chain(&mut self.undone) {
            op.translate(dx, dy);
        }
        self.moved = (self.moved.0 + dx, self.moved.1 + dy);
    }

    pub fn moved(&self) -> (f64, f64) {
        self.moved
    }

    pub fn clear(&mut self) {
        if !self.is_blank() {
            self.push(Op::Clear);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.ops.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    pub fn is_blank(&self) -> bool {
        self.drawn().is_empty()
    }

    /// Hides the operation at `index` until called again with `None`.
    pub fn hide(&mut self, index: Option<usize>) {
        if self.hidden != index {
            self.hidden = index;
            self.revision += 1;
        }
    }

    /// What is on the picture, bottom first, each with the index that a
    /// replacement targets.
    fn drawn(&self) -> Vec<(usize, &Op)> {
        let start = self
            .ops
            .iter()
            .rposition(|o| *o == Op::Clear)
            .map_or(0, |i| i + 1);
        let replaced: Vec<usize> = self
            .ops
            .iter()
            .filter_map(|o| match o {
                Op::Replace { target, .. } => Some(*target),
                _ => None,
            })
            .chain(self.hidden)
            .collect();
        self.ops
            .iter()
            .enumerate()
            .skip(start)
            .filter(|(i, _)| !replaced.contains(i))
            .filter_map(|(i, o)| match o {
                Op::Replace { with, .. } => with.as_deref().map(|w| (i, w)),
                Op::Clear => None,
                _ => Some((i, o)),
            })
            .collect()
    }

    /// The topmost text whose box contains `p`, with its index.
    pub fn text_at(&self, p: (f64, f64)) -> Option<(usize, Op)> {
        self.drawn()
            .into_iter()
            .rev()
            .find(|(_, o)| {
                let Op::Text {
                    at,
                    text,
                    family,
                    size,
                    ..
                } = o
                else {
                    return false;
                };
                let (w, h) = text_size(text, family, *size);
                // A little slack makes short texts easier to hit.
                let pad = size / 4.0;
                p.0 >= at.0 - pad
                    && p.1 >= at.1 - pad
                    && p.0 <= at.0 + w + pad
                    && p.1 <= at.1 + h + pad
            })
            .map(|(i, o)| (i, o.clone()))
    }

    pub fn render(&self, cr: &cairo::Context) -> Result<(), cairo::Error> {
        self.drawn().iter().try_for_each(|(_, o)| draw(cr, o))
    }

    /// `frame` is a cutout whose top left corner is at `origin`.
    pub fn flatten(&self, frame: Frame, origin: (i32, i32)) -> Result<Frame> {
        if self.is_blank() {
            return Ok(frame);
        }
        let (width, height) = (frame.width, frame.height);
        // Little-endian RGB24 is exactly our BGRX.
        let mut surface = cairo::ImageSurface::create_for_data(
            frame.data,
            cairo::Format::Rgb24,
            width as i32,
            height as i32,
            width as i32 * 4,
        )?;
        {
            let cr = cairo::Context::new(&surface)?;
            cr.translate(-f64::from(origin.0), -f64::from(origin.1));
            self.render(&cr)?;
        }
        surface.flush();
        let data = surface.data().context("image is still in use")?.to_vec();
        Ok(Frame {
            width,
            height,
            data,
        })
    }
}

/// `size` is in pixels.
pub fn font(family: &str, size: f64) -> pango::FontDescription {
    let mut font = pango::FontDescription::new();
    font.set_family(family);
    font.set_absolute_size(size * f64::from(pango::SCALE));
    font
}

/// Width and height of a text as `draw` lays it out.
fn text_size(text: &str, family: &str, size: f64) -> (f64, f64) {
    let measure = || -> Result<(f64, f64), cairo::Error> {
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 1, 1)?;
        let cr = cairo::Context::new(&surface)?;
        let layout = pangocairo::functions::create_layout(&cr);
        layout.set_font_description(Some(&font(family, size)));
        layout.set_text(text);
        let (_, logical) = layout.pixel_extents();
        Ok((logical.width().into(), logical.height().into()))
    };
    measure().unwrap_or((0.0, 0.0))
}

pub fn draw(cr: &cairo::Context, op: &Op) -> Result<(), cairo::Error> {
    match op {
        Op::Clear | Op::Replace { .. } => Ok(()),
        Op::Stroke {
            points,
            width,
            color,
        } => {
            let Some(&(x, y)) = points.first() else {
                return Ok(());
            };
            cr.set_source_rgb(color.0, color.1, color.2);
            cr.set_line_width(*width);
            cr.set_line_cap(cairo::LineCap::Round);
            cr.set_line_join(cairo::LineJoin::Round);
            cr.new_path();
            cr.move_to(x, y);
            // Curves through the midpoints hide the corners between samples.
            let mut from = (x, y);
            for w in points.windows(2) {
                let (a, b) = (w[0], w[1]);
                let mid = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
                let t = |p: f64, q: f64| p + (q - p) * 2.0 / 3.0;
                cr.curve_to(
                    t(from.0, a.0),
                    t(from.1, a.1),
                    t(mid.0, a.0),
                    t(mid.1, a.1),
                    mid.0,
                    mid.1,
                );
                from = mid;
            }
            let end = points[points.len() - 1];
            cr.line_to(end.0, end.1);
            cr.stroke()
        }
        Op::Text {
            at,
            text,
            family,
            size,
            color,
        } => {
            let layout = pangocairo::functions::create_layout(cr);
            layout.set_font_description(Some(&font(family, *size)));
            layout.set_text(text);
            cr.set_source_rgb(color.0, color.1, color.2);
            cr.move_to(at.0, at.1);
            pangocairo::functions::show_layout(cr, &layout);
            cr.status()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dot(x: f64, y: f64) -> Op {
        Op::Stroke {
            points: vec![(x, y)],
            width: 4.0,
            color: (1.0, 0.0, 0.0),
        }
    }

    fn shown(d: &Document) -> Vec<Op> {
        d.drawn().into_iter().map(|(_, o)| o.clone()).collect()
    }

    fn text(x: f64, s: &str) -> Op {
        Op::Text {
            at: (x, 0.0),
            text: s.into(),
            family: "Sans".into(),
            size: 20.0,
            color: (0.0, 0.0, 0.0),
        }
    }

    #[test]
    fn texts_are_replaced_undoably() {
        let mut d = Document::default();
        d.push(text(0.0, "one"));
        d.push(dot(500.0, 500.0));
        let (i, found) = d.text_at((5.0, 10.0)).unwrap();
        assert_eq!((i, &found), (0, &text(0.0, "one")));
        assert!(d.text_at((300.0, 10.0)).is_none());
        d.hide(Some(0));
        assert_eq!(shown(&d), [dot(500.0, 500.0)]);
        assert!(d.text_at((5.0, 10.0)).is_none());
        d.hide(None);
        d.push(Op::Replace {
            target: 0,
            with: Some(Box::new(text(0.0, "two"))),
        });
        assert_eq!(shown(&d), [dot(500.0, 500.0), text(0.0, "two")]);
        // The replacement is found and replaced in turn.
        let (j, _) = d.text_at((5.0, 10.0)).unwrap();
        assert_eq!(j, 2);
        d.push(Op::Replace {
            target: j,
            with: None,
        });
        assert_eq!(shown(&d), [dot(500.0, 500.0)]);
        d.translate(1.0, 0.0);
        d.undo();
        assert_eq!(shown(&d), [dot(501.0, 500.0), text(1.0, "two")]);
        d.undo();
        assert_eq!(shown(&d), [text(1.0, "one"), dot(501.0, 500.0)]);
    }

    fn white() -> Frame {
        Frame {
            width: 20,
            height: 10,
            data: vec![255; 800],
        }
    }

    #[test]
    fn undo_redo_and_clear() {
        let mut d = Document::default();
        d.clear();
        assert!(d.is_blank() && !d.can_undo());
        d.push(dot(1.0, 1.0));
        d.push(dot(2.0, 2.0));
        d.clear();
        assert!(d.is_blank() && d.can_undo());
        d.undo();
        assert_eq!(shown(&d).len(), 2);
        d.undo();
        assert_eq!(shown(&d), [dot(1.0, 1.0)]);
        d.redo();
        d.redo();
        assert!(d.is_blank() && !d.can_redo());
        d.push(dot(3.0, 3.0));
        assert_eq!(shown(&d), [dot(3.0, 3.0)]);
        d.undo();
        d.undo();
        d.push(dot(4.0, 4.0));
        assert!(!d.can_redo());
    }

    #[test]
    fn flatten_draws_relative_to_the_cutout() {
        let mut d = Document::default();
        assert_eq!(d.flatten(white(), (0, 0)).unwrap(), white());
        d.push(dot(105.0, 55.0));
        let f = d.flatten(white(), (100, 50)).unwrap();
        let at = |x: usize, y: usize| &f.data[(y * 20 + x) * 4..][..3];
        assert_eq!(at(5, 5), [0, 0, 255]);
        assert_eq!(at(15, 5), [255, 255, 255]);
    }

    #[test]
    fn translate_moves_done_and_undone() {
        let mut d = Document::default();
        d.push(dot(1.0, 2.0));
        d.push(Op::Text {
            at: (5.0, 5.0),
            text: "a".into(),
            family: "Sans".into(),
            size: 10.0,
            color: (0.0, 0.0, 0.0),
        });
        d.undo();
        let revision = d.revision();
        d.translate(10.0, -1.0);
        assert_eq!(d.revision(), revision);
        assert_eq!(d.moved(), (10.0, -1.0));
        assert_eq!(shown(&d), [dot(11.0, 1.0)]);
        d.redo();
        assert!(matches!(
            &shown(&d)[1],
            Op::Text {
                at: (15.0, 4.0),
                ..
            }
        ));
    }

    #[test]
    fn flatten_draws_text() {
        let mut d = Document::default();
        d.push(Op::Text {
            at: (0.0, 0.0),
            text: "Їж".into(),
            family: "Sans".into(),
            size: 10.0,
            color: (0.0, 0.0, 0.0),
        });
        assert_ne!(d.flatten(white(), (0, 0)).unwrap(), white());
    }
}
