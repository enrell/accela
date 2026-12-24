//! The interface's colors, derived from the terminal theme so that every theme styles the
//! whole window and nothing has to be configured twice.

use crate::config::Scheme;
use crate::frame::blend;
use accela_vt::Rgb;
use gpui::{BoxShadow, Hsla, hsla, point, px, rgb};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Skin {
    pub dark: bool,
    /// Behind everything: the sidebar, the title bar and the gaps between panes.
    pub chrome: Hsla,
    /// The panes: the terminal's own background.
    pub panel: Hsla,
    /// Menus, the palette, dialogs.
    pub raised: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub accent: Hsla,
    /// Text over `accent`.
    pub on_accent: Hsla,
    pub ok: Hsla,
    pub warn: Hsla,
    pub error: Hsla,
}

pub fn color(c: Rgb) -> Hsla {
    rgb(c.to_u32()).into()
}

/// WCAG relative luminance.
fn luminance(c: Rgb) -> f32 {
    let ch = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * ch(c.0) + 0.7152 * ch(c.1) + 0.0722 * ch(c.2)
}

pub fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `fg` faded towards `bg` as far as `amount`, but never below `min` contrast.
fn fade(fg: Rgb, bg: Rgb, amount: f32, min: f32) -> Rgb {
    let mut t = amount;
    while t > 0.0 {
        let c = blend(fg, bg, t);
        if contrast(c, bg) >= min {
            return c;
        }
        t -= 0.05;
    }
    fg
}

impl Skin {
    pub fn new(s: &Scheme) -> Self {
        const BLACK: Rgb = Rgb(0, 0, 0);
        const WHITE: Rgb = Rgb(255, 255, 255);
        let (bg, fg) = (s.term.background, s.term.foreground);
        let dark = contrast(bg, WHITE) > contrast(bg, BLACK);
        // Near-black backgrounds have nowhere darker to go: lift the chrome instead.
        let deep = luminance(bg) < 0.004;
        let chrome = match (dark, deep) {
            (true, false) => blend(bg, BLACK, 0.3),
            (true, true) => blend(bg, fg, 0.045),
            (false, _) => blend(bg, fg, 0.06),
        };
        let raised = if dark { blend(bg, fg, 0.05) } else { blend(bg, WHITE, 0.6) };
        // Interface text is brighter than terminal text would need to be: some themes have
        // a foreground tuned for large areas of code.
        let strong = if contrast(fg, chrome) < 7.0 { blend(fg, if dark { WHITE } else { BLACK }, 0.25) } else { fg };
        // Text goes on both: be readable on the harder one.
        let behind = if contrast(strong, raised) < contrast(strong, chrome) { raised } else { chrome };
        let alpha = |a: f32| Hsla { a, ..color(fg) };
        let accent = s.accent;
        let on_accent =
            if contrast(accent, WHITE) >= contrast(accent, BLACK) * 0.6 { WHITE } else { blend(BLACK, bg, 0.2) };
        Self {
            dark,
            chrome: color(chrome),
            panel: color(bg),
            raised: color(raised),
            text: color(strong),
            muted: color(fade(strong, behind, 0.38, 4.5)),
            faint: color(fade(strong, behind, 0.58, 3.0)),
            border: alpha(if dark { 0.09 } else { 0.12 }),
            border_strong: alpha(if dark { 0.17 } else { 0.22 }),
            hover: alpha(0.055),
            selected: alpha(if dark { 0.1 } else { 0.09 }),
            accent: color(accent),
            on_accent: color(on_accent),
            ok: color(s.term.palette[2]),
            warn: color(s.term.palette[3]),
            error: color(s.term.palette[1]),
        }
    }

    /// Shadow under menus and dialogs.
    pub fn shadow(&self) -> Vec<BoxShadow> {
        let a = if self.dark { 0.45 } else { 0.16 };
        let layer = |y: f32, blur: f32, a: f32| BoxShadow {
            color: hsla(0.0, 0.0, 0.0, a),
            offset: point(px(0.0), px(y)),
            blur_radius: px(blur),
            spread_radius: px(0.0),
        };
        vec![layer(12.0, 32.0, a), layer(2.0, 6.0, a * 0.6)]
    }

    /// Shadow around the window itself: it has to fade out within the frame's margin.
    pub fn window_shadow(&self) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: hsla(0.0, 0.0, 0.0, if self.dark { 0.5 } else { 0.28 }),
            offset: point(px(0.0), px(1.0)),
            blur_radius: px(6.0),
            spread_radius: px(0.0),
        }]
    }

    /// One of the tab/group label colors (`None` past the end). They come from the theme's
    /// palette so they always fit.
    pub fn label(&self, scheme: &Scheme, i: u8) -> Option<Hsla> {
        const SLOTS: [usize; LABELS] = [1, 3, 2, 6, 4, 5];
        SLOTS.get(i as usize).map(|&p| color(scheme.term.palette[p]))
    }
}

/// How many label colors there are.
pub const LABELS: usize = 6;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, ThemeSpec};
    use crate::themes::THEMES;

    fn to_rgb(c: Hsla) -> Rgb {
        let c = c.to_rgb();
        Rgb((c.r * 255.0).round() as u8, (c.g * 255.0).round() as u8, (c.b * 255.0).round() as u8)
    }

    /// Composite a translucent color over an opaque one.
    fn over(c: Hsla, bg: Hsla) -> Rgb {
        blend(to_rgb(bg), to_rgb(Hsla { a: 1.0, ..c }), c.a)
    }

    #[test]
    fn every_theme_gives_a_readable_interface() {
        for t in THEMES {
            let scheme = Config { theme: ThemeSpec::single(t), ..Config::default() }.scheme(t.dark);
            let s = Skin::new(&scheme);
            assert_eq!(s.dark, t.dark, "{}", t.id);
            for (bg, name) in [(s.chrome, "chrome"), (s.raised, "raised")] {
                let on = |c: Hsla| contrast(to_rgb(c), to_rgb(bg));
                assert!(on(s.text) >= 4.5, "{} text on {name}: {:.2}", t.id, on(s.text));
                assert!(on(s.muted) >= 4.2, "{} muted on {name}: {:.2}", t.id, on(s.muted));
                assert!(on(s.faint) >= 2.9, "{} faint on {name}: {:.2}", t.id, on(s.faint));
                let row = over(s.selected, bg);
                assert!(contrast(to_rgb(s.text), row) >= 4.0, "{} selected row on {name}", t.id);
            }
            assert!(contrast(to_rgb(s.on_accent), to_rgb(s.accent)) >= 2.8, "{} on_accent", t.id);
            assert_ne!(s.chrome, s.panel, "{}: panes must stand out", t.id);
        }
    }

    #[test]
    fn contrast_matches_wcag() {
        assert!((contrast(Rgb(0, 0, 0), Rgb(255, 255, 255)) - 21.0).abs() < 0.01);
        assert!((contrast(Rgb(119, 119, 119), Rgb(255, 255, 255)) - 4.48).abs() < 0.01);
    }
}
