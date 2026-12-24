//! Query/response protocols and the security rules around them.

mod common;
use accela_vt::util::base64_encode;
use accela_vt::{CursorShape, Event, MouseEncoding, MouseTracking, Progress, ProgressState, Rgb, Term};
use common::{reply, reply_fresh, term};

// ---- device reports ----

#[test]
fn device_attributes() {
    assert_eq!(reply_fresh("\x1b[c"), "\x1b[?62;4;22;52c");
    assert_eq!(reply_fresh("\x1b[0c"), "\x1b[?62;4;22;52c");
    assert_eq!(reply_fresh("\x1b[>c"), "\x1b[>1;10;0c");
    assert_eq!(reply_fresh("\x1b[=c"), "\x1bP!|00000000\x1b\\");
}

#[test]
fn xtversion() {
    assert_eq!(reply_fresh("\x1b[>q"), format!("\x1bP>|accela {}\x1b\\", env!("CARGO_PKG_VERSION")));
}

#[test]
fn status_and_cursor_reports() {
    assert_eq!(reply_fresh("\x1b[5n"), "\x1b[0n");
    assert_eq!(reply_fresh("\x1b[3;7H\x1b[6n"), "\x1b[3;7R");
    assert_eq!(reply_fresh("\x1b[3;7H\x1b[?6n"), "\x1b[?3;7;1R");
    // Relative to the scroll region in origin mode.
    assert_eq!(reply_fresh("\x1b[5;10r\x1b[?6h\x1b[2;1H\x1b[6n"), "\x1b[2;1R");
}

#[test]
fn window_size_reports() {
    let mut t = term(80, 24);
    t.set_cell_size(9, 18);
    assert_eq!(reply(&mut t, "\x1b[18t"), "\x1b[8;24;80t");
    assert_eq!(reply(&mut t, "\x1b[16t"), "\x1b[6;18;9t");
    assert_eq!(reply(&mut t, "\x1b[14t"), "\x1b[4;432;720t");
}

#[test]
fn title_report_is_refused() {
    // CSI 21 t would echo an attacker-chosen title into the shell's input.
    let mut t = term(80, 24);
    assert_eq!(reply(&mut t, "\x1b]2;rm -rf ~\x07\x1b[21t"), "");
}

// ---- modes ----

#[test]
fn decrqm_reports_mode_state() {
    let mut t = term(80, 24);
    assert_eq!(reply(&mut t, "\x1b[?2004$p"), "\x1b[?2004;2$y");
    assert_eq!(reply(&mut t, "\x1b[?2004h\x1b[?2004$p"), "\x1b[?2004;1$y");
    assert_eq!(reply(&mut t, "\x1b[?2026$p"), "\x1b[?2026;2$y");
    assert_eq!(reply(&mut t, "\x1b[?7$p"), "\x1b[?7;1$y");
    assert_eq!(reply(&mut t, "\x1b[?9999$p"), "\x1b[?9999;0$y");
    assert_eq!(reply(&mut t, "\x1b[4$p"), "\x1b[4;2$y");
}

#[test]
fn queries_of_modern_modes() {
    let mut t = term(80, 24);
    // Grapheme clusters are on from the start, the rest is there to be asked for.
    for (mode, state) in [(2027, 1), (2031, 2), (2048, 2), (9001, 2), (1016, 2)] {
        assert_eq!(reply(&mut t, &format!("\x1b[?{mode}$p")), format!("\x1b[?{mode};{state}$y"));
        t.feed(format!("\x1b[?{mode}{}", if state == 1 { 'l' } else { 'h' }).as_bytes());
        t.take_output();
        assert_eq!(reply(&mut t, &format!("\x1b[?{mode}$p")), format!("\x1b[?{mode};{}$y", 3 - state));
        t.feed(b"\x1bc");
        assert_eq!(reply(&mut t, &format!("\x1b[?{mode}$p")), format!("\x1b[?{mode};{state}$y"), "after RIS");
    }
}

#[test]
fn in_band_resize_reports() {
    let mut t = term(80, 24);
    t.set_cell_size(10, 20);
    t.resize(70, 20);
    assert!(!t.has_output());
    // The current size right away, then each change.
    assert_eq!(reply(&mut t, "\x1b[?2048h"), "\x1b[48;20;70;400;700t");
    t.resize(60, 10);
    assert_eq!(t.take_output(), b"\x1b[48;10;60;200;600t");
    t.resize(60, 10);
    assert!(!t.has_output());
    t.feed(b"\x1b[?2048l");
    t.resize(50, 10);
    assert!(!t.has_output());
}

