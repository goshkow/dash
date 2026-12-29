//! DASH's fullscreen workspace. Layout units are GPUI logical pixels.
use super::layout::{
    button_rounded, column, game_icon, hms, icon, row, small, title, ACCENT, BORDER, DANGER_BG,
    DANGER_EDGE, DANGER_FG, GREEN, HOVER, SOFT, STAR, SURFACE,
};
use super::*;
use std::collections::HashMap;

pub(super) const TOP_BAR_H: f32 = 78.;
pub(super) const DOCK_RESERVE: f32 = 78.;
pub(super) const FULLSCREEN_MIN_W: f32 = 720.;
pub(super) const FULLSCREEN_MIN_H: f32 = 500.;
pub(super) const EXIT_HELP: &str =
    "DASH попросит игру завершиться. Если появится запрос на сохранение, ответьте в окне игры.";
const WIN_RADIUS: f32 = 20.;
const WIN_INNER_RADIUS: f32 = WIN_RADIUS - 1.;
const WIN_HEADER_H: f32 = 48.;
const WIN_PAD_X: f32 = 14.;
const WIN_PAD_Y: f32 = 10.;
const WIN_BG: u32 = 0x181818fa;
const WIN_HEAD_BG: u32 = 0x1e1e1e;
const DOCK_BG: u32 = 0x181818fa;
const FRAME_X: f32 = WIN_PAD_X * 2. + 2.;
const FRAME_Y: f32 = WIN_HEADER_H + WIN_PAD_Y * 2. + 2.;
const EDGE: f32 = 16.;

const OVERLAY_OPEN_MS: f32 = 210.;
const OVERLAY_HIDE: Duration = Duration::from_millis(140);
const WIN_OPEN_MS: f32 = 190.;
const WIN_HIDE_MS: f32 = 130.;
const OPEN_STAGGER_MS: f32 = 16.;

fn ease_out_quint(t: f32) -> f32 {
    1. - (1. - t.clamp(0., 1.)).powi(5)
}

fn ease_in_cubic(t: f32) -> f32 {
    t.clamp(0., 1.).powi(3)
}

pub(super) fn should_animate(app: &Launcher) -> bool {
    !app.demo && app.motion && !cfg!(test)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Win {
    About,
    Awards,
    Guides,
    Friends,
    Notes,
    Downloads,
    Time,
    Photos,
}

impl Win {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::About => "Об игре",
            Self::Awards => "Достижения",
            Self::Guides => "Руководства",
            Self::Friends => "Друзья и чат",
            Self::Notes => "Заметки",
            Self::Downloads => "Загрузки",
            Self::Time => "Время и таймер",
            Self::Photos => "Снимки",
        }
    }

    pub(super) fn icon(self) -> &'static str {
        match self {
            Self::About => "info",
            Self::Awards => "trophy",
            Self::Guides => "books-solid",
            Self::Friends => "people",
            Self::Notes => "list",
            Self::Downloads => "download",
            Self::Time => "clock",
            Self::Photos => "camera",
        }
    }

    pub(super) fn tab(self) -> Option<Tab> {
        match self {
            Self::Friends => Some(Tab::Friends),
            Self::Awards => Some(Tab::Awards),
            Self::Notes => Some(Tab::Notes),
            Self::Downloads => Some(Tab::Downloads),
            Self::Time => Some(Tab::Time),
            Self::About | Self::Guides | Self::Photos => None,
        }
    }

    pub(super) fn from_tab(tab: Tab) -> Self {
        match tab {
            Tab::Friends => Self::Friends,
            Tab::Awards => Self::Awards,
            Tab::Notes => Self::Notes,
            Tab::Downloads => Self::Downloads,
            Tab::Time => Self::Time,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct WinRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Default)]
pub(super) struct SavedLayout {
    open: Vec<Win>,
    positions: HashMap<Win, (f32, f32)>,
}

#[derive(Clone, Copy)]
struct Drag {
    win: Win,
    grab_dx: f32,
    grab_dy: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExitFocus {
    Cancel,
    Pending,
    Exit,
}

pub(super) struct Workspace {
    pub(super) open: Vec<Win>,
    // Store only user moves, relative to available space. Neither a temporary
    // DPI change nor the initial frame can pin the next frame to stale bounds.
    positions: HashMap<Win, (f32, f32)>,
    pub(super) expanded: Option<Win>,
    drag: Option<Drag>,
    behind_drag: Option<Entity<Stationary>>,
    #[cfg(test)]
    stationary_builds: usize,
    #[cfg(test)]
    moving_builds: usize,
    pub(super) confirm_exit: Option<Instant>,
    exit_focus: ExitFocus,
    exit_message: Option<(Instant, &'static str)>,
    pub(super) active: bool,
    opened_at: Instant,
    pub(super) closing_overlay: Option<Instant>,
    win_opened: HashMap<Win, Instant>,
    win_closing: Vec<(Win, WinRect, Instant)>,
}

impl Workspace {
    pub(super) fn new(saved: Option<SavedLayout>, resume_clock: bool) -> Self {
        let now = Instant::now();
        if let Some(saved) = saved {
            let mut open = saved.open;
            if resume_clock && !open.contains(&Win::Time) {
                open.push(Win::Time);
            }
            return Self {
                open,
                positions: saved.positions,
                expanded: None,
                drag: None,
                behind_drag: None,
                #[cfg(test)]
                stationary_builds: 0,
                #[cfg(test)]
                moving_builds: 0,
                confirm_exit: None,
                exit_focus: ExitFocus::Cancel,
                exit_message: None,
                active: false,
                opened_at: now,
                closing_overlay: None,
                win_opened: HashMap::new(),
                win_closing: Vec::new(),
            };
        }
        let mut open = vec![Win::About, Win::Friends];
        if resume_clock {
            open.push(Win::Time);
        }
        Self {
            open,
            positions: HashMap::new(),
            expanded: None,
            drag: None,
            behind_drag: None,
            #[cfg(test)]
            stationary_builds: 0,
            #[cfg(test)]
            moving_builds: 0,
            confirm_exit: None,
            exit_focus: ExitFocus::Cancel,
            exit_message: None,
            active: false,
            opened_at: now,
            closing_overlay: None,
            win_opened: HashMap::new(),
            win_closing: Vec::new(),
        }
    }

    pub(super) fn mark_win_open(&mut self, win: Win) {
        self.win_closing.retain(|(w, _, _)| *w != win);
        self.win_opened.insert(win, Instant::now());
    }

    pub(super) fn start_win_close(&mut self, win: Win, vw: f32, vh: f32, animate: bool) {
        let was_open = self.is_open(win);
        let rect = was_open.then(|| self.peek_rect(win, vw, vh));
        self.close(win);
        self.win_opened.remove(&win);
        if animate {
            if let Some(rect) = rect {
                self.win_closing.retain(|(w, _, _)| *w != win);
                self.win_closing.push((win, rect, Instant::now()));
            }
        }
    }

    pub(super) fn cancel_overlay_close(&mut self) {
        if self.closing_overlay.take().is_some() {
            self.opened_at = Instant::now();
        }
    }

    pub(super) fn overlay_progress(&self, now: Instant, animate: bool) -> (f32, bool) {
        if !animate {
            return (1., false);
        }
        if let Some(started) = self.closing_overlay {
            let t =
                now.saturating_duration_since(started).as_secs_f32() / OVERLAY_HIDE.as_secs_f32();
            if t >= 1. {
                return (0., false);
            }
            return (1. - ease_in_cubic(t), true);
        }
        let t =
            now.saturating_duration_since(self.opened_at).as_secs_f32() * 1000. / OVERLAY_OPEN_MS;
        if t >= 1. {
            (1., false)
        } else {
            (ease_out_quint(t), true)
        }
    }

    fn win_open_factor(&self, win: Win, idx: usize, now: Instant, animate: bool) -> (f32, bool) {
        if !animate {
            return (1., false);
        }
        let mut vis = 1_f32;
        let mut running = false;
        let overlay_elapsed = now.saturating_duration_since(self.opened_at).as_secs_f32() * 1000.;
        let stagger_t =
            ((overlay_elapsed - idx as f32 * OPEN_STAGGER_MS) / WIN_OPEN_MS).clamp(0., 1.);
        if stagger_t < 1. {
            vis = vis.min(ease_out_quint(stagger_t));
            running = true;
        }
        if let Some(&opened) = self.win_opened.get(&win) {
            let t = now.saturating_duration_since(opened).as_secs_f32() * 1000. / WIN_OPEN_MS;
            if t < 1. {
                vis = vis.min(ease_out_quint(t));
                running = true;
            }
        }
        (vis, running)
    }

