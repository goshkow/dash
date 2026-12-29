use super::*;

impl Launcher {
    pub(crate) fn workshop_search_field(
        &self,
        mut d: Div,
        w: f32,
        y: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let app = self.rt.community.app;
        let q = &self.rt.community.workshop_query;
        let focused = q.focused && self.popup == D::None;
        let filled = !q.editor.text.is_empty() || !q.applied.is_empty();
        let width = w - 117.;
        let field = rect(0., 0., width, 40.)
            .id("workshop-query")
            .rounded(px(11.))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(if focused { rgb(ACCENT) } else { rgb(EDGE) })
            .cursor_text()
            .hover(|s| s.bg(rgb(0x303030)))
            .child(glyph(14., 19., "search", 18., SOFT))
            .child(rect(42., 4., width - 110., 30.).child(q.editor.field(
                "Найти в Мастерской",
                focused,
                15.,
            )))
            .when(!filled && !focused, |s| {
                s.child(label(width - 62., 19., 56., "Ctrl K", 13., MED, MUTED))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |a, e, _, cx| {
                    a.focus_workshop_search(app, Some(e));
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        let search = rect(width + 9., 0., 108., 40.)
            .id("workshop-go")
            .rounded(px(11.))
            .bg(rgb(0x353535))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .hover(|s| s.bg(rgb(0x454545)))
            .child(font("Найти", 15., MED, WHITE))
            .on_click(cx.listener(move |a, _, _, cx| {
                cx.stop_propagation();
                a.submit_workshop_search(app, false, cx)
            }));
        let area = rect(0., y, w, 40.)
            .child(field)
            .child(search)
            .when(filled, |s| {
                s.child(
                    rect(width - 36., 4., 32., 32.)
                        .id("workshop-clear")
                        .rounded_full()
                        .occlude()
                        .cursor_pointer()
                        .child(glyph(8., 16., "x", 16., SOFT))
                        .hover(|e| e.bg(rgb(HOVER)))
                        .on_click(cx.listener(move |a, _, _, cx| {
                            cx.stop_propagation();
                            a.submit_workshop_search(app, true, cx)
                        })),
                )
            })
            .when(focused, |s| {
                s.on_mouse_down_out(cx.listener(move |a, _, _, cx| {
                    if a.rt.community.app == app {
                        a.rt.community.workshop_query.revert();
                        cx.notify();
                    }
                }))
            });
        d = d.child(area);
        (d, y + 58.)
    }
}