#[test]
fn win32_input_mode() {
    use accela_vt::input::{InputModes, Key, KeyAction, KeyEvent, Mods, encode_key};
    let mut t = term(80, 24);
    let ev = KeyEvent { key: Key::Up, mods: Mods::NONE, text: None, action: KeyAction::Release };
    // What ConPTY sends first.
    t.feed(b"\x1b[?9001h\x1b[?1004h\x1b[>1u");
    assert!(t.modes().win32_input && t.modes().focus_events);
    let m = InputModes::from_term(&t);
    assert!(m.wants_release());
    assert_eq!(encode_key(&ev, &m).unwrap(), b"\x1b[38;72;0;0;256;1_");
    t.feed(b"\x1b[?9001l");
    assert_eq!(encode_key(&ev, &InputModes::from_term(&t)), None);
}

#[test]
fn modify_other_keys_mode() {
    let mut t = term(80, 24);
    let level = |t: &mut Term, s: &str| {
        let r = reply(t, &format!("{s}\x1b[?4m"));
        assert_eq!(r, format!("\x1b[>4;{}m", t.modes().modify_other_keys));
        t.modes().modify_other_keys
    };
    assert_eq!(level(&mut t, ""), 0);
    for reset in ["\x1b[>4m", "\x1b[>4;0m", "\x1b[>m", "\x1b[>4n", "\x1bc"] {
        assert_eq!(level(&mut t, "\x1b[>4;2m"), 2);
        assert_eq!(level(&mut t, reset), 0, "{reset:?}");
    }
    assert_eq!(level(&mut t, "\x1b[>4;1m"), 1);
    assert_eq!(level(&mut t, "\x1b[>4;9m"), 2);
    // None of it is SGR.
    t.feed(b"x");
    assert_eq!(t.screen()[0].cells[0].attrs, accela_vt::Attrs::default());
}

#[test]
fn unsupported_extensions_are_ignored() {
    let mut t = term(20, 2);
    // Other key modifier options, pointer shapes, title and color stacks, images of iTerm2.
    let ignored = "\x1b[>1;2m\x1b[?1m\x1b[>2n\x1b]22;pointer\x07\x1b]22;?__current__\x1b\\\x1b[#P\x1b[#Q\
                   \x1b]1337;File=name=x;inline=1:AAAA\x07\x1b[?1001s\x1b[?1001r\x1b]1;icon\x07\x1b[1#{\x1b[#}";
    assert_eq!(reply(&mut t, ignored), "");
    assert!(t.take_events().is_empty());
    t.feed(b"x");
    assert_eq!(t.screen_text(), ["x", ""]);
    assert_eq!(t.screen()[0].cells[0].attrs, accela_vt::Attrs::default());
}

#[test]
fn synchronized_output_mode() {
    let mut t = term(10, 2);
    t.feed(b"\x1b[?2026h");
    assert!(t.modes().synchronized);
    t.feed(b"\x1b[?2026l");
    assert!(!t.modes().synchronized);
}

#[test]
fn mouse_modes() {
    let mut t = term(10, 2);
    t.feed(b"\x1b[?1002h\x1b[?1006h");
    assert_eq!(t.modes().mouse, MouseTracking::ButtonEvent);
    assert_eq!(t.modes().mouse_encoding, MouseEncoding::Sgr);
    t.feed(b"\x1b[?1003h");
    assert_eq!(t.modes().mouse, MouseTracking::AnyEvent);
    t.feed(b"\x1b[?1003l\x1b[?1006l");
    assert_eq!(t.modes().mouse, MouseTracking::None);
    assert_eq!(t.modes().mouse_encoding, MouseEncoding::X10);
}

#[test]
fn focus_reporting() {
    let mut t = term(10, 2);
    t.focus_changed(true);
    assert!(t.take_output().is_empty());
    t.feed(b"\x1b[?1004h");
    t.focus_changed(false);
    t.focus_changed(true);
    assert_eq!(t.take_output(), b"\x1b[O\x1b[I");
}

// ---- DCS queries ----