    fn prune_closing(&mut self, now: Instant) -> bool {
        self.win_closing.retain(|(_, _, t)| {
            now.saturating_duration_since(*t).as_secs_f32() * 1000. < WIN_HIDE_MS
        });
        !self.win_closing.is_empty()
    }

    pub(super) fn snapshot(&self) -> SavedLayout {
        SavedLayout {
            open: self.open.clone(),
            positions: self.positions.clone(),
        }
    }

    pub(super) fn is_open(&self, win: Win) -> bool {
        self.open.contains(&win)
    }

    pub(super) fn top(&self) -> Option<Win> {
        self.open.last().copied()
    }

    pub(super) fn open_and_focus(&mut self, win: Win) {
        if let Some(pos) = self.open.iter().position(|&w| w == win) {
            self.open.remove(pos);
        }
        self.open.push(win);
    }

    pub(super) fn focus(&mut self, win: Win) {
        if let Some(pos) = self.open.iter().position(|&w| w == win) {
            if pos + 1 != self.open.len() {
                self.open.remove(pos);
                self.open.push(win);
            }
        }
    }

    pub(super) fn close(&mut self, win: Win) {
        if self.is_open(win) {
            self.invalidate_background();
            self.open.retain(|&w| w != win);
        }
        if self.expanded == Some(win) {
            self.expanded = None;
        }
        if self.drag.is_some_and(|d| d.win == win) {
            self.end_drag();
        }
    }

    pub(super) fn cycle(&mut self, reverse: bool) -> Option<Win> {
        if self.open.len() <= 1 {
            return self.top();
        }
        if reverse {
            if let Some(last) = self.open.pop() {
                self.open.insert(0, last);
            }
        } else {
            let first = self.open.remove(0);
            self.open.push(first);
        }
        self.top()
    }

    pub(super) fn exit_notice(&mut self, message: &'static str) {
        self.exit_message = Some((Instant::now(), message));
    }

    pub(super) fn begin_exit(&mut self) {
        self.exit_message = None;
        self.exit_focus = ExitFocus::Cancel;
        self.confirm_exit = Some(Instant::now());
    }

    pub(super) fn cancel_exit(&mut self) {
        self.confirm_exit = None;
        self.exit_focus = ExitFocus::Cancel;
    }

    pub(super) fn exit_key(&mut self, ticket: Instant, key: &str) -> Option<Intent> {
        if self.confirm_exit != Some(ticket) {
            return None;
        }
        match key {
            "escape" => return Some(Intent::CancelExit),
            "enter" => {
                return match self.exit_focus {
                    ExitFocus::Cancel => Some(Intent::CancelExit),
                    // Don't accept two queued events before the user sees the selection.
                    ExitFocus::Pending => None,
                    ExitFocus::Exit => Some(Intent::ConfirmExit(ticket)),
                };
            }
            "left" => self.exit_focus = ExitFocus::Cancel,
            "right" => self.exit_focus = ExitFocus::Pending,
            "tab" if self.exit_focus == ExitFocus::Cancel => self.exit_focus = ExitFocus::Pending,
            "tab" => self.exit_focus = ExitFocus::Cancel,
            _ => {}
        }
        None
    }

    pub(super) fn default_rect(win: Win, vw: f32, vh: f32) -> WinRect {
        let inset = (vw * 0.019).round().clamp(EDGE, 36.);
        let available = (vh - TOP_BAR_H - DOCK_RESERVE).max(1.);
        let left = (vw * 0.26).round().clamp(308., 406.);
        let right = (vw / 3.).round().clamp(360., 504.);
        let middle = vw - 2. * inset - left - right - 28.;
        let (min_w, max_w, max_h) = match win {
            Win::About => (left, left, (vh * 0.67).round().clamp(510., 590.)),
            Win::Friends => (right, right, 838.),
            Win::Awards => (420., 580., 812.),
            Win::Guides => (460., 640., 800.),
            Win::Notes => (380., 500., 538.),
            Win::Downloads => (416., 516., 570.),
            Win::Time => (400., 440., 422.),
            Win::Photos => (468., 720., 780.),
        };
        let w = middle.clamp(min_w, max_w);
        let x = match win {
            Win::About => inset,
            Win::Friends => vw - inset - w,
            _ if middle >= w => inset + left + 14. + (middle - w) / 2.,
            _ => (vw - w) / 2.,
        };
        WinRect {
            x: x.round(),
            y: TOP_BAR_H,
            w,
            h: available.min(max_h),
        }
    }

    pub(super) fn peek_rect(&self, win: Win, vw: f32, vh: f32) -> WinRect {
        if self.expanded == Some(win) {
            let width = match win {
                Win::Photos => 1120.,
                Win::Friends => 740.,
                _ => 900.,
            };
            let w = (vw - 2. * EDGE).min(width);
            return WinRect {
                x: ((vw - w) / 2.).round(),
                y: TOP_BAR_H,
                w,
                h: vh - TOP_BAR_H - DOCK_RESERVE,
            };
        }
        let mut rect = Self::default_rect(win, vw, vh);
        if let Some(&(x, y)) = self.positions.get(&win) {
            rect.x = EDGE + x * (vw - EDGE * 2. - rect.w).max(0.);
            rect.y = TOP_BAR_H + y * (vh - TOP_BAR_H - DOCK_RESERVE - rect.h).max(0.);
        }
        rect
    }

    pub(super) fn toggle_expand(&mut self, win: Win) {
        self.focus(win);
        self.end_drag();
        self.expanded = (self.expanded != Some(win)).then_some(win);
    }

    pub(super) fn start_drag(&mut self, win: Win, pointer: Point<Pixels>, vw: f32, vh: f32) {
        self.end_drag();
        self.focus(win);
        if self.expanded == Some(win) {
            return;
        }
        let r = self.peek_rect(win, vw, vh);
        self.drag = Some(Drag {
            win,
            grab_dx: f32::from(pointer.x) - r.x,
            grab_dy: f32::from(pointer.y) - r.y,
        });
    }

    pub(super) fn move_drag(&mut self, pointer: Point<Pixels>, vw: f32, vh: f32) -> bool {
        let Some(drag) = self.drag else {
            return false;
        };
        let r = self.peek_rect(drag.win, vw, vh);
        let dx = (vw - 2. * EDGE - r.w).max(0.);
        let dy = (vh - TOP_BAR_H - DOCK_RESERVE - r.h).max(0.);
        let x = (f32::from(pointer.x) - drag.grab_dx - EDGE).clamp(0., dx);
        let y = (f32::from(pointer.y) - drag.grab_dy - TOP_BAR_H).clamp(0., dy);
        // Keep default anchors responsive on a plain header click. Preserve a
        // saved fraction if the current viewport has no room on that axis.
        if (x + EDGE - r.x).abs() < 0.001 && (y + TOP_BAR_H - r.y).abs() < 0.001 {
            return false;
        }
        let old = self.positions.get(&drag.win).copied().unwrap_or_default();
        let pos = (
            if dx == 0. { old.0 } else { x / dx },
            if dy == 0. { old.1 } else { y / dy },
        );
        self.positions.insert(drag.win, pos) != Some(pos)
    }

    fn release_drag(&mut self, position: Point<Pixels>, vw: f32, vh: f32) -> bool {
        // Windows may coalesce the last few moves. The button-up location
        // is definitive, even when it is outside the visible workspace.
        self.move_drag(position, vw, vh);
        self.end_drag()
    }

    pub(super) fn end_drag(&mut self) -> bool {
        self.behind_drag = None;
        self.drag.take().is_some()
    }

