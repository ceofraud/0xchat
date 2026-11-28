//! A GUI-framework-agnostic RGB color, so the engine can hand out colors
//! (nick colors, mIRC palette colors, the theme palette) without depending
//! on any particular rendering crate's color type. Each frontend converts
//! to its own type at the last moment (e.g. `egui::Color32::from_rgb`).

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Build from a `0xRRGGBB` value, e.g. `Rgb::from_hex(0x470000)`.
    pub const fn from_hex(hex: u32) -> Self {
        Self::new((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
    }
}
