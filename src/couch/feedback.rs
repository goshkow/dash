//! One cue per user gesture. Compare destinations synchronously, before any
//! animation, image completion or roster update can change the rendered frame.
use super::*;
use sound::Cue;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Gesture {
    #[default]
    Idle,
    Dispatch,
    Accepted,
    Typing,
}

impl Gesture {
    // A physical keystroke can also move focus as the result list changes.
    // Suppress that secondary effect, including paste and deletion.
    pub(super) fn typing(&mut self) {
        if *self == Self::Dispatch {
            *self = Self::Typing;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Surface {
    Tab(Tab, Option<usize>, bool),
    Folder,
    Widgets,
    Editor(bool),
    Product(u64, card::Depth, bool),
    Photos(bool, bool),
    Awards(usize, bool),
    Addons(bool),
    Wishes,
    Search(bool, bool, usize),
    Chat(Option<bool>, bool, bool, usize, (usize, usize)),
    Sheet(u64, Option<settings::Group>),
    Trailer,
    Page,
}

// The two indices are the primary and secondary cursors on the visible surface.
// No copies of the game list, search query, editor contents or chat history.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Target(Surface, usize, usize);

impl Target {
    pub(crate) fn current(app: &Launcher) -> Option<Self> {
        let s = &app.rt.couch;
        if !s.active {
            return app.couch_page_open().then_some(Self(Surface::Page, 0, 0));
        }
        let hub = &s.hub;
        Some(if let Some(p) = &s.sheet {
            Self(
                Surface::Sheet(p.id, p.settings.as_ref().map(|panel| panel.group)),
                p.selected,
                0,
            )
        } else if app.rt.video.couch.is_some() {
            Self(Surface::Trailer, 0, 0)
        } else if let Some(p) = &s.addons {
            Self(Surface::Addons(p.closing), p.cursor, p.catalog.page)
        } else if let Some(p) = &s.photos {
            Self(
                Surface::Photos(p.gallery.selected.is_some(), p.closing),
                p.cursor,
                p.gallery.page,
            )
        } else if let Some(p) = &s.awards {
            Self(
                Surface::Awards(p.filter, p.reader.is_some()),
                p.position(),
                0,
            )
        } else if let Some(p) = &s.chat {
            let range = p.draft.range();
            Self(
                Surface::Chat(
                    p.earlier_focus,
                    p.latin,
                    p.upper,
                    p.draft.text.len(),
                    (range.start, range.end),
                ),
                p.key,
                0,
            )
        } else if let Some(p) = &s.card {
            let surface = Surface::Product(p.opening, p.depth, p.zoom);
            match p.depth {
                card::Depth::Editions => Self(surface, p.edition, 0),
                card::Depth::Reviews => Self(surface, p.review, p.review_page),
                _ => Self(surface, p.current, p.story_line),
            }
        } else if let Some(p) = &s.wishes {
            Self(Surface::Wishes, p.index, p.page)
        } else if let Some(p) = &s.search.edit {
            Self(
                Surface::Search(p.results, s.search.latin, p.text.len()),
                p.key,
                s.index(),
            )
        } else if let Some(e) = &hub.editor {
            Self(
                Surface::Editor(e.themes),
                if e.themes { e.wall } else { e.at },
                e.count,
            )
        } else if s.hub_preview() && hub.expanded {
            Self(Surface::Widgets, hub.at, 0)
        } else if s.on_folder() {
            Self(Surface::Folder, s.folders.cursor.unwrap_or_default(), 0)
        } else {
            let folder = s.folders.opened.as_ref().map(|f| f.slot);
            Self(
                Surface::Tab(s.tab, folder, s.filtered()),
                s.index(),
                s.filter(),
            )
        })
    }

    fn cue(self, next: Self, key: Option<Pad>) -> Option<Cue> {
        if self == next {
            return None;
        }
        let cue = match (self.0, next.0) {
            _ if key == Some(Pad::B) => Cue::Back,
            (Surface::Sheet(..) | Surface::Wishes, _)
                if matches!(key, Some(Pad::Start | Pad::Back)) =>
            {
                Cue::Back
            }
            (
                Surface::Editor(_)
                | Surface::Search(..)
                | Surface::Addons(_)
                | Surface::Photos(..)
                | Surface::Awards(..),
                _,
            ) if key == Some(Pad::Back) => Cue::Back,
            (Surface::Product(_, _, true), Surface::Product(_, _, false)) => Cue::Back,
            (Surface::Page, _) | (Surface::Trailer, _) => Cue::Back,
            (Surface::Tab(a, ..), Surface::Tab(b, ..)) if a != b => Cue::Section,
            (Surface::Sheet(_, a), Surface::Sheet(_, b)) if a != b => Cue::Section,
            // Screen keys are often pressed repeatedly without moving focus.
            // Use the quieter tick for editing instead of the full confirm cue.
            (Surface::Chat(..), Surface::Chat(..)) | (Surface::Search(..), Surface::Search(..)) => {
                Cue::Move
            }
            _ if key == Some(Pad::A) => Cue::Confirm,
            (a, b) if a == b => Cue::Move,
            (Surface::Sheet(..), Surface::Sheet(..)) => Cue::Move,
            _ if matches!(key, Some(Pad::Up | Pad::LT)) => Cue::Back,
            _ => Cue::Section,
        };
        Some(cue)
    }
}

impl Launcher {
    // Explicit, validated commands (e.g. pause a transfer) don't necessarily
    // move focus. Acknowledge the key immediately rather than the async reply.
    pub(super) fn couch_accepted(&mut self) {
        if self.rt.couch.gesture == Gesture::Dispatch {
            self.rt.couch.gesture = Gesture::Accepted;
        }
    }

    pub(crate) fn couch_gesture(&mut self, key: Option<Pad>, dispatch: impl FnOnce(&mut Self)) {
        // A click or keyboard shortcut can forward to the controller handler.
        // Only the outermost event sees the complete transition.
        if self.rt.couch.gesture != Gesture::Idle {
            return dispatch(self);
        }
        let from = Target::current(self);
        self.rt.couch.gesture = Gesture::Dispatch;
        dispatch(self);
        let gesture = std::mem::take(&mut self.rt.couch.gesture);
        if gesture == Gesture::Typing {
            return;
        }
        // begin_couch/end_couch have dedicated cues, including direct F11.
        if let (Some(from), Some(to)) = (from, Target::current(self)) {
            if let Some(cue) = from.cue(to, key) {
                self.couch_cue(cue);
            } else if gesture == Gesture::Accepted {
                self.couch_cue(Cue::Confirm);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    fn check_typing(app: &mut Launcher, cx: &mut Cx) {
        let tick = |app: &mut Launcher, cx: &mut Cx, pad: Pad| {
            let before = Target::current(app).unwrap();
            app.couch_input(pad, cx);
            assert_eq!(
                before.cue(Target::current(app).unwrap(), Some(pad)),
                Some(Cue::Move)
            );
        };
        for pad in [Pad::A, Pad::A, Pad::LB, Pad::Y, Pad::X, Pad::RB] {
            tick(app, cx, pad);
        }
        for key in ["q", "backspace"] {
            let event = KeyDownEvent {
                keystroke: gpui::Keystroke::parse(key).unwrap(),
                is_held: false,
                prefer_character_input: false,
            };
            app.couch_gesture(None, |app| {
                app.couch_key(&event, cx);
                assert!(app.rt.couch.gesture == Gesture::Typing);
            });
            assert!(app.rt.couch.gesture == Gesture::Idle);
        }
    }

    #[gpui::test]
    fn on_screen_keys_tick_without_a_cursor_move_and_physical_typing_stays_quiet(
        cx: &mut gpui::TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            app.rt = runtime::Runtime::preview();
            let friend = &mut app.rt.contacts[0];
            friend.id = 42;
            friend.store = Store::Steam;
            app.begin_couch(cx);
            app.couch_tab(Tab::Library, cx);
            app.couch_input(Pad::Back, cx);
            assert!(app.rt.couch.search.edit.is_some());
            check_typing(app, cx);
            app.couch_input(Pad::B, cx);
            app.couch_tab(Tab::Friends, cx);
            app.couch_input(Pad::X, cx);
            app.rt.couch.sheet.as_ref().unwrap().simulate_paint();
            app.couch_input(Pad::A, cx);
            assert!(app.rt.couch.chat.is_some());
            check_typing(app, cx);
        });
    }

    #[gpui::test]
    fn shelf_boundaries_and_partial_animation_do_not_replay_focus(cx: &mut gpui::TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            app.begin_couch(cx);
            app.rt.couch.select(0, false);
            let first = Target::current(app).unwrap();
            app.couch_input(Pad::Left, cx);
            assert_eq!(
                first.cue(Target::current(app).unwrap(), Some(Pad::Left)),
                None
            );
            app.couch_gesture(None, |app| app.couch_input(Pad::Right, cx));
            let second = Target::current(app).unwrap();
            assert_eq!(first.cue(second, None), Some(Cue::Move));
            assert!(app.rt.couch.gesture == Gesture::Idle);
            app.rt.couch.progress = 0.4;
            app.rt.couch.update_scroll(6, 1);
            assert_eq!(second.cue(Target::current(app).unwrap(), None), None);
        });
    }

    #[gpui::test]
    fn only_a_current_gesture_can_acknowledge_an_accepted_action(cx: &mut gpui::TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            app.begin_couch(cx);
            app.couch_accepted();
            assert!(app.rt.couch.gesture == Gesture::Idle);
            app.couch_gesture(Some(Pad::A), |app| {
                app.couch_gesture(Some(Pad::A), |app| app.couch_accepted());
                assert!(app.rt.couch.gesture == Gesture::Accepted);
            });
            assert!(app.rt.couch.gesture == Gesture::Idle);
            app.couch_gesture(Some(Pad::Left), |app| {
                assert!(app.rt.couch.gesture == Gesture::Dispatch);
            });
        });
    }