    pub(super) fn invalidate_background(&mut self) {
        self.behind_drag = None;
    }
}

// One retained GPUI subtree per gesture, not a screenshot. Reusing the
// existing scene also reuses text layouts, hit boxes and mouse handlers.
// Never retain Panel strongly from one of its own children.
struct Stationary {
    panel: gpui::WeakEntity<Panel>,
}

impl Render for Stationary {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.panel
            .update(cx, |panel, cx| {
                let app = panel.owner.read(cx);
                let Some(i) = panel.session.game(app) else {
                    return div();
                };
                let size = w.viewport_size();
                let (vw, vh) = (f32::from(size.width), f32::from(size.height));
                #[cfg(test)]
                {
                    panel.workspace.stationary_builds += 1;
                }
                let mut layer = div().relative().size_full().child(panel.top_bar(
                    app,
                    &app.games[i],
                    vw,
                    1.,
                    cx,
                ));
                for idx in 0..panel.workspace.open.len().saturating_sub(1) {
                    let win = panel.workspace.open[idx];
                    let rect = panel.workspace.peek_rect(win, vw, vh);
                    layer = layer.child(panel.floating_window(win, rect, false, 1., w, app, i, cx));
                }
                layer.child(panel.dock(
                    app,
                    panel.guide_app(app).is_some(),
                    panel.album_owner(app).is_some(),
                    vw,
                    1.,
                    cx,
                ))
            })
            .unwrap_or_else(|_| div())
    }
}

impl Panel {
    pub(super) fn prepare_drag(&mut self, cx: &mut Context<Self>) {
        let ws = &mut self.workspace;
        let Some(drag) = ws.drag else { return };
        if !ws.active
            || ws.top() != Some(drag.win)
            || self.pad.visible
            || ws.confirm_exit.is_some()
            || ws.closing_overlay.is_some()
        {
            ws.end_drag();
            return;
        }
        if ws.behind_drag.is_none() {
            let panel = cx.weak_entity();
            ws.behind_drag = Some(cx.new(|_| Stationary { panel }));
        }
    }
}

pub(super) fn is_fullscreen(w: &Window) -> bool {
    let s = w.viewport_size();
    f32::from(s.width) >= FULLSCREEN_MIN_W && f32::from(s.height) >= FULLSCREEN_MIN_H
}

fn ru_date(now: &jiff::Zoned) -> String {
    const WEEKDAYS: [&str; 7] = ["пн", "вт", "ср", "чт", "пт", "сб", "вс"];
    const MONTHS: [&str; 12] = [
        "января",
        "февраля",
        "марта",
        "апреля",
        "мая",
        "июня",
        "июля",
        "августа",
        "сентября",
        "октября",
        "ноября",
        "декабря",
    ];
    let wd = WEEKDAYS
        .get(now.weekday().to_monday_zero_offset() as usize)
        .copied()
        .unwrap_or("");
    let mo = MONTHS
        .get((now.month() - 1).max(0) as usize)
        .copied()
        .unwrap_or("");
    format!("{wd}, {} {mo} {} г.", now.day(), now.year())
}

pub(super) struct DockTip(pub(super) String);

impl Render for DockTip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(11.))
            .py(px(6.))
            .rounded(px(8.))
            .bg(rgb(HOVER))
            .border_1()
            .border_color(rgb(BORDER))
            .text_size(px(12.5))
            .text_color(rgb(WHITE))
            .shadow_md()
            .child(self.0.clone())
    }
}

