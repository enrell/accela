//! Built-in color themes: plain data, looked up by name from the config and the settings page.
//!
//! The values are the upstream ones, taken from each project's own palette or terminal port
//! (Tokyo Night, Catppuccin, Rosé Pine, Nord, Dracula, Gruvbox, Solarized, Kanagawa, Everforest,
//! Primer, Ayu, Monokai, Night Owl, Material, Horizon, and Atom/Zed for One). Vesper publishes no
//! terminal colors; its sixteen come from iTerm2-Color-Schemes. Translucent selections are
//! flattened over the background. "Wired" and "Navi" are accela's own.

use accela_vt::color::{Rgb, Theme};

/// A theme as published by its author: `0xrrggbb` colors, ready for a `static`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedTheme {
    /// Stable identifier for the config file, in kebab case.
    pub id: &'static str,
    pub name: &'static str,
    pub dark: bool,
    /// The interface's highlight color (active tab, focused pane, progress). Meant for marks and
    /// fills: in some light themes it is too pale to set small text in.
    pub accent: u32,
    pub background: u32,
    pub foreground: u32,
    pub cursor: u32,
    pub selection: u32,
    /// Colors 0-7 and their bright versions 8-15.
    pub ansi: [u32; 16],
}

impl NamedTheme {
    /// The full theme for the emulator: these sixteen colors plus the standard xterm cube and grays.
    pub fn theme(&self) -> Theme {
        let mut theme = Theme {
            foreground: Rgb::from_u32(self.foreground),
            background: Rgb::from_u32(self.background),
            cursor: Rgb::from_u32(self.cursor),
            selection: Rgb::from_u32(self.selection),
            ..Theme::default()
        };
        for (slot, &color) in theme.palette.iter_mut().zip(&self.ansi) {
            *slot = Rgb::from_u32(color);
        }
        theme
    }
}

/// Look a theme up by id or display name, ignoring case, spaces, dashes and underscores.
pub fn find(name: &str) -> Option<&'static NamedTheme> {
    THEMES.iter().find(|t| same_name(t.id, name) || same_name(t.name, name))
}

fn same_name(a: &str, b: &str) -> bool {
    fn letters(s: &str) -> impl Iterator<Item = char> {
        s.trim().chars().filter(|c| !matches!(c, ' ' | '-' | '_')).flat_map(char::to_lowercase)
    }
    letters(a).eq(letters(b))
}

