//! Our own colours: a dark "trading terminal" look.

use gpui_kit::{Hsla, rgb};

#[derive(Clone, Copy)]
pub struct Palette {
    pub background: Hsla, // window
    pub panel: Hsla,      // widget body
    pub header: Hsla,     // widget title bar
    pub border: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub accent: Hsla, // brand colour
    pub up: Hsla,     // price going up
    pub down: Hsla,   // price going down
    pub bybit: Hsla,  // line colours in the spread chart
    pub okx: Hsla,
}

fn hex(c: u32) -> Hsla {
    rgb(c).into()
}

/// The same colour, see-through. 0.0 = invisible, 1.0 = solid.
pub fn alpha(color: Hsla, a: f32) -> Hsla {
    Hsla { a, ..color }
}

pub fn palette() -> Palette {
    Palette {
        background: hex(0x07090C),
        panel: hex(0x0D1117),
        header: hex(0x10151C),
        border: hex(0x1B222C),
        hover: hex(0x151B23),
        selected: hex(0x18202B),
        text: hex(0xE6EAF0),
        muted: hex(0x7A8594),
        faint: hex(0x4A5361),
        accent: hex(0x8B7CFF),
        up: hex(0x19C3A0),
        down: hex(0xF0506E),
        bybit: hex(0xF5B841),
        okx: hex(0x5AA9FF),
    }
}

impl Palette {
    /// Up colour, down colour, or grey for zero.
    pub fn trend(&self, value: f64) -> Hsla {
        if value > 0.0 {
            self.up
        } else if value < 0.0 {
            self.down
        } else {
            self.muted
        }
    }
}