impl Panel {
    pub(super) fn toggle_animated_close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.closing_overlay.is_some() {
            self.workspace.cancel_overlay_close();
        } else {
            // A DPI change can switch to compact layout mid-fade. The return
            // to the game must not depend on another fullscreen paint.
            let ticket = Instant::now();
            self.workspace.closing_overlay = Some(ticket);
            let delay = cx.background_executor().timer(OVERLAY_HIDE);
            cx.spawn_in(w, async move |panel, cx| {
                delay.await;
                let _ = panel.update_in(cx, |panel, w, cx| {
                    if panel.workspace.closing_overlay == Some(ticket) {
                        panel.finish_close(w, cx);
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub(super) fn window_inner_width(&self, win: Win, w: &Window) -> f32 {
        if is_fullscreen(w) {
            let s = w.viewport_size();
            let rect = self
                .workspace
                .peek_rect(win, f32::from(s.width), f32::from(s.height));
            (rect.w - FRAME_X).max(1.)
        } else {
            album::width(w)
        }
    }

    pub(super) fn window_inner_height(&self, win: Win, w: &Window) -> f32 {
        let vh = f32::from(w.viewport_size().height);
        if is_fullscreen(w) {
            let vw = f32::from(w.viewport_size().width);
            let rect = self.workspace.peek_rect(win, vw, vh);
            (rect.h - FRAME_Y).max(1.)
        } else {
            vh.min(608.)
        }
    }

    pub(super) fn exit_feedback(&mut self, width: f32, cx: &Context<Self>) -> Option<Div> {
        if self.pad.modal() {
            return None;
        }
        let card = column()
            .w(px((width - 28.).clamp(240., 420.)))
            .p(px(18.))
            .gap(px(12.))
            .rounded(px(18.))
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(0x191919))
            .shadow_lg()
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(rgb(SOFT));
        let layer = row().absolute().left_0().right_0().justify_center();
        let Some(ticket) = self.workspace.confirm_exit else {
            let (at, message) = self.workspace.exit_message?;
            return (at.elapsed() < Duration::from_secs(7)).then(|| {
                layer
                    .top(px(TOP_BAR_H))
                    .child(card.debug_selector(|| "exit-notice".into()).child(message))
            });
        };
        if self.workspace.exit_focus == ExitFocus::Pending {
            self.workspace.exit_focus = ExitFocus::Exit;
        }
        let action = |id: &'static str, text: &'static str, intent: Intent, bg, edge, fg| {
            let selected = matches!(intent, Intent::ConfirmExit(_))
                == (self.workspace.exit_focus == ExitFocus::Exit);
            button_rounded(
                id,
                row()
                    .debug_selector(move || id.into())
                    .justify_center()
                    .flex_1()
                    .h(px(38.))
                    .border_1()
                    .border_color(rgb(if selected { WHITE } else { edge }))
                    .bg(rgb(bg))
                    .child(title(text, 14., fg)),
                11.,
                intent,
                cx,
            )
        };
        Some(
            layer
                .top_0()
                .bottom_0()
                .occlude()
                .bg(rgba(0x050505b8))
                .child(
                    card.debug_selector(|| "exit-confirmation".into())
                        .child(title("Выйти из игры?", 18., WHITE))
                        .child(EXIT_HELP)
                        .child(small("← →  Выбор      Enter  Подтвердить      Esc  Отмена"))
                        .child(
                            row()
                                .gap(px(10.))
                                .child(action(
                                    "exit-cancel",
                                    "Отмена",
                                    Intent::CancelExit,
                                    SURFACE,
                                    BORDER,
                                    WHITE,
                                ))
                                .child(action(
                                    "exit-confirm",
                                    "Выйти",
                                    Intent::ConfirmExit(ticket),
                                    DANGER_BG,
                                    DANGER_EDGE,
                                    DANGER_FG,
                                )),
                        ),
                ),
        )
    }

    fn top_bar(&self, app: &Launcher, game: &Game, vw: f32, vis: f32, cx: &Context<Self>) -> Div {
        // Keep the voice controls reachable even when every floating window
        // is closed. Reserve both side groups before sizing the middle slot.
        let call_width = calls::bar_width(vw);
        let call = self.active_call_strip(app, call_width, cx);
        let compact = vw < if call.is_some() { 1390. } else { 1020. };
        let now = jiff::Zoned::now();
        let clocks = clock::read(app, &self.session);
        let timer = !clocks.timer.idle();
        let brand = row()
            .gap(px(7.))
            .child(icon("dash_outline", 34.))
            .when(!compact, |d| {
                d.child(title("DASH", 20., WHITE).font_weight(FontWeight::BOLD))
            });
        let left = row()
            .flex_1()
            .min_w_0()
            .gap(px(if compact { 10. } else { 18. }))
            .when(!timer || call.is_none() || vw >= 860., |d| {
                d.child(brand)
                    .child(div().w(px(1.)).h(px(32.)).bg(rgba(0xffffff30)))
            })
            .child(
                column()
                    .child(title(
                        format!("{:02}:{:02}", now.hour(), now.minute()),
                        19.,
                        WHITE,
                    ))
                    .when(!compact || !timer, |d| {
                        d.child(small(ru_date(&now)).text_color(rgb(SOFT)))
                    }),
            )
            .when(timer, |d| {
                let left = clocks.remaining(Instant::now());
                let (glyph, label, tint) = if left.is_zero() {
                    ("clock", "Время вышло".to_string(), STAR)
                } else {
                    (
                        if clocks.timer.running() {
                            "clock"
                        } else {
                            "pause"
                        },
                        hms(left.as_secs_f64().ceil() as u64),
                        ACCENT,
                    )
                };
                d.child(button_rounded(
                    "ws-timer-alert",
                    row()
                        .flex_none()
                        .h(px(34.))
                        .px(px(10.))
                        .gap(px(7.))
                        .bg(rgb(SURFACE))
                        .child(icon(glyph, 15.).text_color(rgb(tint)))
                        .child(title(label, 13., tint)),
                    12.,
                    Intent::OpenWin(Win::Time),
                    cx,
                ))
            });

        let logo_w = (vw * 0.235).clamp(158., 320.).round();
        let logo = game.library_art(art::Kind::Logo);
        let center = div().relative().w(px(logo_w)).h(px(48.)).flex_none();
        let center = if game.custom_art(art::Kind::Logo) && art::dark_logo(logo) {
            let width = (40. * art::logo_ratio(logo).unwrap_or(1.)).clamp(1., logo_w - 20.);
            center.flex().justify_center().child(
                div()
                    .rounded(px(11.))
                    .bg(rgba(0xffffffea))
                    .px(px(10.))
                    .py(px(4.))
                    .child(crate::view::game_logo(game, width, 40., true)),
            )
        } else {
            center.child(crate::view::game_logo(game, logo_w, 48., true))
        };

        let exit = button_rounded(
            "exit-game",
            row()
                .debug_selector(|| "exit-game".into())
                .h(px(38.))
                .px(px(if compact { 10. } else { 14. }))
                .gap(px(7.))
                .flex_none()
                .border_1()
                .border_color(rgba(0xffffff24))
                .bg(rgba(0x171717b5))
                .child(icon("x", 13.).text_color(rgb(SOFT)))
                .when(!compact, |d| d.child(title("Выйти из игры", 13., WHITE))),
            12.,
            Intent::ExitGame,
            cx,
        )
        .tooltip(|_, cx| cx.new(|_| DockTip("Выйти из игры · Ctrl+F4".into())).into());

        let resume = row()
            .id("ws-resume")
            .h(px(38.))
            .gap(px(9.))
            .px(px(12.))
            .rounded(px(12.))
            .bg(rgb(WHITE))
            .hover(|s| s.bg(rgb(0xdcdcdc)))
            .active(|s| s.bg(rgb(0xc9c9c9)))
            .cursor_pointer()
            .on_click(cx.listener(|panel, _, window, cx| {
                panel.activate(&Intent::Resume, window, cx);
            }))
            .child(icon("play", 14.).text_color(rgb(0x161616)))
            .child(title(
                if compact {
                    "В игру"
                } else {
                    "Вернуться в игру"
                },
                14.,
                0x161616,
            ))
            .when(!compact, |d| {
                d.child(
                    title(app.rt.prefs.overlay_shortcut.label(), 12., 0x383838)
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(5.))
                        .bg(rgb(0xdfdfdf)),
                )
            });

        row()
            .absolute()
            .top(px(-8. * (1. - vis)))
            .left_0()
            .right_0()
            .h(px(TOP_BAR_H))
            .px(px((vw * 0.019).round().clamp(EDGE, 36.)))
            .opacity(vis)
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgba(0x0c0c0ce0), 0.),
                linear_color_stop(rgba(0x0c0c0c00), 1.),
            ))
            .child(left)
            .child(call.map_or(center, |strip| strip.w(px(call_width))))
            .child(
                row()
                    .flex_1()
                    .min_w_0()
                    .gap(px(10.))
                    .justify_end()
                    .child(exit)
                    .child(resume),
            )
    }

    fn about_window(&self, app: &Launcher, i: usize, rect: WinRect, cx: &Context<Self>) -> Div {
        let game = &app.games[i];
        let width = rect.w - FRAME_X;
        let height = rect.h - FRAME_Y;
        let awards = self.award_summary(app, i, cx);
        let poster_h = (height - 234. - if awards.is_some() { 100. } else { 0. }).clamp(104., 290.);
        let hero = game.library_art(art::Kind::Hero);
        let caption = column()
            .gap(px(2.))
            .child(
                row()
                    .gap(px(6.))
                    .child(game_icon(game, self.session.store, WHITE))
                    .child(title(self.session.store.label(), 12., WHITE)),
            )
            .child(title(game.title.clone(), 20., WHITE).font_weight(FontWeight::BOLD));
        let caption = if game.custom_art(art::Kind::Cover) {
            row()
                .gap(px(12.))
                .child(art::picture(
                    game.library_art(art::Kind::Cover),
                    art::Kind::Cover,
                    40.,
                    60.,
                    6.,
                ))
                .child(caption.flex_1())
        } else {
            caption
        };
        let poster = column()
            .relative()
            .flex_none()
            .w_full()
            .h(px(poster_h))
            .justify_end()
            .p(px(14.))
            .gap(px(2.))
            .rounded(px(14.))
            .bg(rgb(SURFACE))
            .when(hero != "custom", |d| {
                d.child(
                    art::picture(hero, art::Kind::Hero, width, poster_h, 14.)
                        .absolute()
                        .inset_0(),
                )
            })
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(14.))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(rgba(0x10101000), 0.1),
                        linear_color_stop(rgba(0x080808f5), 1.),
                    )),
            )
            .child(caption);

        let metric = |key: &'static str, text: String| {
            column()
                .flex_1()
                .gap(px(2.))
                .child(small(key))
                .child(title(text, 17., WHITE))
        };
        let session = clock::session_seconds(app, &self.session)
            .map(hms)
            .unwrap_or_else(|| "—".into());
        let total = if game.time > 0 {
            duration(game.time)
        } else {
            "—".into()
        };
        let stats = row()
            .w_full()
            .h(px(66.))
            .flex_none()
            .gap(px(14.))
            .px(px(12.))
            .rounded(px(12.))
            .bg(rgb(SURFACE))
            .child(metric("За сеанс", session))
            .child(div().w(px(1.)).h(px(32.)).bg(rgba(0xffffff21)))
            .child(metric("Всего в игре", total));

        let stats = stats.id("ws-statistics").when(game.recent > 0, |d| {
            let recent = duration(game.recent);
            d.tooltip(move |_, cx| {
                cx.new(|_| DockTip(format!("За последние 2 недели · {recent}")))
                    .into()
            })
        });
        let (playing, players) = self.friends.about(app, game);
        let label = if playing {
            "Сейчас в игре"
        } else if players.is_empty() {
            "Друзья и чат"
        } else {
            "Играли раньше"
        };
        let mut people = column()
            .flex_none()
            .p(px(12.))
            .gap(px(8.))
            .rounded(px(12.))
            .bg(rgb(SURFACE))
            .child(button_rounded(
                "about-open-friends",
                row()
                    .justify_between()
                    .child(title(label, 14., WHITE))
                    .child(icon("right", 14.).text_color(rgb(SOFT))),
                6.,
                Intent::OpenWin(Win::Friends),
                cx,
            ));
        if players.is_empty() {
            people = people.child(small("Ctrl + K   Найти друга"));
        } else {
            let current = players.iter().filter(|target| {
                target.current(app)
                    && app.rt.contacts[target.slot].availability
                        != crate::model::Availability::Private
            });
            let peers = row().gap(px(8.)).children(current.map(|target| {
                let idx = target.slot;
                let name = app.friend_label(idx);
                button_rounded(
                    ("about-friend", idx),
                    row()
                        .child(app.avatar(idx, 34., true))
                        .when(playing, |d| d.border_1().border_color(rgb(GREEN))),
                    99.,
                    Intent::Chat(target.clone()),
                    cx,
                )
                .tooltip(move |_, cx| {
                    let text = name.clone();
                    cx.new(|_| DockTip(text)).into()
                })
            }));
            people = people.child(peers);
        }

        let action = |id: &'static str, glyph, caption: &'static str, intent| {
            button_rounded(
                id,
                row()
                    .flex_1()
                    .min_w_0()
                    .h(px(38.))
                    .justify_center()
                    .gap(px(7.))
                    .bg(rgb(SURFACE))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(icon(glyph, 15.))
                    .child(title(caption, 13., WHITE)),
                11.,
                intent,
                cx,
            )
        };
        let actions = row()
            .flex_none()
            .gap(px(8.))
            .child(action("about-open-dash", "game", "В DASH", Intent::Game))
            .when(self.guide_app(app).is_some(), |d| {
                d.child(action(
                    "about-community",
                    "external",
                    "Сообщество",
                    Intent::Community,
                ))
            });
        let body = column()
            .flex_1()
            .gap(px(10.))
            .id("ws-about-body")
            .track_scroll(&self.pad.about)
            .overflow_y_scroll()
            .child(poster)
            .child(stats)
            .children(awards)
            .child(people);
        column().flex_1().gap(px(10.)).child(body).child(actions)
    }

    fn floating_window(
        &mut self,
        win: Win,
        rect: WinRect,
        is_top: bool,
        vis: f32,
        w: &Window,
        app: &Launcher,
        i: usize,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let game = &app.games[i];
        let body = match win {
            Win::About => self.about_window(app, i, rect, cx),
            Win::Friends => {
                let width = rect.w - FRAME_X;
                let height = rect.h - FRAME_Y;
                let inner = if let Some(dialog) = &self.chat.dialog {
                    self.dialog_view(app, dialog, width, height, cx)
                } else {
                    self.friends(app, game, cx)
                };
                column().flex_1().child(inner)
            }
            Win::Awards => self.awards(app, i, cx),
            Win::Guides => self.guides_view(game, rect.w - FRAME_X, rect.h - FRAME_Y, cx),
            Win::Notes => self.note_list(app, cx),
            Win::Downloads => self.downloads(app, cx),
            Win::Time => self.time(app, cx),
            Win::Photos => self.photos(app, game, w, cx),
        };
        let size = w.viewport_size();
        let (vw, vh) = (f32::from(size.width), f32::from(size.height));
        let expanded = self.workspace.expanded == Some(win);
        let expandable = matches!(
            win,
            Win::Friends | Win::Guides | Win::Photos | Win::Awards | Win::Notes
        );
        let header = row()
            .id(("ws-drag", win as usize))
            .w_full()
            .h(px(WIN_HEADER_H))
            .px(px(WIN_PAD_X))
            .flex_none()
            .justify_between()
            .gap(px(8.))
            .rounded_t(px(WIN_INNER_RADIUS))
            .bg(rgb(if is_top { 0x232323 } else { WIN_HEAD_BG }))
            .border_b_1()
            .border_color(rgb(BORDER))
            .when(!expanded, |h| h.cursor_grab())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |panel, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    panel.workspace.start_drag(win, e.position, vw, vh);
                    if let Some(tab) = win.tab() {
                        panel.tab = tab;
                    }
                    cx.notify();
                }),
            )
            .child(
                row()
                    .gap(px(8.))
                    .min_w_0()
                    .flex_1()
                    .child(icon(win.icon(), 17.).text_color(rgb(if is_top { WHITE } else { SOFT })))
                    .child(title(win.title(), 15., WHITE)),
            )
            .when(expandable, |d| {
                d.child(
                    row()
                        .id(("ws-expand", win as usize))
                        .size(px(28.))
                        .flex_none()
                        .justify_center()
                        .rounded_full()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(HOVER)))
                        .tooltip(move |_, cx| {
                            let tip = if expanded {
                                "Восстановить размер"
                            } else {
                                "Развернуть"
                            };
                            cx.new(|_| DockTip(tip.into())).into()
                        })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |panel, _, _, cx| {
                            cx.stop_propagation();
                            panel.workspace.toggle_expand(win);
                            cx.notify();
                        }))
                        .child(
                            icon(if expanded { "min" } else { "expand" }, 14.)
                                .text_color(rgb(SOFT)),
                        ),
                )
            })
            .child(
                div()
                    .id(("ws-close", win as usize))
                    .size(px(28.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(DANGER_BG)))
                    .active(|s| s.bg(rgb(0x3d3d3d)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |panel, _, window, cx| {
                        cx.stop_propagation();
                        panel.activate(&Intent::CloseWin(win), window, cx);
                    }))
                    .child(icon("x", 13.).text_color(rgb(SOFT))),
            );

        div()
            .id(("ws-win", win as usize))
            .debug_selector(move || win.title().into())
            .occlude()
            .absolute()
            .left(px(rect.x))
            .top(px(rect.y + 10. * (1. - vis)))
            .w(px(rect.w))
            .h(px(rect.h))
            .opacity(vis)
            .flex()
            .flex_col()
            .rounded(px(WIN_RADIUS))
            .bg(rgba(WIN_BG))
            .border_1()
            .border_color(rgb(if is_top { 0x575757 } else { 0x393939 }))
            .when(self.workspace.drag.is_none(), |d| d.shadow_lg())
            .when(self.workspace.drag.is_some() && is_top, |d| d.shadow_sm())
            .capture_any_mouse_down(cx.listener(move |panel, e: &MouseDownEvent, window, cx| {
                if e.button == MouseButton::Left && panel.workspace.top() != Some(win) {
                    panel.activate(&Intent::FocusWin(win), window, cx);
                }
            }))
            .child(header)
            .child(
                column()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .rounded_b(px(WIN_INNER_RADIUS))
                    .px(px(WIN_PAD_X))
                    .py(px(WIN_PAD_Y))
                    .child(body.overflow_hidden()),
            )
    }

    fn closing_ghost(win: Win, rect: WinRect, progress: f32, overlay_vis: f32) -> Div {
        let ease = ease_in_cubic(progress);
        let vis = (1. - ease) * overlay_vis;
        div()
            .absolute()
            .left(px(rect.x))
            .top(px(rect.y + 10. * ease))
            .w(px(rect.w))
            .h(px(rect.h))
            .opacity(vis)
            .flex()
            .flex_col()
            .rounded(px(WIN_RADIUS))
            .bg(rgba(WIN_BG))
            .border_1()
            .border_color(rgb(BORDER))
            .shadow_lg()
            .child(
                row()
                    .w_full()
                    .h(px(WIN_HEADER_H))
                    .px(px(WIN_PAD_X))
                    .flex_none()
                    .gap(px(8.))
                    .rounded_t(px(WIN_INNER_RADIUS))
                    .bg(rgb(WIN_HEAD_BG))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(icon(win.icon(), 15.).text_color(rgb(SOFT)))
                    .child(title(win.title(), 13.5, WHITE)),
            )
    }

    fn dock(
        &self,
        app: &Launcher,
        has_steam: bool,
        has_photos: bool,
        vw: f32,
        vis: f32,
        cx: &Context<Self>,
    ) -> Div {
        let labels = vw >= 1020.;
        let unread = app.rt.messenger.total_unread();
        let calling = app.overlay_call_for_game(&self.session.uid, cx).is_some();
        let item = |win: Win, text: &'static str| {
            let open = self.workspace.is_open(win);
            let active = self.workspace.top() == Some(win);
            let live = calling && win == Win::Friends;
            let fg = if active {
                0x141414
            } else if open {
                WHITE
            } else {
                SOFT
            };
            let tip = match win {
                Win::Friends if live => "Друзья и чат · Идёт звонок",
                Win::Friends => "Друзья и чат · Ctrl + K",
                Win::Photos => "Снимки · F4",
                _ => win.title(),
            };
            row()
                .id(("ws-dock", win as usize))
                .relative()
                .flex_none()
                .h(px(42.))
                .min_w(px(42.))
                .px(px(if labels { 12. } else { 10. }))
                .gap(px(7.))
                .justify_center()
                .rounded(px(13.))
                .cursor_pointer()
                .when(open, |d| d.bg(rgb(if active { WHITE } else { 0x343434 })))
                .hover(move |d| d.bg(rgb(if active { 0xdfdfdf } else { 0x404040 })))
                .tooltip(move |_, cx| cx.new(|_| DockTip(tip.into())).into())
                .on_click(cx.listener(move |panel, _, window, cx| {
                    panel.activate(&Intent::ToggleWin(win), window, cx);
                }))
                .child(
                    icon(if live { "volume" } else { win.icon() }, 18.)
                        .text_color(rgb(if live && !active { GREEN } else { fg })),
                )
                .when(labels || win == Win::Friends, |d| {
                    d.child(title(text, 13., fg))
                })
                .when(win == Win::Friends && unread > 0, |d| {
                    d.child(crate::view::nav_unread(unread, 17.))
                })
        };
        let divider = || {
            div()
                .w(px(1.))
                .h(px(22.))
                .mx(px(3.))
                .flex_none()
                .bg(rgb(0x444444))
        };
        let bar = row()
            .debug_selector(|| "overlay-dock".into())
            .occlude()
            .gap(px(4.))
            .p(px(6.))
            .rounded(px(19.))
            .bg(rgba(DOCK_BG))
            .border_1()
            .border_color(rgb(0x4a4a4a))
            .shadow_lg()
            .child(item(Win::About, "Об игре"))
            .child(item(Win::Awards, "Достижения"))
            .when(has_steam, |d| d.child(item(Win::Guides, "Руководства")))
            .child(divider())
            .child(item(Win::Friends, "Друзья"))
            .child(divider())
            .child(item(Win::Notes, "Заметки"))
            .child(item(Win::Downloads, "Загрузки"))
            .child(item(Win::Time, "Время"))
            .when(has_photos, |d| d.child(item(Win::Photos, "Снимки")));

        row()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(-12. * (1. - vis)))
            .h(px(DOCK_RESERVE))
            .pt(px(12.))
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgba(0x07070700), 0.),
                linear_color_stop(rgba(0x070707be), 1.),
            ))
            .opacity(vis)
            .justify_center()
            .child(bar)
    }

    // A Div's on_mouse_move is conditional on its own hitbox being hovered.
    // Floating windows occlude that hitbox, including the header being dragged.
    // Register before the pane listeners so capture survives overlap, clamping,
    // a fast release before paint and an out-of-bounds button-up.
    fn pointer_events(vw: f32, vh: f32, cx: &Context<Self>) -> impl IntoElement {
        let motion = cx.listener(move |panel, e: &MouseMoveEvent, _, cx| {
            panel.pad_pointer(Some(e.position), cx);
            if panel.workspace.drag.is_none() {
                return;
            }
            if e.pressed_button == Some(MouseButton::Left) {
                if panel.workspace.move_drag(e.position, vw, vh) {
                    cx.notify();
                }
            } else {
                panel.workspace.end_drag();
                cx.notify();
            }
            cx.stop_propagation();
        });
        let release = cx.listener(move |panel, e: &MouseUpEvent, _, cx| {
            if e.button == MouseButton::Left && panel.workspace.release_drag(e.position, vw, vh) {
                cx.notify();
            }
        });
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                    if phase.capture() {
                        motion(e, w, cx);
                    }
                });
                window.on_mouse_event(move |e: &MouseUpEvent, phase, w, cx| {
                    if phase.capture() {
                        release(e, w, cx);
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    pub(super) fn render_fullscreen(
        &mut self,
        app: &Launcher,
        i: usize,
        steam: Option<u32>,
        w: &mut Window,
        cx: &Context<Self>,
    ) -> Div {
        let now = Instant::now();
        let animate = should_animate(app);
        let (overlay_vis, mut animating) = self.workspace.overlay_progress(now, animate);
        if !animating && overlay_vis == 0. {
            return div().size_full();
        }
        let size = w.viewport_size();
        let (vw, vh) = (f32::from(size.width), f32::from(size.height));
        let game = &app.games[i];
        let has_photos = self.album_owner(app).is_some();

        let top = self.workspace.top();
        let mut windows =
            Vec::with_capacity(self.workspace.open.len() + self.workspace.win_closing.len());
        if animate && self.workspace.prune_closing(now) {
            animating = true;
            for &(win, rect, started) in &self.workspace.win_closing {
                let p = now.saturating_duration_since(started).as_secs_f32() * 1000. / WIN_HIDE_MS;
                windows.push(Self::closing_ghost(win, rect, p, overlay_vis).into_any_element());
            }
        }
        // A stationary layer must never freeze an opening or closing transition.
        let retained = self.workspace.behind_drag.as_ref().filter(|_| {
            !animating
                && !self
                    .workspace
                    .open
                    .iter()
                    .enumerate()
                    .any(|(idx, &win)| self.workspace.win_open_factor(win, idx, now, animate).1)
        });
        let first = if let Some(layer) = retained {
            let style = div().absolute().inset_0().size_full().style().clone();
            windows.push(layer.clone().cached(style).into_any_element());
            self.workspace.open.len().saturating_sub(1)
        } else {
            0
        };
        let moving = retained.is_some();
        #[cfg(test)]
        if moving {
            self.workspace.moving_builds += 1;
        }
        for idx in first..self.workspace.open.len() {
            let win = self.workspace.open[idx];
            let rect = self.workspace.peek_rect(win, vw, vh);
            let is_top = Some(win) == top;
            let (win_vis, win_anim) = self.workspace.win_open_factor(win, idx, now, animate);
            animating |= win_anim;
            let vis = overlay_vis * win_vis;
            let el = self.floating_window(win, rect, is_top, vis, w, app, i, cx);
            windows.push(el.into_any_element());
        }
        if animating {
            w.request_animation_frame();
        }
        let scrim_alpha = (0x98 as f32 * overlay_vis).round() as u32;

        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgba(0x09090900 | scrim_alpha))
            .text_color(rgb(WHITE))
            .font_family("Segoe UI")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .capture_any_mouse_down(cx.listener(|panel, _, _, cx| panel.pad_pointer(None, cx)))
            .child(Self::pointer_events(vw, vh, cx))
            .when(!moving, |d| {
                d.child(self.top_bar(app, game, vw, overlay_vis, cx))
            })
            .children(windows)
            .when(!moving, |d| {
                d.child(if self.pad.visible {
                    self.pad_hints(app, vw)
                        .absolute()
                        .bottom_0()
                        .opacity(overlay_vis)
                } else {
                    self.dock(app, steam.is_some(), has_photos, vw, overlay_vis, cx)
                })
            })
            // Don't invalidate unrelated hover styles as the cursor crosses
            // other panes or leaves the dragged header at a clamped edge.
            .when(moving, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .cursor(gpui::CursorStyle::ClosedHand),
                )
            })
            .children(self.call_banner(app, vw, cx))
            .children(self.exit_feedback(vw, cx))
            .children(self.pad_modal(app, w))
    }
}

