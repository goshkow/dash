//! Explicit gallery actions. Steam's screenshot library remains read-only.
//! Only a Steam Community page URL leaves DASH, never the photo or its path.
use super::{decode_original, gallery::State, local, original, Capture, DECODE, PAGE_SIZE};
use crate::{library, native, Cx, Launcher, P};
use gpui::{AppContext, ClipboardItem, Image, ImageFormat};
use std::{path::PathBuf, sync::Arc};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Export {
    Reveal,
    Copy,
    Save,
    Steam,
}

enum Ready {
    Cancelled,
    Folder(PathBuf),
    Clipboard(Image),
    Saved,
}

const FAILED: &str = "Снимок недоступен. Обновите галерею и попробуйте ещё раз.";
const PICKER: &str = "Не удалось открыть окно сохранения.";

fn suggested_name(game: &str, photo: &Capture) -> String {
    let title: String = game
        .chars()
        .filter(|&c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .take(52)
        .collect();
    let date = photo.date.replace([':', '/'], "-");
    let ms = photo.stamp.modified / 10_000;
    format!(
        "DASH - {} - {date}-{:02}-{:03}.png",
        title.trim(),
        ms / 1_000 % 60,
        ms % 1_000
    )
}

fn prepare(
    request: Export,
    photo: &Capture,
    destination: Option<PathBuf>,
    permit: &std::sync::Weak<()>,
) -> Result<Ready, &'static str> {
    if !photo.scope.valid() || permit.upgrade().is_none() {
        return Ok(Ready::Cancelled);
    }
    let root = if photo.local {
        library::data_path()
    } else {
        native::registered_steam_folder().ok_or(FAILED)?
    };
    let (file, path) = original(&root, photo).ok_or(FAILED)?;
    if request == Export::Reveal {
        return Ok(Ready::Folder(path));
    }
    // Reopen the exact file identity, not a thumbnail or the 2560px preview.
    // Decoding and re-encoding also discards metadata from imported JPEGs.
    let pixels = decode_original(file, photo.local)
        .ok_or(FAILED)?
        .into_rgba8();
    match request {
        Export::Copy => {
            let mut png = Vec::new();
            local::write_png(&mut png, &pixels)?;
            Ok(Ready::Clipboard(Image::from_bytes(ImageFormat::Png, png)))
        }
        Export::Save => {
            let mut path = destination.ok_or(PICKER)?;
            if path.extension().is_none() {
                path.set_extension("png");
            }
            local::export_png(&path, &pixels, permit)?;
            Ok(Ready::Saved)
        }
        _ => Err(FAILED),
    }
}

impl Launcher {
    pub(super) fn export_capture(&mut self, i: usize, pos: usize, request: Export, cx: &mut Cx) {
        let gallery = &self.rt.captures;
        let State::Ready(batch) = &gallery.state else {
            return;
        };
        let Some(n) = gallery
            .selected
            .filter(|n| gallery.page * PAGE_SIZE + n == pos)
        else {
            return;
        };
        let Some(photo) = batch.rows.get(n).filter(|p| Some(p.scope) == gallery.owner) else {
            return;
        };
        if gallery.exporting() || !self.captures_valid(i) || self.page != P::Captures(i) {
            return;
        }
        if request == Export::Steam {
            if let Some(page) = photo.steam_page() {
                self.open_link(page, cx);
                cx.notify();
            }
            return;
        }
        if self.demo {
            self.rt.captures.export_status =
                Some("Экспорт доступен для ваших снимков в библиотеке.");
            cx.notify();
            return;
        }
        let photo = photo.clone();
        let picker = (request == Export::Save).then(|| {
            let home = std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .unwrap_or_else(library::local);
            let directory = home.join("Pictures");
            let root = if directory.is_dir() {
                &directory
            } else {
                &home
            };
            cx.prompt_for_new_path(root, Some(&suggested_name(&self.games[i].title, &photo)))
        });
        let permit = Arc::new(());
        let active = Arc::downgrade(&permit);
        self.rt.captures.export = Some(permit);
        self.rt.captures.export_status = None;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = async {
                let destination = if let Some(picker) = picker {
                    match picker.await {
                        Ok(Ok(Some(path))) => Some(path),
                        Ok(Ok(None)) => return Ok(Ready::Cancelled),
                        _ => return Err(PICKER),
                    }
                } else {
                    None
                };
                if active.upgrade().is_none()
                    || !weak
                        .update(cx, |a, _| a.page == P::Captures(i) && a.captures_valid(i))
                        .unwrap_or(false)
                {
                    return Ok(Ready::Cancelled);
                }
                let guard = active.clone();
                cx.background_spawn(async move {
                    let _slot = DECODE.acquire().await.map_err(|_| FAILED)?;
                    std::panic::catch_unwind(|| prepare(request, &photo, destination, &guard))
                        .unwrap_or(Err(FAILED))
                })
                .await
            }
            .await;
            let _ = weak.update(cx, |app, cx| {
                // Closing the viewer, selecting another photo or changing
                // account invalidates this exact export, even on the same row.
                if active.upgrade().is_none()
                    || app.page != P::Captures(i)
                    || !app.captures_valid(i)
                {
                    return;
                }
                app.rt.captures.export = None;
                app.rt.captures.export_status = match result {
                    Ok(Ready::Cancelled) => None,
                    Ok(Ready::Folder(path)) => {
                        cx.reveal_path(&path);
                        None
                    }
                    Ok(Ready::Clipboard(image)) => {
                        cx.write_to_clipboard(ClipboardItem::new_image(&image));
                        Some("Снимок скопирован. Вставьте его с помощью Ctrl+V.")
                    }
                    Ok(Ready::Saved) => Some("Копия сохранена в формате PNG."),
                    Err(msg) => Some(msg),
                };
                cx.notify();
            });
        })
        .detach();
    }
}
