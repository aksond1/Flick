//! A full-screen widget drawn with GSK render nodes. A `DrawingArea` would make
//! the renderer rasterize a cairo surface the size of the screen on the CPU and
//! upload it for every frame of a drag (13 ms at 2560x1440); color, border and
//! texture nodes are drawn by the GPU.
use crate::geometry::Rect;
use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};
use std::cell::RefCell;

type Draw = Box<dyn Fn(&gtk::Snapshot, i32, i32)>;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Canvas {
        pub draw: RefCell<Option<Draw>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Canvas {
        const NAME: &'static str = "FlickCanvas";
        type Type = super::Canvas;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Canvas {}

    impl WidgetImpl for Canvas {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let w = self.obj();
            if let Some(draw) = &*self.draw.borrow() {
                draw(snapshot, w.width(), w.height());
            }
        }
    }
}

glib::wrapper! {
    pub struct Canvas(ObjectSubclass<imp::Canvas>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for Canvas {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl Canvas {
    /// Like `DrawingArea::set_draw_func`: called with the width and height.
    pub fn set_draw_func(&self, f: impl Fn(&gtk::Snapshot, i32, i32) + 'static) {
        *self.imp().draw.borrow_mut() = Some(Box::new(f));
        self.queue_draw();
    }
}

pub fn rgba((r, g, b): (f64, f64, f64), a: f32) -> gdk::RGBA {
    gdk::RGBA::new(r as f32, g as f32, b as f32, a)
}

pub fn rect(r: Rect) -> graphene::Rect {
    graphene::Rect::new(r.x as f32, r.y as f32, r.w as f32, r.h as f32)
}

/// Fills `outer` except `hole`, with four rectangles.
pub fn fill_around(s: &gtk::Snapshot, outer: Rect, hole: Option<Rect>, color: &gdk::RGBA) {
    let Some(h) = hole else {
        s.append_color(color, &rect(outer));
        return;
    };
    let bands = [
        Rect::new(outer.x, outer.y, outer.w, h.y - outer.y),
        Rect::new(outer.x, h.bottom(), outer.w, outer.bottom() - h.bottom()),
        Rect::new(outer.x, h.y, h.x - outer.x, h.h),
        Rect::new(h.right(), h.y, outer.right() - h.right(), h.h),
    ];
    for b in bands.into_iter().filter(|b| b.w > 0 && b.h > 0) {
        s.append_color(color, &rect(b));
    }
}

/// A solid frame of `width` pixels drawn inside `outer`, made of four
/// rectangles so its edges stay on whole pixels.
pub fn ring(s: &gtk::Snapshot, outer: Rect, width: i32, color: &gdk::RGBA) {
    let inner = Rect::new(
        outer.x + width,
        outer.y + width,
        outer.w - 2 * width,
        outer.h - 2 * width,
    );
    if inner.w <= 0 || inner.h <= 0 {
        s.append_color(color, &rect(outer));
    } else {
        fill_around(s, outer, Some(inner), color);
    }
}

/// A dashed line one pixel wide through the centers of the pixels at `a` and
/// `b`, with `on` pixels of dash and `off` of gap, starting at `a`.
pub fn dashes(
    s: &gtk::Snapshot,
    a: (i32, i32),
    b: (i32, i32),
    on: f32,
    off: f32,
    color: &gdk::RGBA,
) {
    let (dx, dy) = ((b.0 - a.0) as f32, (b.1 - a.1) as f32);
    let len = dx.hypot(dy);
    if len < 1.0 {
        return;
    }
    s.save();
    s.translate(&graphene::Point::new(a.0 as f32 + 0.5, a.1 as f32 + 0.5));
    let angle = dy.atan2(dx).to_degrees();
    if angle != 0.0 {
        s.rotate(angle);
    }
    // One node repeats a single dash along the line.
    s.push_repeat(
        &graphene::Rect::new(0.0, -0.5, len, 1.0),
        Some(&graphene::Rect::new(0.0, -0.5, on + off, 1.0)),
    );
    s.append_color(color, &graphene::Rect::new(0.0, -0.5, on, 1.0));
    s.pop();
    s.restore();
}

/// A filled circle with an outline of `width` drawn on its edge.
pub fn dot(
    s: &gtk::Snapshot,
    (x, y): (i32, i32),
    radius: f32,
    width: f32,
    fill: &gdk::RGBA,
    line: &gdk::RGBA,
) {
    let circle = |r: f32| {
        let b = graphene::Rect::new(x as f32 - r, y as f32 - r, 2.0 * r, 2.0 * r);
        gsk::RoundedRect::from_rect(b, r)
    };
    let (outer, inner) = (circle(radius + width / 2.0), circle(radius - width / 2.0));
    s.push_rounded_clip(&inner);
    s.append_color(fill, inner.bounds());
    s.pop();
    s.append_border(&outer, &[width; 4], &[*line; 4]);
}