#[test]
fn decrqss() {
    let mut t = term(80, 24);
    assert_eq!(reply(&mut t, "\x1b[1;38;5;100m\x1bP$qm\x1b\\"), "\x1bP1$r0;1;38:5:100m\x1b\\");
    assert_eq!(reply(&mut t, "\x1b[3;20r\x1bP$qr\x1b\\"), "\x1bP1$r3;20r\x1b\\");
    assert_eq!(reply(&mut t, "\x1b[5 q\x1bP$q q\x1b\\"), "\x1bP1$r5 q\x1b\\");
    assert_eq!(reply(&mut t, "\x1bP$qzz\x1b\\"), "\x1bP0$r\x1b\\");
    // How neovim detects truecolor and styled underlines: the color comes back in one piece.
    assert_eq!(reply(&mut t, "\x1b[0m\x1b[48;2;1;2;3m\x1bP$qm\x1b\\"), "\x1bP1$r0;48:2:1:2:3m\x1b\\");
    assert_eq!(reply(&mut t, "\x1b[0m\x1b[4:3;58:5:9m\x1bP$qm\x1b\\"), "\x1bP1$r0;4:3;58:5:9m\x1b\\");
}

#[test]
fn xtgettcap() {
    let hex = |s: &str| s.bytes().map(|b| format!("{b:02X}")).collect::<String>();
    let mut t = term(80, 24);
    assert_eq!(
        reply(&mut t, &format!("\x1bP+q{}\x1b\\", hex("TN"))),
        format!("\x1bP1+r{}={}\x1b\\", hex("TN"), hex("xterm-256color"))
    );
    assert_eq!(reply(&mut t, &format!("\x1bP+q{}\x1b\\", hex("Tc"))), format!("\x1bP1+r{}\x1b\\", hex("Tc")));
    assert_eq!(reply(&mut t, &format!("\x1bP+q{}\x1b\\", hex("nope"))), format!("\x1bP0+r{}\x1b\\", hex("nope")));
    for (cap, value) in [
        ("Ms", "\x1b]52;%p1%s;%p2%s\x07"),
        ("Su", ""),
        ("Smulx", "\x1b[4:%p1%dm"),
        ("RGB", "8/8/8"),
        ("indn", "\x1b[%p1%dS"),
    ] {
        let expected = if value.is_empty() { hex(cap) } else { format!("{}={}", hex(cap), hex(value)) };
        assert_eq!(reply(&mut t, &format!("\x1bP+q{}\x1b\\", hex(cap))), format!("\x1bP1+r{expected}\x1b\\"));
    }
    // Several caps in one request get one reply each.
    let r = reply(&mut t, &format!("\x1bP+q{};{}\x1b\\", hex("Co"), hex("RGB")));
    assert_eq!(r.matches("\x1bP1+r").count(), 2);
}

#[test]
fn oversized_dcs_is_dropped() {
    let mut t = term(80, 24);
    let big = "A".repeat(100_000);
    assert_eq!(reply(&mut t, &format!("\x1bP$q{big}\x1b\\")), "");
    // The parser is still in a sane state afterwards.
    assert_eq!(reply(&mut t, "\x1b[5n"), "\x1b[0n");
}

// ---- colors ----

#[test]
fn color_queries_follow_request_terminator() {
    let mut t = term(80, 24);
    let bg = t.background().to_xparse();
    assert_eq!(reply(&mut t, "\x1b]11;?\x07"), format!("\x1b]11;{bg}\x07"));
    assert_eq!(reply(&mut t, "\x1b]11;?\x1b\\"), format!("\x1b]11;{bg}\x1b\\"));
    let fg = t.foreground().to_xparse();
    // "10;?;?" asks for fg then bg.
    assert_eq!(reply(&mut t, "\x1b]10;?;?\x07"), format!("\x1b]10;{fg}\x07\x1b]11;{bg}\x07"));
}

#[test]
fn palette_set_query_reset() {
    let mut t = term(80, 24);
    t.feed(b"\x1b]4;1;#102030\x07");
    assert_eq!(t.palette(1), Rgb(0x10, 0x20, 0x30));
    assert_eq!(reply(&mut t, "\x1b]4;1;?\x07"), "\x1b]4;1;rgb:1010/2020/3030\x07");
    t.feed(b"\x1b]104;1\x07");
    assert_eq!(t.palette(1), t.theme().palette[1]);
    t.feed(b"\x1b]11;rgb:ff/ff/ff\x07");
    assert_eq!(t.background(), Rgb(255, 255, 255));
    t.feed(b"\x1b]111\x07");
    assert_eq!(t.background(), t.theme().background);
}

