use super::*;

pub(super) enum ResultArt {
    Cancelled,
    Image(String),
    Matches(Vec<grid::Match>),
    Gallery(grid::Page, usize, Option<u64>),
    Connected(bool),
    KeyStatus(bool),
}

type Response = Result<ResultArt, &'static str>;

impl Launcher {
    pub(super) fn finish_art(&mut self, ticket: &Arc<()>, result: Response, cx: &mut Cx) {
        if !self.art_current() || !self.artwork.pending(ticket) {
            return;
        }
        let a = &mut self.artwork;
        a.cancel();
        match result {
            Err(grid::MISSING) => {
                a.connected = false;
                a.screen = Screen::Key;
            }
            Err(message) => a.error = Some(message),
            Ok(ResultArt::Image(hash)) => a.change(Some(hash), cx),
            Ok(ResultArt::Matches(items)) => {
                a.matches = items;
                a.match_page = 0;
                a.screen = Screen::Search;
                a.connected = true;
            }
            Ok(ResultArt::Gallery(page, n, id)) => {
                a.clear_page(cx);
                a.page = Some(page);
                a.number = n;
                a.game_id = id;
                a.screen = Screen::Gallery;
                a.connected = true;
            }
            Ok(ResultArt::KeyStatus(connected)) => a.connected = connected,
            Ok(ResultArt::Connected(connected)) => {
                a.matches.clear();
                a.match_page = 0;
                a.game_id = None;
                a.clear_page(cx);
                a.connected = connected;
                if connected {
                    self.grid_edit(Edit::Browse, cx);
                }
            }
            Ok(ResultArt::Cancelled) => {}
        }
        cx.notify();
    }

    fn art_job(
        &mut self,
        status: &'static str,
        job: impl FnOnce() -> Response + Send + 'static,
        cx: &mut Cx,
    ) {
        let ticket = self.artwork.start(status);
        let work = cx.background_spawn(async move { job() });
        cx.spawn(async move |weak, cx| {
            let result = work.await;
            let _ = weak.update(cx, |app, cx| app.finish_art(&ticket, result, cx));
        })
        .detach();
    }

    pub(super) fn pick_art(&mut self, cx: &mut Cx) {
        let slot = self.artwork.slot;
        let ticket = self.artwork.start("Подготовка изображения…");
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Выбрать изображение".into()),
        });
        cx.spawn(async move |weak, cx| {
            let result = match picker.await {
                Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                    if !weak
                        .update(cx, |a, _| a.art_current() && a.artwork.pending(&ticket))
                        .unwrap_or(false)
                    {
                        return;
                    }
                    let path = paths.remove(0);
                    cx.background_executor()
                        .spawn(async move { files::import(&path, slot).map(ResultArt::Image) })
                        .await
                }
                Ok(Ok(None)) => Ok(ResultArt::Cancelled),
                Ok(Ok(Some(paths))) if paths.is_empty() => Ok(ResultArt::Cancelled),
                _ => Err("Не удалось открыть окно выбора изображения."),
            };
            let _ = weak.update(cx, |app, cx| app.finish_art(&ticket, result, cx));
        })
        .detach();
    }

    pub(super) fn grid_edit(&mut self, edit: Edit, cx: &mut Cx) {
        let a = &mut self.artwork;
        let slot = a.slot;
        let steam = self.games[a.i].steam;
        match edit {
            Edit::Key => {
                a.screen = Screen::Key;
                self.art_job(
                    "Проверяем подключение…",
                    || Ok(ResultArt::KeyStatus(grid::configured())),
                    cx,
                );
            }
            Edit::GetKey => cx.open_url("https://www.steamgriddb.com/profile/preferences"),
            Edit::Connect => {
                let Some(key) = cx
                    .read_from_clipboard()
                    .and_then(|i| i.text())
                    .map(zeroize::Zeroizing::new)
                else {
                    a.error = Some("Скопируйте ключ API в буфер обмена.");
                    return;
                };
                a.writing_key = true;
                self.art_job(
                    "Проверяем ключ SteamGridDB…",
                    move || grid::connect(&key).map(|_| ResultArt::Connected(true)),
                    cx,
                );
            }
            Edit::Disconnect => {
                a.writing_key = true;
                self.art_job(
                    "Удаляем ключ…",
                    || grid::disconnect().map(|_| ResultArt::Connected(false)),
                    cx,
                );
            }
            Edit::Search | Edit::Find => {
                a.screen = Screen::Search;
                let query = a.query.text.trim().to_owned();
                if query.is_empty() {
                    a.error = Some("Введите название игры.");
                    return;
                }
                self.art_job(
                    "Ищем игры…",
                    move || grid::search(&query).map(ResultArt::Matches),
                    cx,
                );
            }
            Edit::MatchPage(n) => {
                if n < a.matches.len().div_ceil(6) {
                    a.match_page = n;
                }
            }
            Edit::Browse | Edit::Page(_) | Edit::Match(_) => {
                let game = match edit {
                    Edit::Match(index) => {
                        let Some(found) = a.matches.get(index) else {
                            return;
                        };
                        Some(found.id)
                    }
                    _ => a.game_id,
                };
                if game.is_none() && steam == 0 {
                    self.grid_edit(Edit::Search, cx);
                    return;
                }
                let number = match edit {
                    Edit::Page(n) => n,
                    _ => 0,
                };
                if !matches!(edit, Edit::Match(_)) {
                    a.screen = Screen::Gallery;
                }
                self.art_job(
                    "Загружаем варианты SteamGridDB…",
                    move || {
                        if matches!(edit, Edit::Browse) && !grid::configured() {
                            return Err(grid::MISSING);
                        }
                        grid::list(slot, steam, game, number)
                            .map(|page| ResultArt::Gallery(page, number, game))
                    },
                    cx,
                );
            }
            Edit::Item(index) => {
                let Some(item) = a.page.as_ref().and_then(|p| p.items.get(index)) else {
                    return;
                };
                let url = item.url.clone();
                self.art_job(
                    "Загружаем оригинал…",
                    move || {
                        let bytes = grid::download(&url)?;
                        files::import_bytes(&bytes, slot).map(ResultArt::Image)
                    },
                    cx,
                );
            }
            _ => {}
        }
    }
}