/// Every built-in theme, in the order a picker should show them. The first one is the default.
#[rustfmt::skip] // two rows of eight colors, normal over bright, so a palette can be read at a glance
pub static THEMES: &[NamedTheme] = &[
    NamedTheme {
        id: "accela", name: "accela", dark: true, accent: 0x7aa2f7,
        background: 0x1a1b26, foreground: 0xc0caf5, cursor: 0xc0caf5, selection: 0x33467c,
        ansi: [0x15161e, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6,
               0x414868, 0xff899d, 0x9fe044, 0xfaba4a, 0x8db0ff, 0xc7a9ff, 0xa4daff, 0xc0caf5],
    },
    NamedTheme {
        id: "wired", name: "Wired", dark: true, accent: 0x63d9b8,
        background: 0x0b1215, foreground: 0xc8d5cb, cursor: 0xffb454, selection: 0x1f3d42,
        ansi: [0x162127, 0xe5695e, 0x7fd6a0, 0xe8b75a, 0x6aa9c9, 0xc48bb8, 0x5fc9bd, 0xb5c4bb,
               0x587178, 0xff8a7a, 0xa2f2bd, 0xffd07f, 0x93cbe6, 0xe3aed6, 0x8ceadb, 0xeef5ea],
    },
    NamedTheme {
        id: "navi", name: "Navi", dark: false, accent: 0x0f7680,
        background: 0xf7f8f6, foreground: 0x22313a, cursor: 0xd9691e, selection: 0xcfe4e2,
        ansi: [0x22313a, 0xc2342d, 0x2b7a4b, 0x8f6200, 0x1f66b0, 0x8d4aa3, 0x0f7680, 0x55656d,
               0x6a7a82, 0xd9483f, 0x35915b, 0xa87400, 0x3a80cc, 0xa663bd, 0x1c8f9a, 0x7f8c93],
    },
    NamedTheme {
        id: "tokyo-night", name: "Tokyo Night", dark: true, accent: 0x7aa2f7,
        background: 0x1a1b26, foreground: 0xc0caf5, cursor: 0xc0caf5, selection: 0x283457,
        ansi: [0x15161e, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6,
               0x414868, 0xff899d, 0x9fe044, 0xfaba4a, 0x8db0ff, 0xc7a9ff, 0xa4daff, 0xc0caf5],
    },
    NamedTheme {
        id: "tokyo-night-storm", name: "Tokyo Night Storm", dark: true, accent: 0x7aa2f7,
        background: 0x24283b, foreground: 0xc0caf5, cursor: 0xc0caf5, selection: 0x2e3c64,
        ansi: [0x1d202f, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6,
               0x414868, 0xff899d, 0x9fe044, 0xfaba4a, 0x8db0ff, 0xc7a9ff, 0xa4daff, 0xc0caf5],
    },
    NamedTheme {
        id: "tokyo-night-day", name: "Tokyo Night Day", dark: false, accent: 0x2e7de9,
        background: 0xe1e2e7, foreground: 0x3760bf, cursor: 0x3760bf, selection: 0xb7c1e3,
        ansi: [0xb4b5b9, 0xf52a65, 0x587539, 0x8c6c3e, 0x2e7de9, 0x9854f1, 0x007197, 0x6172b0,
               0xa1a6c5, 0xff4774, 0x5c8524, 0xa27629, 0x358aff, 0xa463ff, 0x007ea8, 0x3760bf],
    },
    NamedTheme {
        id: "catppuccin-mocha", name: "Catppuccin Mocha", dark: true, accent: 0xcba6f7,
        background: 0x1e1e2e, foreground: 0xcdd6f4, cursor: 0xf5e0dc, selection: 0x353749,
        ansi: [0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8,
               0x585b70, 0xf37799, 0x89d88b, 0xebd391, 0x74a8fc, 0xf2aede, 0x6bd7ca, 0xbac2de],
    },
    NamedTheme {
        id: "catppuccin-macchiato", name: "Catppuccin Macchiato", dark: true, accent: 0xc6a0f6,
        background: 0x24273a, foreground: 0xcad3f5, cursor: 0xf4dbd6, selection: 0x3a3e53,
        ansi: [0x494d64, 0xed8796, 0xa6da95, 0xeed49f, 0x8aadf4, 0xf5bde6, 0x8bd5ca, 0xa5adcb,
               0x5b6078, 0xec7486, 0x8ccf7f, 0xe1c682, 0x78a1f6, 0xf2a9dd, 0x63cbc0, 0xb8c0e0],
    },
    NamedTheme {
        id: "catppuccin-frappe", name: "Catppuccin Frappé", dark: true, accent: 0xca9ee6,
        background: 0x303446, foreground: 0xc6d0f5, cursor: 0xf2d5cf, selection: 0x44495d,
        ansi: [0x51576d, 0xe78284, 0xa6d189, 0xe5c890, 0x8caaee, 0xf4b8e4, 0x81c8be, 0xa5adce,
               0x626880, 0xe67172, 0x8ec772, 0xd9ba73, 0x7b9ef0, 0xf2a4db, 0x5abfb5, 0xb5bfe2],
    },
    NamedTheme {
        id: "catppuccin-latte", name: "Catppuccin Latte", dark: false, accent: 0x8839ef,
        background: 0xeff1f5, foreground: 0x4c4f69, cursor: 0xdc8a78, selection: 0xd8dae1,
        ansi: [0x5c5f77, 0xd20f39, 0x40a02b, 0xdf8e1d, 0x1e66f5, 0xea76cb, 0x179299, 0xacb0be,
               0x6c6f85, 0xde293e, 0x49af3d, 0xeea02d, 0x456eff, 0xfe85d8, 0x2d9fa8, 0xbcc0cc],
    },
    NamedTheme {
        id: "dracula", name: "Dracula", dark: true, accent: 0xbd93f9,
        background: 0x282a36, foreground: 0xf8f8f2, cursor: 0xf8f8f2, selection: 0x44475a,
        ansi: [0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2,
               0x6272a4, 0xff6e6e, 0x69ff94, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff, 0xffffff],
    },
    NamedTheme {
        id: "nord", name: "Nord", dark: true, accent: 0x88c0d0,
        background: 0x2e3440, foreground: 0xd8dee9, cursor: 0xd8dee9, selection: 0x434c5e,
        ansi: [0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0,
               0x4c566a, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4],
    },
    NamedTheme {
        id: "gruvbox-dark", name: "Gruvbox Dark", dark: true, accent: 0xfe8019,
        background: 0x282828, foreground: 0xebdbb2, cursor: 0xebdbb2, selection: 0x504945,
        ansi: [0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984,
               0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2],
    },
    NamedTheme {
        id: "gruvbox-light", name: "Gruvbox Light", dark: false, accent: 0xaf3a03,
        background: 0xfbf1c7, foreground: 0x3c3836, cursor: 0x3c3836, selection: 0xd5c4a1,
        ansi: [0xfbf1c7, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0x7c6f64,
               0x928374, 0x9d0006, 0x79740e, 0xb57614, 0x076678, 0x8f3f71, 0x427b58, 0x3c3836],
    },
    NamedTheme {
        id: "one-dark", name: "One Dark", dark: true, accent: 0x61afef,
        background: 0x282c34, foreground: 0xabb2bf, cursor: 0x528bff, selection: 0x3e4451,
        ansi: [0x282c34, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xabb2bf,
               0x636d83, 0xea858b, 0xaad581, 0xffd885, 0x85c1ff, 0xd398eb, 0x6ed5de, 0xfafafa],
    },
    NamedTheme {
        id: "one-light", name: "One Light", dark: false, accent: 0x4078f2,
        background: 0xfafafa, foreground: 0x383a42, cursor: 0x526fff, selection: 0xe5e5e6,
        ansi: [0x383a42, 0xe45649, 0x50a14f, 0xc18401, 0x4078f2, 0xa626a4, 0x0184bc, 0xa0a1a7,
               0x696c77, 0xca1243, 0x50a14f, 0x986801, 0x4078f2, 0xa626a4, 0x0184bc, 0xfafafa],
    },
    // Bright black is base03 in the original, the background itself, which hides comments and shell
    // suggestions. This is the lighter shade iTerm2 ships for the same reason.
    NamedTheme {
        id: "solarized-dark", name: "Solarized Dark", dark: true, accent: 0x268bd2,
        background: 0x002b36, foreground: 0x839496, cursor: 0x93a1a1, selection: 0x073642,
        ansi: [0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
               0x335e69, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3],
    },
    NamedTheme {
        id: "solarized-light", name: "Solarized Light", dark: false, accent: 0x268bd2,
        background: 0xfdf6e3, foreground: 0x657b83, cursor: 0x586e75, selection: 0xeee8d5,
        ansi: [0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
               0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3],
    },
    NamedTheme {
        id: "rose-pine", name: "Rosé Pine", dark: true, accent: 0xc4a7e7,
        background: 0x191724, foreground: 0xe0def4, cursor: 0xe0def4, selection: 0x403d52,
        ansi: [0x26233a, 0xeb6f92, 0x31748f, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xebbcba, 0xe0def4,
               0x6e6a86, 0xeb6f92, 0x31748f, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xebbcba, 0xe0def4],
    },
    NamedTheme {
        id: "rose-pine-moon", name: "Rosé Pine Moon", dark: true, accent: 0xc4a7e7,
        background: 0x232136, foreground: 0xe0def4, cursor: 0xe0def4, selection: 0x44415a,
        ansi: [0x393552, 0xeb6f92, 0x3e8fb0, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xea9a97, 0xe0def4,
               0x6e6a86, 0xeb6f92, 0x3e8fb0, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xea9a97, 0xe0def4],
    },
    NamedTheme {
        id: "rose-pine-dawn", name: "Rosé Pine Dawn", dark: false, accent: 0x907aa9,
        background: 0xfaf4ed, foreground: 0x464261, cursor: 0x464261, selection: 0xdfdad9,
        ansi: [0xf2e9e1, 0xb4637a, 0x286983, 0xea9d34, 0x56949f, 0x907aa9, 0xd7827e, 0x464261,
               0x9893a5, 0xb4637a, 0x286983, 0xea9d34, 0x56949f, 0x907aa9, 0xd7827e, 0x464261],
    },
    NamedTheme {
        id: "kanagawa-wave", name: "Kanagawa Wave", dark: true, accent: 0x7e9cd8,
        background: 0x1f1f28, foreground: 0xdcd7ba, cursor: 0xc8c093, selection: 0x2d4f67,
        ansi: [0x16161d, 0xc34043, 0x76946a, 0xc0a36e, 0x7e9cd8, 0x957fb8, 0x6a9589, 0xc8c093,
               0x727169, 0xe82424, 0x98bb6c, 0xe6c384, 0x7fb4ca, 0x938aa9, 0x68ad99, 0xdcd7ba],
    },
    NamedTheme {
        id: "everforest-dark", name: "Everforest Dark", dark: true, accent: 0xa7c080,
        background: 0x2d353b, foreground: 0xd3c6aa, cursor: 0xd3c6aa, selection: 0x475258,
        ansi: [0x343f44, 0xe67e80, 0xa7c080, 0xdbbc7f, 0x7fbbb3, 0xd699b6, 0x83c092, 0xd3c6aa,
               0x859289, 0xe67e80, 0xa7c080, 0xdbbc7f, 0x7fbbb3, 0xd699b6, 0x83c092, 0xd3c6aa],
    },
    NamedTheme {
        id: "everforest-light", name: "Everforest Light", dark: false, accent: 0x8da101,
        background: 0xfdf6e3, foreground: 0x5c6a72, cursor: 0x5c6a72, selection: 0xe6e2cc,
        ansi: [0x5c6a72, 0xf85552, 0x8da101, 0xdfa000, 0x3a94c5, 0xdf69ba, 0x35a77c, 0x939f91,
               0x5c6a72, 0xf85552, 0x8da101, 0xdfa000, 0x3a94c5, 0xdf69ba, 0x35a77c, 0xf4f0d9],
    },
    // Selection: GitHub's theme leaves it to the editor, so this is VS Code's default.
    NamedTheme {
        id: "github-dark", name: "GitHub Dark", dark: true, accent: 0x4493f8,
        background: 0x0d1117, foreground: 0xf0f6fc, cursor: 0x4493f8, selection: 0x264f78,
        ansi: [0x2f3742, 0xff7b72, 0x3fb950, 0xd29922, 0x58a6ff, 0xbe8fff, 0x39c5cf, 0xf0f6fc,
               0x656c76, 0xffa198, 0x56d364, 0xe3b341, 0x79c0ff, 0xd2a8ff, 0x56d4dd, 0xffffff],
    },
    NamedTheme {
        id: "github-light", name: "GitHub Light", dark: false, accent: 0x0969da,
        background: 0xffffff, foreground: 0x1f2328, cursor: 0x0969da, selection: 0xadd6ff,
        ansi: [0x1f2328, 0xcf222e, 0x116329, 0x4d2d00, 0x0969da, 0x8250df, 0x1b7c83, 0x59636e,
               0x393f46, 0xa40e26, 0x1a7f37, 0x633c01, 0x218bff, 0xa475f9, 0x3192aa, 0x818b98],
    },
    NamedTheme {
        id: "ayu-dark", name: "Ayu Dark", dark: true, accent: 0xe6b450,
        background: 0x0d1017, foreground: 0xbebcb5, cursor: 0xe6b450, selection: 0x172e51,
        ansi: [0x1b1f29, 0xf06b73, 0x70bf56, 0xfdb04c, 0x4fbfff, 0xd0a1ff, 0x93e2c8, 0xc7c7c7,
               0x686868, 0xf07178, 0xaad94c, 0xffb454, 0x59c2ff, 0xd2a6ff, 0x95e6cb, 0xffffff],
    },
    NamedTheme {
        id: "ayu-mirage", name: "Ayu Mirage", dark: true, accent: 0xffcc66,
        background: 0x1f2430, foreground: 0xcac8c1, cursor: 0xffcc66, selection: 0x274364,
        ansi: [0x171b24, 0xf28273, 0x87d96c, 0xfcca60, 0x6acdff, 0xddbbff, 0x93e2c8, 0xc7c7c7,
               0x686868, 0xf28779, 0xd5ff80, 0xffcd66, 0x73d0ff, 0xdfbfff, 0x95e6cb, 0xffffff],
    },
    NamedTheme {
        id: "ayu-light", name: "Ayu Light", dark: false, accent: 0xf29718,
        background: 0xf8f9fa, foreground: 0x5b6066, cursor: 0xf29718, selection: 0xd3e1f5,
        ansi: [0x000000, 0xf06b6c, 0x6cbf43, 0xe7a100, 0x21a1e2, 0xa176cb, 0x4abc96, 0xc7c7c7,
               0x686868, 0xf07171, 0x86b300, 0xeba400, 0x22a4e6, 0xa37acc, 0x4cbf99, 0xd1d1d1],
    },
    // The author's own terminal palette (Monokai Classic): the blue slot is the theme's orange.
    NamedTheme {
        id: "monokai", name: "Monokai", dark: true, accent: 0xa6e22e,
        background: 0x272822, foreground: 0xfdfff1, cursor: 0xc0c1b5, selection: 0x57584f,
        ansi: [0x272822, 0xf92672, 0xa6e22e, 0xe6db74, 0xfd971f, 0xae81ff, 0x66d9ef, 0xfdfff1,
               0x6e7066, 0xf92672, 0xa6e22e, 0xe6db74, 0xfd971f, 0xae81ff, 0x66d9ef, 0xfdfff1],
    },
    NamedTheme {
        id: "night-owl", name: "Night Owl", dark: true, accent: 0x82aaff,
        background: 0x011627, foreground: 0xd6deeb, cursor: 0x80a4c2, selection: 0x1d3b53,
        ansi: [0x011627, 0xef5350, 0x22da6e, 0xc5e478, 0x82aaff, 0xc792ea, 0x21c7a8, 0xffffff,
               0x575656, 0xef5350, 0x22da6e, 0xffeb95, 0x82aaff, 0xc792ea, 0x7fdbca, 0xffffff],
    },
    NamedTheme {
        id: "material-ocean", name: "Material Ocean", dark: true, accent: 0x84ffff,
        background: 0x0f111a, foreground: 0xa6accd, cursor: 0xffcc00, selection: 0x1f2233,
        ansi: [0x000000, 0xdc6068, 0xabcf76, 0xe6b455, 0x6e98eb, 0xb480d6, 0x71c6e7, 0xeeffff,
               0x464b5d, 0xf07178, 0xc3e88d, 0xffcb6b, 0x82aaff, 0xc792ea, 0x89ddff, 0xeeffff],
    },
    NamedTheme {
        id: "vesper", name: "Vesper", dark: true, accent: 0xffc799,
        background: 0x101010, foreground: 0xffffff, cursor: 0xffc799, selection: 0x333333,
        ansi: [0x101010, 0xf5a191, 0x90b99f, 0xe6b99d, 0xaca1cf, 0xe29eca, 0xea83a5, 0xa0a0a0,
               0x7e7e7e, 0xff8080, 0x99ffe4, 0xffc799, 0xb9aeda, 0xecaad6, 0xf591b2, 0xffffff],
    },
    NamedTheme {
        id: "horizon", name: "Horizon", dark: true, accent: 0xe95378,
        background: 0x1c1e26, foreground: 0xd5d8da, cursor: 0xe95378, selection: 0x343647,
        ansi: [0x16161c, 0xe95678, 0x29d398, 0xfab795, 0x26bbd9, 0xee64ac, 0x59e1e3, 0xd5d8da,
               0x6c6f93, 0xec6a88, 0x3fdaa4, 0xfbc3a7, 0x3fc4de, 0xf075b5, 0x6be4e6, 0xffffff],
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// WCAG relative luminance and contrast ratio.
    fn contrast(a: u32, b: u32) -> f64 {
        let luminance = |c: u32| {
            let Rgb(r, g, b) = Rgb::from_u32(c);
            let linear = |v: u8| match f64::from(v) / 255.0 {
                v if v <= 0.04045 => v / 12.92,
                v => ((v + 0.055) / 1.055).powf(2.4),
            };
            0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn the_first_theme_is_the_emulator_default() {
        assert_eq!(THEMES[0].id, "accela");
        assert_eq!(THEMES[0].theme(), Theme::default());
    }

    #[test]
    fn names_are_unique_and_well_formed() {
        // Compared the way find() does, across ids and names: no theme may shadow another.
        let key = |s: &str| s.to_lowercase().replace([' ', '-', '_'], "");
        let mut seen = HashSet::new();
        for t in THEMES {
            assert!(t.id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'), "{}", t.id);
            for k in HashSet::from([key(t.id), key(t.name)]) {
                assert!(seen.insert(k), "{} is ambiguous", t.id);
            }
        }
    }

    #[test]
    fn colors_are_24_bit() {
        for t in THEMES {
            let ui = [t.accent, t.background, t.foreground, t.cursor, t.selection];
            assert!(ui.iter().chain(&t.ansi).all(|&c| c <= 0xff_ffff), "{}", t.id);
        }
    }

    #[test]
    fn dark_flag_matches_the_colors() {
        for t in THEMES {
            let (bg, fg) = (Rgb::from_u32(t.background).luma(), Rgb::from_u32(t.foreground).luma());
            // The same test the emulator uses to answer programs that ask (CSI ? 996 n).
            assert_eq!(bg < 128, t.dark, "{}: background luma {bg}", t.id);
            assert_eq!(fg > bg, t.dark, "{}: foreground luma {fg} over {bg}", t.id);
        }
    }

    #[test]
    fn text_is_readable() {
        // Solarized fixes the lightness distance between its tones by design, and the light
        // variant lands at 4.13:1.
        const BELOW_AA: &[&str] = &["solarized-light"];
        for t in THEMES {
            let ratio = contrast(t.foreground, t.background);
            assert_eq!(ratio < 4.5, BELOW_AA.contains(&t.id), "{}: {ratio:.2}", t.id);
            assert!(ratio >= 4.0, "{}: {ratio:.2}", t.id);
        }
    }

    #[test]
    fn selection_and_marks_stand_out() {
        for t in THEMES {
            // The foreground does not change under a selection.
            let selected = contrast(t.foreground, t.selection);
            assert!(selected >= 3.2, "{}: selected text {selected:.2}", t.id);
            let selection = contrast(t.selection, t.background);
            assert!(selection >= 1.13, "{}: selection {selection:.2}", t.id);
            for (what, color) in [("cursor", t.cursor), ("accent", t.accent)] {
                let ratio = contrast(color, t.background);
                assert!(ratio >= 2.1, "{}: {what} {ratio:.2}", t.id);
            }
        }
    }

    #[test]
    fn our_own_themes_are_legible_in_every_color() {
        for t in THEMES.iter().filter(|t| ["wired", "navi"].contains(&t.id)) {
            // Color 0 is a background shade in a dark theme and color 8 is for secondary text.
            for (i, &c) in t.ansi.iter().enumerate().skip(1) {
                let ratio = contrast(c, t.background);
                let floor = if i < 8 { 4.5 } else { 3.0 };
                assert!(ratio >= floor, "{} color{i}: {ratio:.2}", t.id);
            }
        }
    }

    #[test]
    fn theme_keeps_the_xterm_cube_and_grays() {
        for t in THEMES {
            let theme = t.theme();
            assert!((0..16).all(|i| theme.palette[i] == Rgb::from_u32(t.ansi[i])), "{}", t.id);
            assert_eq!(theme.palette[16..], Theme::default().palette[16..], "{}", t.id);
            assert_eq!(theme.background.to_u32(), t.background);
            assert_eq!(theme.foreground.to_u32(), t.foreground);
            assert_eq!(theme.cursor.to_u32(), t.cursor);
            assert_eq!(theme.selection.to_u32(), t.selection);
        }
    }

    #[test]
    fn find_accepts_ids_names_and_loose_spelling() {
        for t in THEMES {
            assert_eq!(find(t.id), Some(t));
            assert_eq!(find(t.name), Some(t));
            assert_eq!(find(&t.name.to_uppercase()), Some(t));
        }
        for s in ["catppuccin-mocha", "Catppuccin Mocha", "CATPPUCCIN_MOCHA", "catppuccinmocha", " Catppuccin mocha "] {
            assert_eq!(find(s).map(|t| t.id), Some("catppuccin-mocha"), "{s:?}");
        }
        assert_eq!(find("rose pine moon").map(|t| t.id), Some("rose-pine-moon"));
        assert_eq!(find("Rosé Pine Moon").map(|t| t.id), Some("rose-pine-moon"));
        assert_eq!(find("tokyonight").map(|t| t.id), Some("tokyo-night"));
        for s in ["", " ", "-_ ", "tokyo", "catppuccin", "accela2", "\u{0}", "../accela"] {
            assert_eq!(find(s), None, "{s:?}");
        }
    }
}
