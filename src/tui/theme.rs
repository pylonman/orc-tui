//! Colour themes. Each RGB theme is defined by a small palette; derived colours (the row stripe
//! background, the popup background) are computed from it. Themes are converted to the nearest
//! xterm-256 colours on terminals without 24-bit colour.

use ratatui::style::{Color, Modifier, Style};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Rgb(u8, u8, u8);

const fn hex(v: u32) -> Rgb {
    Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

impl Rgb {
    fn luminance(self) -> f32 {
        (0.2126 * f32::from(self.0) + 0.7152 * f32::from(self.1) + 0.0722 * f32::from(self.2)) / 255.0
    }

    /// Moves the colour `t` (0..1) of the way towards black if it is light, or towards white if
    /// it is dark, giving a slightly darker or lighter version of the same hue.
    fn shade(self, t: f32) -> Rgb {
        let f = |c: u8| -> u8 {
            let c = f32::from(c);
            let v = if self.luminance() > 0.55 { c * (1.0 - t) } else { c + (255.0 - c) * t };
            v.round().clamp(0.0, 255.0) as u8
        };
        Rgb(f(self.0), f(self.1), f(self.2))
    }
}

/// Channel values of the xterm-256 colour cube.
const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// Nearest colour in the xterm-256 palette (6x6x6 cube or the 24-step grey ramp).
fn to_256(c: Rgb) -> u8 {
    let nearest = |v: u8| (0..6).min_by_key(|&i| (i32::from(LEVELS[i]) - i32::from(v)).abs()).unwrap_or(0);
    let (r, g, b) = (nearest(c.0), nearest(c.1), nearest(c.2));
    let dist = |x: Rgb| {
        let d = |a: u8, b: u8| (i32::from(a) - i32::from(b)).pow(2);
        d(x.0, c.0) + d(x.1, c.1) + d(x.2, c.2)
    };
    let cube = Rgb(LEVELS[r], LEVELS[g], LEVELS[b]);
    let avg = (u32::from(c.0) + u32::from(c.1) + u32::from(c.2)) / 3;
    let grey_idx = ((avg.saturating_sub(8)) / 10).min(23) as u8;
    let grey_val = 8 + 10 * grey_idx;
    if dist(Rgb(grey_val, grey_val, grey_val)) < dist(cube) {
        232 + grey_idx
    } else {
        16 + 36 * r as u8 + 6 * g as u8 + b as u8
    }
}

/// RGB value of an xterm-256 palette entry from 16 up (the cube and the grey ramp).
fn from_256(i: u8) -> Rgb {
    if i >= 232 {
        let v = 8 + 10 * (i - 232);
        return Rgb(v, v, v);
    }
    let i = usize::from(i.max(16) - 16);
    Rgb(LEVELS[i / 36], LEVELS[(i / 6) % 6], LEVELS[i % 6])
}

/// RGB value of a colour, when it is known: 24-bit colours and xterm-256 entries from 16 up.
/// The terminal's own palette (named colours, indexes 0-15, the default) is unknown.
fn rgb_of(c: Color) -> Option<Rgb> {
    match c {
        Color::Rgb(r, g, b) => Some(Rgb(r, g, b)),
        Color::Indexed(i) if i >= 16 => Some(from_256(i)),
        _ => None,
    }
}

/// Fades `c` the fraction `t` of the way towards `target`, keeping its kind (24-bit or
/// xterm-256). None when either colour's RGB value isn't known.
pub fn fade(c: Color, target: Color, t: f32) -> Option<Color> {
    let (a, b) = (rgb_of(c)?, rgb_of(target)?);
    let mix = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    let m = Rgb(mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2));
    Some(match c {
        Color::Indexed(_) => Color::Indexed(to_256(m)),
        _ => Color::Rgb(m.0, m.1, m.2),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    TrueColor,
    Indexed256,
}

impl ColorMode {
    /// Guesses from the environment whether the terminal supports 24-bit colour.
    pub fn detect() -> ColorMode {
        let env = |k: &str| std::env::var(k).unwrap_or_default().to_ascii_lowercase();
        let truecolor = matches!(env("COLORTERM").as_str(), "truecolor" | "24bit")
            || std::env::var_os("WT_SESSION").is_some()
            || matches!(env("TERM_PROGRAM").as_str(), "iterm.app" | "wezterm" | "vscode" | "ghostty")
            || env("TERM").contains("kitty")
            || env("TERM").contains("direct");
        if truecolor {
            ColorMode::TrueColor
        } else {
            ColorMode::Indexed256
        }
    }

    fn color(self, c: Rgb) -> Color {
        match self {
            ColorMode::TrueColor => Color::Rgb(c.0, c.1, c.2),
            ColorMode::Indexed256 => Color::Indexed(to_256(c)),
        }
    }
}

/// Palette an RGB theme is built from.
struct Spec {
    name: &'static str,
    bg: Rgb,
    fg: Rgb,
    header: Rgb,
    folder: Rgb,
    /// Book and chapter titles in the lists.
    item: Rgb,
    /// Separators, key hints and page markers.
    muted: Rgb,
    link: Rgb,
    sel_bg: Rgb,
    sel_fg: Rgb,
    /// Text the title shows in red / blue fonts.
    red: Rgb,
    blue: Rgb,
    /// The bookmark star: its own colour, apart from headings, links and errors.
    bookmark: Rgb,
}

/// Dark themes first, then light ones from dimmest to brightest, so scrolling through the picker
/// never flashes from dark to light and back.
#[rustfmt::skip]
const SPECS: &[Spec] = &[
    Spec {
        name: "Midnight",
        bg: hex(0x0f1724), fg: hex(0xd0d7e2), header: hex(0x7fb4ff), folder: hex(0xffd27f), item: hex(0x9cc8ff),
        muted: hex(0x5c6b80), link: hex(0x6fe3d6), sel_bg: hex(0x2b4a78), sel_fg: hex(0xffffff),
        red: hex(0xff7a7a), blue: hex(0x8fb8ff), bookmark: hex(0xffa657),
    },
    Spec {
        name: "Solarized Dark",
        bg: hex(0x002b36), fg: hex(0x93a1a1), header: hex(0xeee8d5), folder: hex(0xb58900), item: hex(0x268bd2),
        muted: hex(0x586e75), link: hex(0x2aa198), sel_bg: hex(0x073642), sel_fg: hex(0xfdf6e3),
        red: hex(0xdc322f), blue: hex(0x268bd2), bookmark: hex(0xd33682),
    },
    Spec {
        name: "Gruvbox Dark",
        bg: hex(0x282828), fg: hex(0xebdbb2), header: hex(0xfabd2f), folder: hex(0xfe8019), item: hex(0x83a598),
        muted: hex(0x928374), link: hex(0x8ec07c), sel_bg: hex(0x504945), sel_fg: hex(0xfbf1c7),
        red: hex(0xfb4934), blue: hex(0x83a598), bookmark: hex(0xd3869b),
    },
    Spec {
        name: "Nord",
        bg: hex(0x2e3440), fg: hex(0xd8dee9), header: hex(0x88c0d0), folder: hex(0xebcb8b), item: hex(0x81a1c1),
        muted: hex(0x616e88), link: hex(0x8fbcbb), sel_bg: hex(0x434c5e), sel_fg: hex(0xeceff4),
        red: hex(0xbf616a), blue: hex(0x81a1c1), bookmark: hex(0xd08770),
    },
    Spec {
        name: "Dracula",
        bg: hex(0x282a36), fg: hex(0xf8f8f2), header: hex(0xbd93f9), folder: hex(0xffb86c), item: hex(0x8be9fd),
        muted: hex(0x6272a4), link: hex(0x50fa7b), sel_bg: hex(0x44475a), sel_fg: hex(0xf8f8f2),
        red: hex(0xff5555), blue: hex(0xbd93f9), bookmark: hex(0xff79c6),
    },
    Spec {
        name: "Amber Terminal",
        bg: hex(0x1a1200), fg: hex(0xffb000), header: hex(0xffcc33), folder: hex(0xffcc33), item: hex(0xffb000),
        muted: hex(0x8a5f00), link: hex(0xffd966), sel_bg: hex(0xffb000), sel_fg: hex(0x1a1200),
        red: hex(0xff7b3a), blue: hex(0xffd27f), bookmark: hex(0xfff1c2),
    },
    Spec {
        name: "Green Phosphor",
        bg: hex(0x001400), fg: hex(0x33ff66), header: hex(0x7dff9e), folder: hex(0x7dff9e), item: hex(0x33ff66),
        muted: hex(0x1f7a3a), link: hex(0xb3ffc6), sel_bg: hex(0x33ff66), sel_fg: hex(0x001400),
        red: hex(0xa8ff60), blue: hex(0x66ffcc), bookmark: hex(0xe6ffec),
    },
    Spec {
        name: "High Contrast",
        bg: hex(0x000000), fg: hex(0xffffff), header: hex(0xffff00), folder: hex(0x00ffff), item: hex(0xffffff),
        muted: hex(0xbfbfbf), link: hex(0x00ffff), sel_bg: hex(0xffff00), sel_fg: hex(0x000000),
        red: hex(0xff6060), blue: hex(0x80b0ff), bookmark: hex(0xff66ff),
    },
    Spec {
        name: "Sepia",
        bg: hex(0xf4ecd8), fg: hex(0x433422), header: hex(0x704214), folder: hex(0x8b4513), item: hex(0x5b4636),
        muted: hex(0xa08f75), link: hex(0x2e6b8a), sel_bg: hex(0xe0d2b0), sel_fg: hex(0x2b2116),
        red: hex(0xa33a2a), blue: hex(0x2e5a8a), bookmark: hex(0x8c3b6b),
    },
    Spec {
        name: "Solarized Light",
        bg: hex(0xfdf6e3), fg: hex(0x586e75), header: hex(0x073642), folder: hex(0xb58900), item: hex(0x268bd2),
        muted: hex(0x93a1a1), link: hex(0x2aa198), sel_bg: hex(0xeee8d5), sel_fg: hex(0x073642),
        red: hex(0xdc322f), blue: hex(0x268bd2), bookmark: hex(0xd33682),
    },
    Spec {
        name: "Paper",
        bg: hex(0xfafafa), fg: hex(0x222222), header: hex(0x1a4c8b), folder: hex(0x9a5b00), item: hex(0x2457a6),
        muted: hex(0x9a9a9a), link: hex(0x0b7a75), sel_bg: hex(0xdde7f5), sel_fg: hex(0x111111),
        red: hex(0xb3261e), blue: hex(0x1f5fbf), bookmark: hex(0xc2410c),
    },
    Spec {
        // White pages, navy headings and green jumps.
        name: "Classic",
        bg: hex(0xffffff), fg: hex(0x000000), header: hex(0x000080), folder: hex(0x000080), item: hex(0x008000),
        muted: hex(0x808080), link: hex(0x008000), sel_bg: hex(0x000080), sel_fg: hex(0xffffff),
        red: hex(0xc00000), blue: hex(0x0000c0), bookmark: hex(0xc06000),
    },
];

/// Resolved styles for every part of the UI.
#[derive(Clone)]
pub struct Theme {
    pub name: String,
    /// Whole-screen foreground and background.
    pub base: Style,
    pub header: Style,
    pub rule: Style,
    pub footer: Style,
    pub folder: Style,
    /// Book and chapter rows.
    pub item: Style,
    /// Patched onto every other list row (a slightly lighter or darker background).
    pub stripe: Style,
    /// The stripe for folder rows.
    pub stripe_folder: Style,
    pub selected: Style,
    pub page_marker: Style,
    pub link: Style,
    pub red: Style,
    pub blue: Style,
    pub popup: Style,
    pub popup_border: Style,
    pub error: Style,
    /// The bookmark star, in the reader's margin and the title bar.
    pub bookmark: Style,
    /// Colours shown next to the name in the theme picker.
    pub swatch: Vec<Color>,
}

impl Theme {
    /// Uses the terminal's own colours. Its background is unknown, so a shade of it can't be
    /// computed; alternate book and chapter rows are dimmed instead. This is the default.
    fn terminal() -> Theme {
        Theme {
            name: "Terminal".into(),
            base: Style::new(),
            header: Style::new().add_modifier(Modifier::BOLD),
            rule: Style::new(),
            footer: Style::new().add_modifier(Modifier::DIM),
            folder: Style::new().add_modifier(Modifier::BOLD),
            item: Style::new(),
            stripe: Style::new().add_modifier(Modifier::DIM),
            stripe_folder: Style::new(),
            selected: Style::new().add_modifier(Modifier::REVERSED).remove_modifier(Modifier::DIM),
            page_marker: Style::new().fg(Color::DarkGray),
            link: Style::new().fg(Color::LightCyan),
            red: Style::new().fg(Color::LightRed),
            blue: Style::new().fg(Color::LightBlue),
            popup: Style::new(),
            popup_border: Style::new(),
            error: Style::new().fg(Color::LightRed),
            // The background is unknown; magenta reads on dark and light ones.
            bookmark: Style::new().fg(Color::Magenta).add_modifier(Modifier::BOLD),
            swatch: Vec::new(),
        }
    }

    fn from_spec(s: &Spec, mode: ColorMode) -> Theme {
        let c = |rgb: Rgb| mode.color(rgb);
        // The stripe must stay distinguishable from the background after 256-colour conversion.
        let mut t = 0.06;
        let mut stripe = s.bg.shade(t);
        while mode == ColorMode::Indexed256 && to_256(stripe) == to_256(s.bg) && t < 0.3 {
            t += 0.03;
            stripe = s.bg.shade(t);
        }
        Theme {
            name: s.name.into(),
            base: Style::new().fg(c(s.fg)).bg(c(s.bg)),
            header: Style::new().fg(c(s.header)).add_modifier(Modifier::BOLD),
            rule: Style::new().fg(c(s.muted)),
            footer: Style::new().fg(c(s.muted)),
            folder: Style::new().fg(c(s.folder)).add_modifier(Modifier::BOLD),
            item: Style::new().fg(c(s.item)),
            stripe: Style::new().bg(c(stripe)),
            stripe_folder: Style::new().bg(c(stripe)),
            selected: Style::new().fg(c(s.sel_fg)).bg(c(s.sel_bg)).remove_modifier(Modifier::DIM),
            page_marker: Style::new().fg(c(s.muted)),
            link: Style::new().fg(c(s.link)),
            red: Style::new().fg(c(s.red)),
            blue: Style::new().fg(c(s.blue)),
            popup: Style::new().fg(c(s.fg)).bg(c(s.bg.shade(0.07))),
            popup_border: Style::new().fg(c(s.header)),
            error: Style::new().fg(c(s.red)),
            bookmark: Style::new().fg(c(s.bookmark)).add_modifier(Modifier::BOLD),
            swatch: vec![c(s.bg), c(stripe), c(s.fg), c(s.header), c(s.item), c(s.link)],
        }
    }
}

/// All built-in themes; the first ("Terminal") is the default.
pub fn all(mode: ColorMode) -> Vec<Theme> {
    std::iter::once(Theme::terminal()).chain(SPECS.iter().map(|s| Theme::from_spec(s, mode))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stripe_survives_256_colours() {
        for t in all(ColorMode::Indexed256).iter().skip(1) {
            assert_ne!(t.base.bg, t.stripe.bg, "theme {} has no visible row stripe", t.name);
        }
    }

    #[test]
    fn dark_themes_come_before_light_ones() {
        let light: Vec<bool> = SPECS.iter().map(|s| s.bg.luminance() > 0.55).collect();
        assert!(light.windows(2).all(|w| w[0] <= w[1]), "{:?}", SPECS.iter().map(|s| s.name).collect::<Vec<_>>());
    }

    #[test]
    fn fading() {
        let black = Color::Rgb(0, 0, 0);
        assert_eq!(fade(Color::Rgb(200, 100, 50), black, 0.5), Some(Color::Rgb(100, 50, 25)));
        assert_eq!(fade(Color::Indexed(231), Color::Indexed(16), 0.5), Some(Color::Indexed(to_256(hex(0x808080)))));
        assert_eq!(fade(Color::Reset, black, 0.5), None);
        assert_eq!(fade(Color::LightCyan, black, 0.5), None);
        for i in 16..=255u8 {
            assert_eq!(to_256(from_256(i)), i, "palette round trip for {i}");
        }
    }

    #[test]
    fn the_bookmark_star_has_its_own_colour() {
        for s in SPECS {
            for (other, what) in [(s.header, "heading"), (s.link, "link"), (s.red, "red")] {
                assert!(s.bookmark != other, "{}: bookmark is its {what} colour", s.name);
                assert_ne!(to_256(s.bookmark), to_256(other), "{}: bookmark and {what} meet in 256 colours", s.name);
            }
        }
    }

    #[test]
    fn grey_and_cube_mapping() {
        assert_eq!(to_256(hex(0x000000)), 16);
        assert_eq!(to_256(hex(0xffffff)), 231);
        assert_eq!(to_256(hex(0x808080)), 244);
        assert_eq!(to_256(hex(0xff0000)), 196);
    }
}