#[test]
fn whole_palette_in_one_sequence() {
    let mut t = term(80, 24);
    let spec = (0..256).map(|i| format!("{i};#0000{i:02x}")).collect::<Vec<_>>().join(";");
    t.feed(format!("\x1b]4;{spec}\x1b\\").as_bytes());
    assert!((0..=255).all(|i| t.palette(i) == Rgb(0, 0, i)));
    t.feed(b"\x1b]104\x07");
    assert_eq!(t.palette(255), t.theme().palette[255]);
}

#[test]
fn cursor_color() {
    let mut t = term(80, 24);
    let theme = t.theme().cursor.to_xparse();
    assert_eq!(reply(&mut t, "\x1b]12;?\x07"), format!("\x1b]12;{theme}\x07"));
    assert_eq!(reply(&mut t, "\x1b]12;#ff8000\x07\x1b]12;?\x07"), "\x1b]12;rgb:ffff/8080/0000\x07");
    t.feed(b"\x1b]112\x07");
    assert_eq!(t.cursor_color(), t.theme().cursor);
}

#[test]
fn a_new_theme_keeps_what_programs_changed() {
    let mut t = term(80, 24);
    t.feed(b"\x1b[?2031h\x1b]4;1;#010203\x07\x1b]10;#040506\x07");
    t.take_dirty();
    let mut theme = t.theme().clone();
    theme.background = Rgb(250, 250, 250);
    theme.foreground = Rgb(1, 1, 1);
    theme.palette[2] = Rgb(9, 9, 9);
    t.set_theme(theme.clone());
    assert!(t.take_dirty());
    assert_eq!(t.take_output(), b"\x1b[?997;2n");
    assert_eq!((t.palette(1), t.foreground()), (Rgb(1, 2, 3), Rgb(4, 5, 6)));
    assert_eq!((t.palette(2), t.background()), (Rgb(9, 9, 9), Rgb(250, 250, 250)));
    // Same brightness: nothing to tell.
    theme.background = Rgb(240, 240, 240);
    t.set_theme(theme.clone());
    assert!(!t.has_output());
    // The program set its own background, so the theme's brightness doesn't show.
    t.feed(b"\x1b]11;#ffffff\x07");
    theme.background = Rgb(0, 0, 0);
    t.set_theme(theme);
    assert!(!t.has_output());
    // Undoing the changes goes back to the new theme.
    t.feed(b"\x1b]104\x07\x1b]110\x07\x1b]111\x07");
    assert_eq!((t.palette(2), t.foreground(), t.background()), (Rgb(9, 9, 9), Rgb(1, 1, 1), Rgb(0, 0, 0)));
}

#[test]
fn color_scheme_query() {
    // Default theme is dark.
    assert_eq!(reply_fresh("\x1b[?996n"), "\x1b[?997;1n");
    let mut t = term(80, 24);
    t.feed(b"\x1b]11;#ffffff\x07");
    assert_eq!(reply(&mut t, "\x1b[?996n"), "\x1b[?997;2n");
}

#[test]
fn color_scheme_change_notifications() {
    let mut t = term(80, 24);
    t.feed(b"\x1b[?2031h");
    let mut light = t.theme().clone();
    light.background = Rgb(250, 250, 250);
    t.set_theme(light);
    assert_eq!(t.take_output(), b"\x1b[?997;2n");
}

// ---- OSC ----

#[test]
fn title_is_sanitized_and_capped() {
    let mut t = term(80, 24);
    t.feed(b"\x1b]0;hi\x08there\x07");
    assert_eq!(t.title(), "hithere");
    t.feed(format!("\x1b]2;{}\x07", "x".repeat(5000)).as_bytes());
    assert!(t.title().chars().count() <= 1024);
    assert!(t.take_events().iter().any(|e| matches!(e, Event::Title(_))));
}

#[test]
fn title_stack() {
    let mut t = term(80, 24);
    t.feed(b"\x1b]2;one\x07\x1b[22t\x1b]2;two\x07\x1b[23t");
    assert_eq!(t.title(), "one");
}

