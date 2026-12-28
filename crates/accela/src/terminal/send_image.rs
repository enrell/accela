//! Pasting a picture into a program on the other side of an `ssh`. That program can't see
//! this machine's clipboard, but opencode, Claude Code and others take the path of a file: the
//! picture is copied over there, and what gets pasted is where it is.

use super::keyboard::quote_path;
use super::{Input, TerminalEvent, TerminalView};
use accela_sys::profiles::ShellKind;
use accela_sys::ssh::{self, Target};
use gpui::{ClipboardEntry, ClipboardItem, Context, ImageFormat, SharedString};
use std::path::{Path, PathBuf};

/// Pictures sent at once, when files are dropped.
const MAX_FILES: usize = 8;

/// A picture to send, not read or converted yet: that is done off the UI thread.
enum Source {
    Clipboard(gpui::Image),
    File(PathBuf),
}

impl Source {
    /// The bytes and the extension they go with.
    fn load(self) -> std::io::Result<(Vec<u8>, String)> {
        match self {
            Source::File(path) => {
                if path.metadata()?.len() > ssh::MAX_BYTES as u64 {
                    return Err(std::io::ErrorKind::FileTooLarge.into());
                }
                let extension = picture_extension(&path).unwrap_or_default();
                Ok((std::fs::read(path)?, extension))
            }
            Source::Clipboard(image) => {
                let extension = match image.format {
                    ImageFormat::Png => "png",
                    ImageFormat::Jpeg => "jpg",
                    ImageFormat::Webp => "webp",
                    ImageFormat::Gif => "gif",
                    ImageFormat::Svg => "svg",
                    // Large, and few programs take them.
                    ImageFormat::Bmp => return Ok((to_png(&image.bytes, image::ImageFormat::Bmp)?, "png".into())),
                    ImageFormat::Tiff => return Ok((to_png(&image.bytes, image::ImageFormat::Tiff)?, "png".into())),
                };
                Ok((image.bytes, extension.into()))
            }
        }
    }
}

fn to_png(bytes: &[u8], format: image::ImageFormat) -> std::io::Result<Vec<u8>> {
    let mut png = std::io::Cursor::new(Vec::new());
    let image = image::load_from_memory_with_format(bytes, format).map_err(std::io::Error::other)?;
    image.write_to(&mut png, image::ImageFormat::Png).map_err(std::io::Error::other)?;
    Ok(png.into_inner())
}

/// The extension of a picture, in lower case.
fn picture_extension(path: &Path) -> Option<String> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    ["png", "jpg", "jpeg", "gif", "webp", "avif", "svg"].contains(&extension.as_str()).then_some(extension)
}

/// A picture file on this machine. Network paths are left alone: touching one the clipboard
/// names would send the user's credentials there.
fn is_picture(path: &Path) -> bool {
    let network = path.to_str().is_none_or(|p| p.starts_with(r"\\") || p.starts_with("//"));
    path.is_absolute() && !network && picture_extension(path).is_some() && path.is_file()
}

/// The picture in the clipboard, or the file copied in a file manager, which comes as its path.
fn picture_in(item: &ClipboardItem) -> Option<Source> {
    let text = item.text().unwrap_or_default();
    if !text.is_empty() {
        return Some(PathBuf::from(text)).filter(|p| is_picture(p)).map(Source::File);
    }
    item.entries().iter().find_map(|e| match e {
        ClipboardEntry::Image(image) if !image.bytes.is_empty() => Some(Source::Clipboard(image.clone())),
        _ => None,
    })
}

impl TerminalView {
    pub(super) fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        let item = cx.read_from_clipboard();
        if let Some(target) = self.ssh_target()
            && let Some(picture) = item.as_ref().and_then(picture_in)
        {
            return self.send_images(target, vec![picture], cx);
        }
        self.paste(item.and_then(|i| i.text()), cx);
    }

    /// True if these are pictures and they are on their way to another machine.
    pub(super) fn send_image_files(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) -> bool {
        let Some(target) = self.ssh_target() else { return false };
        if paths.is_empty() || paths.len() > MAX_FILES || !paths.iter().all(|p| is_picture(p)) {
            return false;
        }
        self.send_images(target, paths.iter().cloned().map(Source::File).collect(), cx);
        true
    }

    /// Where the `ssh` in this pane goes, if what runs there takes pastes.
    fn ssh_target(&self) -> Option<Target> {
        let process = self.process.as_ref().filter(|p| p.name == "ssh")?;
        Target::parse(&process.cmdline).filter(|_| self.term.modes().bracketed_paste)
    }

    #[cfg(test)]
    pub fn on_ssh(&self) -> bool {
        self.ssh_target().is_some()
    }

    fn send_images(&mut self, target: Target, pictures: Vec<Source>, cx: &mut Context<Self>) {
        let pid = self.process.as_ref().map(|p| p.pid);
        let dir = pid.and_then(accela_sys::process::cwd).or_else(|| self.local_cwd.clone().map(PathBuf::from));
        let host = target.host();
        let what = if pictures.len() == 1 { "image" } else { "images" };
        cx.emit(TerminalEvent::Toast("server", format!("Sending the {what} to {host}…").into()));
        let sent = cx.background_executor().spawn(async move {
            let send = |picture: Source| {
                let (bytes, extension) = picture.load()?;
                ssh::send(&target, &bytes, &extension, dir.as_deref())
            };
            pictures.into_iter().map(send).collect::<std::io::Result<Vec<String>>>()
        });
        cx.spawn(async move |this, cx| {
            let sent = sent.await;
            let _ = this.update(cx, |view, cx| {
                let toast = |text: String| TerminalEvent::Toast("server", SharedString::from(text));
                match sent {
                    Ok(paths) => {
                        let paths: Vec<String> =
                            paths.iter().map(|p| quote_path(Path::new(p), ShellKind::Bash)).collect();
                        let paths = paths.join(" ");
                        // Something else may be running by now, on this machine even.
                        if view.ssh_target().is_some() && view.process.as_ref().map(|p| p.pid) == pid {
                            view.apply_input(&Input::Paste(paths), cx);
                        } else {
                            cx.emit(toast(format!("The {what} went to {host}: {paths}")));
                        }
                    }
                    Err(e) => cx.emit(toast(format!("Couldn't send the {what} to {host}: {e}"))),
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitmaps_become_png() {
        let mut bmp = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(3, 2).write_to(&mut bmp, image::ImageFormat::Bmp).unwrap();
        let image = gpui::Image::from_bytes(ImageFormat::Bmp, bmp.into_inner());
        let (bytes, extension) = Source::Clipboard(image).load().unwrap();
        assert_eq!((accela_vt::graphics::png_size(&bytes), extension.as_str()), (Some((3, 2)), "png"));
    }

    #[test]
    fn only_pictures_on_this_machine() {
        let dir = std::env::temp_dir().join(format!("accela-pictures-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (picture, text) = (dir.join("a b.PNG"), dir.join("notes.txt"));
        std::fs::write(&picture, b"x").unwrap();
        std::fs::write(&text, b"x").unwrap();
        assert!(is_picture(&picture) && !is_picture(&text) && !is_picture(&dir.join("missing.png")));
        assert!(!is_picture(Path::new("a.png")) && !is_picture(Path::new(r"\\server\share\a.png")));
        let found = |s: &str| picture_in(&ClipboardItem::new_string(s.into())).is_some();
        assert!(found(picture.to_str().unwrap()) && !found("some text") && !found(""));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