#[cfg(all(test, feature = "previews"))]
mod tests {
    use super::{
        ru_date, Intent, Launcher, Panel, Session, Store, Surface, Win, DOCK_RESERVE, TOP_BAR_H,
    };
    use crate::runtime;
    use gpui::{point, prelude::*, px, size, Entity};
    use std::time::Instant;

    fn setup(cx: &mut gpui::TestAppContext) -> (Entity<Launcher>, Session) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let session = owner.update(cx, |app, _| {
            app.demo = true;
            app.rt = runtime::Runtime::preview();
            Session {
                profile: app.rt.profile_key,
                uid: app.games[0].uid.clone(),
                store: Store::Steam,
            }
        });
        (owner, session)
    }

    #[gpui::test]
    fn workspace_keeps_both_columns_and_the_dock_on_screen(cx: &mut gpui::TestAppContext) {
        let (owner, session) = setup(cx);
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        for (vw, vh) in [
            (720., 500.),
            (1024., 576.),
            (1280., 720.),
            (1920., 1080.),
            (2560., 1080.),
        ] {
            ui.simulate_resize(size(px(vw), px(vh)));
            ui.run_until_parked();
            panel.read_with(ui, |p, _| {
                let about = p.workspace.peek_rect(Win::About, vw, vh);
                let friends = p.workspace.peek_rect(Win::Friends, vw, vh);
                assert!(about.x + about.w + 12. <= friends.x);
                if vw >= 1280. {
                    let awards = p.workspace.peek_rect(Win::Awards, vw, vh);
                    assert!(about.x + about.w < awards.x);
                    assert!(awards.x + awards.w < friends.x);
                }
                for win in [
                    Win::About,
                    Win::Friends,
                    Win::Awards,
                    Win::Notes,
                    Win::Guides,
                    Win::Downloads,
                    Win::Time,
                    Win::Photos,
                ] {
                    let r = p.workspace.peek_rect(win, vw, vh);
                    assert!(r.x >= super::EDGE && r.x + r.w <= vw - super::EDGE);
                    assert!(r.y >= TOP_BAR_H && r.y + r.h <= vh - DOCK_RESERVE);
                }
            });
            #[cfg(debug_assertions)]
            {
                let dock = ui.debug_bounds("overlay-dock").unwrap();
                assert!(dock.left() >= px(0.) && dock.right() <= px(vw));
                assert!(dock.bottom() <= px(vh) && dock.bottom() >= px(vh - 7.));
                let about = ui.debug_bounds(Win::About.title()).unwrap();
                let friends = ui.debug_bounds(Win::Friends.title()).unwrap();
                assert!(about.right() < friends.left());
                assert!(friends.bottom() <= dock.top());
            }
        }
    }

    #[gpui::test]
    fn keyboard_follows_front_window_and_search_reopens_friends(cx: &mut gpui::TestAppContext) {
        let (owner, session) = setup(cx);
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(1280.), px(720.)));
        ui.update(|w, cx| {
            panel.update(cx, |p, cx| {
                p.activate(&Intent::CloseWin(Win::Friends), w, cx);
                p.activate(&Intent::OpenWin(Win::Notes), w, cx);
            })
        });
        ui.simulate_keystrokes("a b tab c ctrl-k d");
        panel.read_with(ui, |p, _| {
            assert_eq!(p.notes.editor.text, "ab");
            assert_eq!(p.workspace.top(), Some(Win::Friends));
            assert_eq!(p.friends.editor.text, "d");
        });
        ui.update(|_, cx| {
            panel.update(cx, |p, _| {
                let ws = &mut p.workspace;
                let original = ws.peek_rect(Win::Friends, 1280., 720.);
                ws.toggle_expand(Win::Friends);
                assert!(ws.peek_rect(Win::Friends, 1280., 720.).w > original.w);
                ws.toggle_expand(Win::Friends);
                assert_eq!(ws.peek_rect(Win::Friends, 1280., 720.), original);
            })
        });
    }

    #[gpui::test]
    fn overlay_drag_reuses_the_background_and_commits_the_release(cx: &mut gpui::TestAppContext) {
        use gpui::{Modifiers, MouseButton};
        let (owner, session) = setup(cx);
        owner.update(cx, |app, _| app.snapshot = Some("overlay-chat".into()));
        let (panel, ui) = cx.add_window_view(|w, cx| {
            let mut p = Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx);
            p.chat = crate::overlay::chat::preview(owner.read(cx));
            p.workspace.open_and_focus(Win::Awards);
            p.workspace.focus(Win::Friends);
            p
        });
        let (vw, vh) = (1920., 1080.);
        ui.simulate_resize(size(px(vw), px(vh)));
        ui.run_until_parked();
        let initial = panel.read_with(ui, |p, _| {
            assert!(p.chat.dialog.is_some());
            p.workspace.peek_rect(Win::Friends, vw, vh)
        });
        let pointer = |delta: f32| {
            point(
                px(initial.x + 82. - delta),
                px(initial.y + 21. + delta * 0.125),
            )
        };
        let button = MouseButton::Left;
        let mods = Modifiers::default();
        ui.simulate_click(pointer(0.), mods);
        panel.read_with(ui, |p, _| {
            assert!(!p.workspace.positions.contains_key(&Win::Friends))
        });
        let before = panel.read_with(ui, |p, _| {
            (p.workspace.stationary_builds, p.workspace.moving_builds)
        });
        ui.simulate_mouse_down(pointer(0.), button, mods);
        panel.read_with(ui, |p, _| {
            assert!(p.workspace.drag.is_some(), "header missed")
        });
        let started = Instant::now();
        for step in 1..=64 {
            let offset = step as f32 * 8.;
            ui.simulate_mouse_move(pointer(offset), button, mods);
            panel.read_with(ui, |p, _| {
                let rect = p.workspace.peek_rect(Win::Friends, vw, vh);
                assert!(
                    (rect.x - (initial.x - offset)).abs() < 0.01,
                    "step={step}, x={}, initial={initial:?}, layers={}",
                    rect.x,
                    p.workspace.stationary_builds
                );
                assert!((rect.y - (initial.y + offset * 0.125)).abs() < 0.01);
            });
        }
        let (count, frames) = panel.read_with(ui, |p, _| {
            (p.workspace.stationary_builds, p.workspace.moving_builds)
        });
        let rebuilt = count - before.0;
        let drawn = frames - before.1;
        println!(
            "overlay drag: 64 chat moves, drawn={drawn}, stationary builds={rebuilt}, elapsed={:?}",
            started.elapsed()
        );
        assert!(drawn >= 64, "only {drawn} live frames");
        assert!(
            (1..=3).contains(&rebuilt),
            "background rebuilt {rebuilt} times"
        );
        panel.update(ui, |p, cx| {
            p.invalidate_people();
            cx.notify();
        });
        ui.run_until_parked();
        panel.read_with(ui, |p, _| assert!(p.workspace.stationary_builds > count));

        // Repeat the same path in both directions. Count real paints instead
        // of asserting wall times, which depend on the machine and other apps.
        let mut samples = [Vec::new(), Vec::new()];
        for rebuild in [true, false, false, true] {
            let from = panel.read_with(ui, |p, _| p.workspace.stationary_builds);
            for step in (0..64).rev().chain(1..=64) {
                panel.update(ui, |p, _| {
                    if rebuild {
                        p.workspace.invalidate_background();
                    }
                });
                let start = Instant::now();
                ui.simulate_mouse_move(pointer(step as f32 * 8.), button, mods);
                samples[rebuild as usize].push(start.elapsed().as_micros());
            }
            let rebuilt = panel.read_with(ui, |p, _| p.workspace.stationary_builds) - from;
            if rebuild {
                assert!(rebuilt >= 128);
            } else {
                assert!(rebuilt <= 2);
            }
        }
        for (scenario, times) in ["retained", "rebuild"].into_iter().zip(&mut samples) {
            times.sort_unstable();
            println!(
                "overlay drag {scenario} us: n={} p50={} p95={}",
                times.len(),
                times[times.len() / 2],
                times[times.len() * 95 / 100]
            );
        }
        // Jump across another panel without passing through the intermediate
        // header hit boxes. The last button-up must still commit exactly.
        ui.simulate_mouse_move(point(px(235.), px(260.)), button, mods);
        panel.read_with(ui, |p, _| {
            assert_eq!(p.workspace.peek_rect(Win::Friends, vw, vh).x.round(), 153.);
        });
        panel.update(ui, |p, cx| {
            p.workspace.close(Win::Awards);
            assert!(p.workspace.behind_drag.is_none());
            cx.notify();
        });
        ui.simulate_mouse_up(pointer(552.), button, mods);
        panel.read_with(ui, |p, _| {
            let rect = p.workspace.peek_rect(Win::Friends, vw, vh);
            assert!((rect.x - (initial.x - 552.)).abs() < 0.01);
            assert!(p.workspace.drag.is_none() && p.workspace.behind_drag.is_none());
            assert!(p.chat.dialog.is_some());
        });
    }

    #[gpui::test]
    fn default_layout_toggles_focuses_and_clamps_drag(cx: &mut gpui::TestAppContext) {
        let (owner, session) = setup(cx);
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(1280.), px(720.)));
        panel.read_with(ui, |p, _| {
            assert_eq!(p.workspace.open, vec![Win::About, Win::Friends]);
            assert_eq!(p.workspace.top(), Some(Win::Friends));
        });
        ui.update(|w, cx| {
            panel.update(cx, |p, cx| {
                p.activate(&Intent::ToggleWin(Win::Notes), w, cx);
                assert!(p.workspace.is_open(Win::Notes));
                assert_eq!(p.workspace.top(), Some(Win::Notes));
                p.activate(&Intent::FocusWin(Win::About), w, cx);
                assert_eq!(p.workspace.top(), Some(Win::About));
                p.workspace
                    .start_drag(Win::About, point(px(100.), px(120.)), 1280., 720.);
                p.workspace
                    .move_drag(point(px(-500.), px(-200.)), 1280., 720.);
                let r = p.workspace.peek_rect(Win::About, 1280., 720.);
                assert_eq!(r.x, 16.);
                assert_eq!(r.y, TOP_BAR_H);
                p.workspace
                    .move_drag(point(px(2500.), px(2500.)), 1280., 720.);
                let r2 = p.workspace.peek_rect(Win::About, 1280., 720.);
                assert!(r2.x + r2.w <= 1280. - 16. + 0.5);
                assert!(r2.y + r2.h <= 720. - DOCK_RESERVE + 0.5);
                assert!(p.workspace.end_drag());
                p.activate(&Intent::ToggleWin(Win::Notes), w, cx);
                assert_eq!(p.workspace.top(), Some(Win::Notes));
                p.activate(&Intent::ToggleWin(Win::Notes), w, cx);
                assert!(!p.workspace.is_open(Win::Notes));
            });
        });
    }

    #[gpui::test]
    fn animated_return_survives_switch_to_compact_layout(cx: &mut gpui::TestAppContext) {
        let (owner, session) = setup(cx);
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner, session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(1280.), px(720.)));
        ui.run_until_parked();
        let win = ui.update(|w, cx| {
            panel.update(cx, |p, cx| {
                assert!(p.workspace.active);
                // Preview windows normally skip the animation.
                p.toggle_animated_close(w, cx);
            });
            w.window_handle()
        });
        ui.simulate_resize(size(px(640.), px(480.)));
        ui.run_until_parked();
        panel.read_with(ui, |p, _| {
            assert!(!p.workspace.active);
            assert!(p.workspace.closing_overlay.is_some());
        });
        ui.executor().advance_clock(super::OVERLAY_HIDE);
        ui.run_until_parked();
        assert!(win.update(cx, |_, _, _| ()).is_err());
    }

    #[gpui::test]
    fn cancelled_return_cannot_close_a_reopened_pane(cx: &mut gpui::TestAppContext) {
        let (owner, session) = setup(cx);
        let win = cx.add_window(|w, cx| Panel::new(owner, session, Surface::PREVIEW, w, cx));
        win.update(cx, |p, w, cx| p.toggle_animated_close(w, cx))
            .unwrap();
        cx.run_until_parked();
        win.update(cx, |p, w, cx| p.activate(&Intent::OpenWin(Win::Time), w, cx))
            .unwrap();
        cx.executor().advance_clock(super::OVERLAY_HIDE);
        cx.run_until_parked();
        win.update(cx, |p, _, _| {
            assert!(p.workspace.closing_overlay.is_none());
            assert_eq!(p.workspace.top(), Some(Win::Time));
        })
        .unwrap();
    }

    #[gpui::test]
    fn exit_confirmation_cancels_on_escape_and_layout_persists(cx: &mut gpui::TestAppContext) {
        let (owner, session) = setup(cx);
        let first = cx.add_window(|w, cx| {
            Panel::new(owner.clone(), session.clone(), Surface::PREVIEW, w, cx)
        });
        first
            .update(cx, |p, w, cx| {
                p.activate(&Intent::OpenWin(Win::Time), w, cx);
                p.activate(&Intent::ExitGame, w, cx);
                assert!(p.workspace.confirm_exit.is_some());
            })
            .unwrap();
        cx.simulate_keystrokes(first.into(), "escape");
        first
            .update(cx, |p, _, _| {
                assert!(p.workspace.confirm_exit.is_none());
            })
            .unwrap();
        first
            .update(cx, |p, w, cx| {
                p.activate(&Intent::Resume, w, cx);
            })
            .unwrap();
        assert!(first.update(cx, |_, _, _| ()).is_err());

        let reopened = cx.add_window(|w, cx| {
            Panel::new(owner.clone(), session.clone(), Surface::PREVIEW, w, cx)
        });
        reopened
            .update(cx, |p, _, _| {
                assert!(p.workspace.is_open(Win::Time));
            })
            .unwrap();
    }

    #[gpui::test]
    fn panel_title_identifies_dash_and_keeps_private_games_out(cx: &mut gpui::TestAppContext) {
        let (owner, session) = setup(cx);
        owner.update(cx, |app, _| {
            app.games[0].title = "Deadlock".into();
            app.games[0].owned = true;
            app.rt.prefs.hidden.remove(&session.uid);
            app.rt.prefs.private.remove(&session.uid);
        });
        let (_, ui) = cx.add_window_view(|w, cx| {
            Panel::new(owner.clone(), session.clone(), Surface::PREVIEW, w, cx)
        });
        assert_eq!(
            ui.window_title().as_deref(),
            Some("DASH — Игровой оверлей · Deadlock")
        );
        owner.update(ui, |app, _| {
            app.rt.prefs.private.insert(session.uid.clone());
            assert_eq!(session.panel_title(app), "DASH — Игровой оверлей");
        });
    }

    #[gpui::test]
    fn keyboard_exit_defaults_to_cancel_and_requires_a_visible_choice(
        cx: &mut gpui::TestAppContext,
    ) {
        let (owner, session) = setup(cx);
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner, session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(1280.), px(720.)));
        ui.simulate_keystrokes("ctrl-f4 enter");
        panel.read_with(ui, |p, _| {
            assert!(p.workspace.confirm_exit.is_none());
            assert!(p.workspace.exit_message.is_none());
        });
        ui.simulate_keystrokes("ctrl-f4 right escape ctrl-f4 tab left enter");
        panel.read_with(ui, |p, _| {
            assert!(p.workspace.confirm_exit.is_none());
            assert!(p.workspace.exit_message.is_none());
        });
        ui.simulate_keystrokes("ctrl-f4");
        ui.update(|_, cx| {
            panel.update(cx, |p, _| {
                let ticket = p.workspace.confirm_exit.unwrap();
                assert!(p.workspace.exit_key(ticket, "right").is_none());
                assert!(p.workspace.exit_key(ticket, "enter").is_none());
            })
        });
        ui.simulate_keystrokes("right");
        ui.run_until_parked();
        ui.simulate_event(gpui::KeyDownEvent {
            keystroke: gpui::Keystroke {
                key: "enter".into(),
                key_char: None,
                modifiers: gpui::Modifiers::default(),
            },
            is_held: true,
            prefer_character_input: false,
        });
        ui.simulate_keystrokes("ctrl-enter");
        panel.read_with(ui, |p, _| {
            assert!(p.workspace.confirm_exit.is_some());
            assert!(p.workspace.exit_message.is_none());
        });
        ui.simulate_keystrokes("enter");
        panel.read_with(ui, |p, _| {
            assert!(p.workspace.confirm_exit.is_none());
            // Only explicit confirmation attempts WM_CLOSE. A preview has no target.
            assert!(p.workspace.exit_message.is_some());
        });
    }

    #[gpui::test]
    fn focus_loss_cancels_exit_instead_of_sending_it(cx: &mut gpui::TestAppContext) {
        let (owner, session) = setup(cx);
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner, session, Surface::PREVIEW, w, cx));
        ui.update(|w, _| w.activate_window());
        ui.run_until_parked();
        ui.simulate_keystrokes("ctrl-f4 right");
        panel.read_with(ui, |p, _| assert!(p.workspace.confirm_exit.is_some()));
        ui.deactivate_window();
        panel.read_with(ui, |p, _| {
            assert!(p.workspace.confirm_exit.is_none());
            assert!(p.workspace.exit_message.is_none());
        });
    }

    #[gpui::test]
    fn stale_confirmation_cannot_close_a_new_prompt(cx: &mut gpui::TestAppContext) {
        let (owner, session) = setup(cx);
        let panel = cx.add_window(|w, cx| Panel::new(owner, session, Surface::PREVIEW, w, cx));
        panel
            .update(cx, |p, w, cx| {
                p.activate(&Intent::ExitGame, w, cx);
                let current = p.workspace.confirm_exit.unwrap();
                let stale = current - std::time::Duration::from_secs(1);
                p.activate(&Intent::ConfirmExit(stale), w, cx);
                assert_eq!(p.workspace.confirm_exit, Some(current));
                assert!(p.workspace.exit_message.is_none());
                p.activate(&Intent::ConfirmExit(current), w, cx);
                assert!(p.workspace.confirm_exit.is_none());
                assert!(p.workspace.exit_message.is_some());
            })
            .unwrap();
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn pointer_exit_needs_a_separate_button_and_shows_rejected_request(
        cx: &mut gpui::TestAppContext,
    ) {
        let (owner, session) = setup(cx);
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner, session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(1280.), px(720.)));
        ui.run_until_parked();
        let click = |ui: &mut gpui::VisualTestContext, id: &'static str| {
            let bounds = ui.debug_bounds(id).unwrap();
            ui.simulate_click(
                point(bounds.left() + px(12.), bounds.top() + px(16.)),
                gpui::Modifiers::default(),
            );
            ui.run_until_parked();
        };
        click(ui, "exit-game");
        assert!(ui.debug_bounds("exit-confirmation").is_some());
        click(ui, "exit-cancel");
        assert!(ui.debug_bounds("exit-confirmation").is_none());
        assert!(ui.debug_bounds("exit-notice").is_none());
        click(ui, "exit-game");
        click(ui, "exit-confirm");
        assert!(ui.debug_bounds("exit-notice").is_some());
        panel.read_with(ui, |p, _| assert!(p.workspace.confirm_exit.is_none()));
    }

    #[::core::prelude::v1::test]
    fn russian_date_formats_cleanly() {
        let ts = jiff::civil::date(2026, 12, 28)
            .at(0, 28, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap();
        assert_eq!(ru_date(&ts), "пн, 28 декабря 2026 г.");
    }

    #[::core::prelude::v1::test]
    fn animation_curves_and_closing_lifecycle() {
        use super::{ease_in_cubic, ease_out_quint, Workspace, WIN_HIDE_MS};
        use std::time::{Duration, Instant};

        assert_eq!(ease_out_quint(0.), 0.);
        assert_eq!(ease_out_quint(1.), 1.);
        assert!(ease_out_quint(0.5) > 0.9);
        assert_eq!(ease_in_cubic(0.), 0.);
        assert_eq!(ease_in_cubic(1.), 1.);
        assert!(ease_in_cubic(0.5) < 0.2);

        let mut ws = Workspace::new(None, false);
        let past = Instant::now() - Duration::from_secs(1);
        ws.opened_at = past;
        ws.closing_overlay = Some(Instant::now());
        let (vis, running) = ws.overlay_progress(Instant::now(), true);
        assert!(running && vis > 0. && vis <= 1.);
        ws.cancel_overlay_close();
        assert!(ws.closing_overlay.is_none());
        let before = ws.opened_at;
        ws.cancel_overlay_close();
        assert_eq!(ws.opened_at, before);

        ws.start_win_close(Win::About, 1280., 720., true);
        assert!(!ws.is_open(Win::About));
        assert_eq!(ws.win_closing.len(), 1);
        let after = Instant::now() + Duration::from_millis((WIN_HIDE_MS as u64) + 20);
        assert!(!ws.prune_closing(after));
        assert!(ws.win_closing.is_empty());
    }
}