#[test]
fn clipboard_write_allowed_read_refused() {
    let mut t = term(80, 24);
    t.feed(b"\x1b]52;c;aGVsbG8=\x07");
    assert_eq!(t.take_events(), [Event::Clipboard { target: 'c', data: "hello".into() }]);
    // Query: no reply, no event.
    assert_eq!(reply(&mut t, "\x1b]52;c;?\x07"), "");
    assert!(t.take_events().is_empty());
    // Invalid base64 is ignored.
    t.feed(b"\x1b]52;c;!!!\x07");
    assert!(t.take_events().is_empty());
}

#[test]
fn large_clipboard_writes_arrive_whole() {
    let mut t = term(80, 24);
    let text = "0123456789".repeat(20_000);
    t.feed(format!("\x1b]52;c;{}\x07", base64_encode(text.as_bytes())).as_bytes());
    assert_eq!(t.take_events(), [Event::Clipboard { target: 'c', data: text }]);
    // Past the limit nothing is copied: half a document would go unnoticed.
    t.feed(format!("\x1b]52;c;{}\x07", base64_encode(&vec![b'x'; 3 << 20])).as_bytes());
    assert!(t.take_events().is_empty());
    assert_eq!(reply(&mut t, "\x1b[5n"), "\x1b[0n");
}

#[test]
fn a_flood_of_bells_is_one_event() {
    let mut t = term(80, 24);
    t.feed(&[7; 1000]);
    assert_eq!(t.take_events(), [Event::Bell]);
}

#[test]
fn hyperlinks() {
    let mut t = term(20, 1);
    t.feed(b"\x1b]8;id=x;https://example.com\x1b\\link\x1b]8;;\x1b\\ plain");
    let l = t.hyperlink_at(0, 0).expect("link");
    assert_eq!(l.uri, "https://example.com");
    assert_eq!(l.id.as_deref(), Some("x"));
    assert!(t.hyperlink_at(0, 3).is_some());
    assert!(t.hyperlink_at(0, 5).is_none());
}

#[test]
fn hyperlink_table_is_bounded() {
    let mut t = term(20, 1);
    for i in 0..10_000 {
        t.feed(format!("\x1b]8;;https://e.com/{i}\x07x\x1b]8;;\x07").as_bytes());
    }
    // No panic, and oversized URIs are rejected outright.
    t.feed(format!("\r\x1b[2K\x1b]8;;https://{}\x07y", "a".repeat(5000)).as_bytes());
    assert_eq!(t.screen_text(), ["y"]);
    assert!(t.hyperlink_at(0, 0).is_none());
}

#[test]
fn hyperlinks_never_run_out() {
    // A long session shows more links than the table holds; those out of the scrollback
    // make room for new ones, and the ones still there keep pointing to the right place.
    let mut t = Term::with_scrollback(20, 5, 100);
    for i in 0..60_000 {
        t.feed(format!("\x1b]8;;https://e.com/{i}\x07{i}\x1b[58;5;{}mu\x1b[59m\x1b]8;;\x07\r\n", i % 256).as_bytes());
    }
    for _ in 0..2 {
        for row in 0..4 {
            let mut text = String::new();
            t.visible_row(row).text(0, 5, &mut text);
            for col in [0, 5] {
                assert_eq!(t.hyperlink_at(row, col).unwrap().uri, format!("https://e.com/{text}"));
            }
        }
        t.scroll_display(100);
    }
}

