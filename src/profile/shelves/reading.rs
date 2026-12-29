//! A guide is opened only from a row in the current public list or showcase.
//! Its text stays with that visit. Returning to the list never refetches it.
use super::*;
use crate::{article_data::Paragraph, profile::showcases::Kind as Section};

pub(crate) struct Reading {
    pub item: guides::Item,
    pub list_y: Option<f32>,
    pub text: Option<Result<Vec<Paragraph>, &'static str>>,
    pub layout: RefCell<(u32, Vec<usize>)>,
}

impl State {
    pub(super) fn guide(&self, id: u64) -> Option<&guides::Item> {
        let Some(Ok(Data::Guides(p))) = &self.result else {
            return None;
        };
        p.items.iter().find(|r| r.id == id)
    }
}

impl Launcher {
    pub(crate) fn open_showcase_guide(&mut self, owner: u64, index: usize, file: u64, cx: &mut Cx) {
        if self.popup != D::None
            || self.profile_shelf().is_some()
            || self.profile_gallery().is_some()
            || file == 0
        {
            return;
        }
        let Some((visit, data)) = self
            .public_profile_visit()
            .filter(|(visit, _)| visit.friend == owner)
        else {
            return;
        };
        let Some(section) = data
            .showcases
            .get(index)
            .filter(|s| matches!(s.kind, Section::Guide | Section::Guides))
        else {
            return;
        };
        let Some(row) = section.items.iter().find(|i| i.guide == Some(file)) else {
            return;
        };
        if !(self.profile_game_filter())(row.app, &row.title) {
            return;
        }
        let item = guides::Item {
            id: file,
            app: row.app,
            title: row.title.clone(),
            image: row.image.clone(),
            ..Default::default()
        };
        self.rt.decorations.shelf = Some(State::new(visit, Kind::Guides, self.scroll));
        self.read_from_shelf(item, None, cx);
    }

    // A public showcase may be edited or removed while DASH is reading a guide.
    // Revalidate the actual file, not just the presence of the shelf counter.
    pub(super) fn guide_current(&self, s: &State) -> bool {
        let Some(r) = &s.reading else {
            return true;
        };
        let file = &r.item;
        if !(self.profile_game_filter())(file.app, &file.game) {
            return false;
        }
        if r.list_y.is_some() {
            return s.guide(file.id).is_some_and(|i| i.app == file.app);
        }
        self.rt.decorations.get(s.visit.friend).is_some_and(|data| {
            data.showcases
                .iter()
                .filter(|section| matches!(section.kind, Section::Guide | Section::Guides))
                .flat_map(|section| &section.items)
                .any(|i| i.guide == Some(file.id) && (i.app == 0 || i.app == file.app))
        })
    }

    pub(super) fn read_from_shelf(&mut self, item: guides::Item, list_y: Option<f32>, cx: &mut Cx) {
        if !(self.profile_game_filter())(item.app, &item.game) {
            return;
        }
        let Some(s) = self
            .rt
            .decorations
            .shelf
            .as_mut()
            .filter(|s| s.kind == Kind::Guides)
        else {
            return;
        };
        let (app, id) = (item.app, item.id);
        let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
        s.ticket = ticket;
        s.reading = Some(Reading {
            item,
            list_y,
            text: None,
            layout: RefCell::default(),
        });
        s.task = None;
        if !self.demo && !cfg!(any(test, feature = "previews")) {
            let fetch = cx
                .background_executor()
                .spawn(async move { crate::guides::read_profile(app, id) });
            s.task = Some(cx.spawn(async move |weak, cx| {
                let result = fetch.await;
                let _ = weak.update(cx, |me, cx| {
                    if me.finish_guide(ticket, result) {
                        cx.notify();
                    }
                });
            }));
        }
        self.profile_transition(0., false);
        cx.notify();
    }

    pub(super) fn finish_guide(
        &mut self,
        ticket: u64,
        result: Result<(u32, Vec<Paragraph>), &'static str>,
    ) -> bool {
        let Some(r) = self
            .profile_shelf()
            .filter(|s| s.ticket == ticket)
            .and_then(|s| s.reading.as_ref())
            .filter(|r| r.text.is_none())
        else {
            return false;
        };
        // A featured file can arrive with no app metadata. Once the detail
        // response identifies it, apply the profile's hidden-game rules to the
        // original slot too, including on return to the profile.
        let result = result.and_then(|(app, rows)| {
            if app == 0 || (r.item.app != 0 && r.item.app != app) {
                return Err("Руководство недоступно для этой игры");
            }
            Ok((app, rows))
        });
        let mut game = None;
        if let Ok((app, _)) = &result {
            let (file, missing) = (r.item.id, r.item.app == 0);
            if r.item.game.is_empty() {
                game = self
                    .games
                    .iter()
                    .find(|g| g.steam == *app)
                    .map(|g| g.title.clone());
            }
            let allowed =
                (self.profile_game_filter())(*app, game.as_deref().unwrap_or(&r.item.game));
            if missing {
                if let Some(owner) = self.profile_id() {
                    if let Some((_, _, data)) =
                        self.rt.decorations.cache.iter_mut().find(|t| t.0 == owner)
                    {
                        for i in data
                            .showcases
                            .iter_mut()
                            .flat_map(|s| &mut s.items)
                            .filter(|i| i.guide == Some(file) && i.app == 0)
                        {
                            i.app = *app;
                        }
                    }
                }
            }
            if !allowed {
                let state = self.rt.decorations.shelf.take().unwrap();
                self.profile_transition(state.profile_y, true);
                return true;
            }
        }
        let Some(r) = self
            .rt
            .decorations
            .shelf
            .as_mut()
            .and_then(|s| s.reading.as_mut())
        else {
            return false;
        };
        r.text = Some(result.map(|(app, rows)| {
            r.item.app = app;
            if let Some(title) = game {
                r.item.game = title;
            }
            rows
        }));
        true
    }
}