    #[test]
    fn paging_dlc_and_dismissing_modal_views_follow_their_visible_destinations() {
        let list = Target(Surface::Addons(false), 0, 0);
        let page = Target(Surface::Addons(false), 0, 1);
        let closing = Target(Surface::Addons(true), 0, 1);
        assert_eq!(list.cue(page, Some(Pad::Right)), Some(Cue::Move));
        assert_eq!(page.cue(closing, Some(Pad::Back)), Some(Cue::Back));
        assert_eq!(closing.cue(closing, Some(Pad::Back)), None);
        let full = Target(Surface::Product(2, card::Depth::Overview, true), 1, 0);
        let thumb = Target(Surface::Product(2, card::Depth::Overview, false), 1, 0);
        assert_eq!(full.cue(thumb, Some(Pad::A)), Some(Cue::Back));
    }

    #[test]
    fn feedback_tracks_focus_not_press_count_or_transition_frames() {
        let rail = Surface::Tab(Tab::Home, None, false);
        let tile = Target(rail, 1, 0);
        let grid = Target(Surface::Widgets, 0, 0);
        let overview = Surface::Product(5, card::Depth::Overview, false);
        let shot = Target(overview, 1, 0);
        assert_eq!(tile.cue(tile, Some(Pad::Left)), None);
        assert_eq!(
            tile.cue(Target(rail, 2, 0), Some(Pad::Right)),
            Some(Cue::Move)
        );
        assert_eq!(tile.cue(grid, Some(Pad::Down)), Some(Cue::Section));
        assert_eq!(grid.cue(tile, Some(Pad::B)), Some(Cue::Back));
        assert_eq!(
            grid.cue(Target(Surface::Widgets, 4, 0), None),
            Some(Cue::Move)
        );
        assert_eq!(
            shot.cue(Target(overview, 2, 0), Some(Pad::RB)),
            Some(Cue::Move)
        );
        assert_eq!(shot.cue(shot, Some(Pad::A)), None);
        assert_eq!(
            shot.cue(Target(Surface::Trailer, 0, 0), Some(Pad::A)),
            Some(Cue::Confirm)
        );
    }
}