#[test]
fn working_directory_forms() {
    let mut t = term(80, 24);
    for (osc, path, host) in [
        ("7;file://box/home/me/a%20b", "/home/me/a b", Some("box")),
        ("7;file:///home/me", "/home/me", None),
        ("7;file://localhost/x", "/x", Some("localhost")),
        // Decoded once, and only the path.
        ("7;file://a%20b/100%2525", "/100%25", Some("a%20b")),
        ("7;file://box/a;b;c", "/a;b;c", Some("box")),
        ("7;file://box", "/", Some("box")),
        // Windows.
        ("7;file:///C:/Users/x", "C:/Users/x", None),
        ("7;file://PC/C:/Users/x%20y", "C:/Users/x y", Some("PC")),
        ("7;file:///c%3A/x", "c:/x", None),
        ("7;file://D:/x", "D:/x", None),
        ("7;file://wsl.localhost/Ubuntu/home/x", "/Ubuntu/home/x", Some("wsl.localhost")),
        // Not percent-encoded.
        ("7;kitty-shell-cwd://box/a%20b", "/a%20b", Some("box")),
        ("7;/plain/path", "/plain/path", None),
        // ConEmu and Windows Terminal, with and without quotes.
        ("9;9;\"C:\\Program Files\"", "C:\\Program Files", None),
        ("9;9;D:\\a;b", "D:\\a;b", None),
        ("9;9;\\\\wsl.localhost\\Ubuntu\\home", "\\\\wsl.localhost\\Ubuntu\\home", None),
    ] {
        t.feed(format!("\x1b]{osc}\x07").as_bytes());
        assert_eq!((t.cwd(), t.cwd_host()), (Some(path), host), "{osc}");
        assert_eq!(t.take_events(), [Event::Cwd(path.into())], "{osc}");
    }
    // Reported again at each prompt: only changes are news. An empty one is a mistake.
    t.feed(b"\x1b]9;9;\\\\wsl.localhost\\Ubuntu\\home\x07\x1b]7;\x07\x1b]7\x07");
    assert!(t.take_events().is_empty());
    // Same path on another machine.
    t.feed(b"\x1b]7;file://a/x\x07\x1b]7;file://b/x\x07");
    assert_eq!(t.take_events().len(), 2);
}

#[test]
fn progress_reports() {
    let mut t = term(80, 24);
    let mut step = |osc: &str| {
        t.feed(format!("\x1b]{osc}\x1b\\").as_bytes());
        let events = t.take_events();
        assert!(events.is_empty() || events == [Event::Progress(t.progress())], "{events:?}");
        (t.progress().map(|p| (p.state, p.percent)), events.len())
    };
    use ProgressState::*;
    assert_eq!(step("9;4;1;30"), (Some((Normal, 30)), 1));
    assert_eq!(step("9;4;1;30"), (Some((Normal, 30)), 0));
    assert_eq!(step("9;4;1;250"), (Some((Normal, 100)), 1));
    assert_eq!(step("9;4;1;30"), (Some((Normal, 30)), 1));
    // The bar stays where it was unless told otherwise.
    assert_eq!(step("9;4;2"), (Some((Error, 30)), 1));
    assert_eq!(step("9;4;4;50"), (Some((Warning, 50)), 1));
    assert_eq!(step("9;4;3;0"), (Some((Indeterminate, 50)), 1));
    // Nonsense changes nothing.
    assert_eq!(step("9;4;7;1"), (Some((Indeterminate, 50)), 0));
    assert_eq!(step("9;4;x"), (Some((Indeterminate, 50)), 0));
    assert_eq!(step("9;4;1;-5"), (Some((Indeterminate, 50)), 0));
    assert_eq!(step("9;4;0"), (None, 1));
    assert_eq!(step("9;4;0;0"), (None, 0));
    assert_eq!(step("9;4;1;"), (Some((Normal, 0)), 1));
    assert_eq!(step("9;4;"), (None, 1));
    // The program died: neither a reset nor the shell's prompt shows it any longer.
    assert_eq!(step("9;4;3").1, 1);
    t.feed(b"\x1bc");
    assert_eq!((t.progress(), t.take_events()), (None, vec![Event::Progress(None)]));
    t.feed(b"\x1b]9;4;1;5\x07");
    assert_eq!(t.progress(), Some(Progress { state: Normal, percent: 5 }));
    t.feed(b"\x1b]133;D;1\x07\x1b]133;A\x07");
    assert_eq!(t.progress(), None);
}

#[test]
fn conemu_commands_are_no_notifications() {
    let mut t = term(80, 24);
    t.feed(b"\x1b]9;1;500\x07\x1b]9;2;box\x07\x1b]9;3;tab\x07\x1b]9;12\x07\x1b]9;4;0;0\x07");
    let bodies = |t: &mut Term| -> Vec<String> {
        let notes = t.take_events().into_iter();
        notes.map(|e| if let Event::Notify { body, .. } = e { body } else { panic!("{e:?}") }).collect()
    };
    assert_eq!(bodies(&mut t), ["12"]);
    t.feed(b"\x1b]9;4 tests failed; 13 passed\x07\x1b]9;42;x\x07\x1b]9;\x07");
    assert_eq!(bodies(&mut t), ["4 tests failed; 13 passed", "42;x"]);
}

#[test]
fn default_cursor_style() {
    use CursorShape::*;
    let mut t = term(5, 1);
    let style = |t: &Term| (t.cursor_shape(), t.modes().cursor_blink);
    assert_eq!(style(&t), (Block, false));
    t.set_default_cursor(Bar, true);
    assert_eq!(style(&t), (Bar, true));
    // A program's choice holds until it gives it back, one way or another.
    for undo in ["\x1b[0 q", "\x1b[ q", "\x1b[!p", "\x1bc"] {
        t.feed(b"\x1b[4 q");
        assert_eq!(style(&t), (Underline, false));
        t.set_default_cursor(Bar, true);
        assert_eq!(style(&t), (Underline, false));
        t.feed(undo.as_bytes());
        assert_eq!(style(&t), (Bar, true), "{undo:?}");
    }
    assert_eq!(reply(&mut t, "\x1bP$q q\x1b\\"), "\x1bP1$r5 q\x1b\\");
    // `cnorm` in terminfo: any program using curses leaves with it.
    t.feed(b"\x1b[?12l\x1b[?25h");
    assert_eq!(style(&t), (Bar, true));
    t.feed(b"\x1b[1 q\x1b[?12l");
    assert_eq!(style(&t), (Block, false));
    t.feed(b"\x1b[?12h");
    assert_eq!(style(&t), (Block, true));
    // Unknown styles are not the default.
    t.feed(b"\x1b[2 q\x1b[9 q");
    assert_eq!(style(&t), (Block, false));
}

#[test]
fn cwd_and_notifications() {
    let mut t = term(80, 24);
    t.feed(b"\x1b]7;file://host/home/me/my%20dir\x07");
    assert_eq!(t.cwd(), Some("/home/me/my dir"));
    t.feed(b"\x1b]9;build done\x07\x1b]9;4;1;50\x07\x1b]777;notify;Title;Body\x07");
    let ev = t.take_events();
    assert!(ev.contains(&Event::Notify { title: String::new(), body: "build done".into() }));
    assert!(ev.contains(&Event::Notify { title: "Title".into(), body: "Body".into() }));
    assert_eq!(ev.iter().filter(|e| matches!(e, Event::Notify { .. })).count(), 2);
}

// ---- kitty keyboard protocol ----

#[test]
fn kitty_keyboard_stack() {
    let mut t = term(80, 24);
    assert_eq!(reply(&mut t, "\x1b[?u"), "\x1b[?0u");
    t.feed(b"\x1b[>1u\x1b[>3u");
    assert_eq!(t.kitty_keyboard_flags(), 3);
    t.feed(b"\x1b[<u");
    assert_eq!(t.kitty_keyboard_flags(), 1);
    t.feed(b"\x1b[=8;2u");
    assert_eq!(t.kitty_keyboard_flags(), 9);
    t.feed(b"\x1b[=1;3u");
    assert_eq!(t.kitty_keyboard_flags(), 8);
    t.feed(b"\x1b[<99u");
    assert_eq!(t.kitty_keyboard_flags(), 0);
}

#[test]
fn kitty_keyboard_stacks_are_per_screen() {
    let mut t = term(80, 24);
    t.feed(b"\x1b[>1u\x1b[?1049h");
    assert_eq!(t.kitty_keyboard_flags(), 0);
    t.feed(b"\x1b[>8u\x1b[?1049l");
    assert_eq!(t.kitty_keyboard_flags(), 1);
}

#[test]
fn kitty_keyboard_stack_is_bounded() {
    let mut t = term(80, 24);
    for _ in 0..1000 {
        t.feed(b"\x1b[>1u");
    }
    t.feed(b"\x1b[<16u");
    assert_eq!(t.kitty_keyboard_flags(), 0);
}

// ---- limits ----

#[test]
fn resize_is_clamped() {
    // A UI bug (or a bogus window size) must not allocate gigabytes.
    let mut t = term(80, 24);
    t.resize(1_000_000, 2);
    assert_eq!(t.cols(), 4096);
    t.resize(2, 1_000_000);
    assert_eq!(t.rows(), 2048);
    t.resize(0, 0);
    assert_eq!((t.cols(), t.rows()), (1, 1));
    t.feed("日本語".as_bytes());
}
