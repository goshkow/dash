use super::*;
use gpui::{AppContext, TestAppContext};

const K: Key = Key(2, 94);
const OTHER: Key = Key(2, 0);
const RAW: &str = r#"<div data-slotjson='{"slot":0,"appid":11,"purchaseid":"94"}'></div>
<div data-slotjson='{&quot;slot&quot;:1,&quot;appid&quot;:22}'></div>"#;
const FIELD:&str="<input type='hidden' name='rgShowcaseConfig[2_94][0][appid]' value='11'><input type='hidden' name='rgShowcaseConfig[2_94][1][appid]' value='22'>";

fn source(body: &str) -> String {
    super::super::tests::example()
        .replace("value='6'", "value='2'")
        .replace("data-eshowcasetype='6'", "data-eshowcasetype='2'")
        .replace("rgShowcaseConfig[6][0]", "rgShowcaseConfig[2][0]")
        .replace("showcase_style_6_94", "showcase_style_2_94")
        .replace("rgShowcaseStyle[6_94]", "rgShowcaseStyle[2_94]")
        .replace(
            "<input type='hidden' name='rgShowcaseConfig[6_94][0][appid]' value='11'>",
            body,
        )
}

fn parse(body: &str) -> Form {
    Form::parse(&source(body)).unwrap().0
}

fn read_after(body: &str, prior: &Form) -> Form {
    Form::parse_bound(&source(body), Some(prior)).unwrap().0
}

fn step(slot: usize, before: u32, after: u32) -> Step {
    Step::Slot {
        key: K,
        slot,
        before,
        after,
    }
}

#[test]
fn collector_fields_only_write_the_selected_purchase_and_slot() {
    let base = parse(FIELD);
    let mut draft = base.clone();
    assert_eq!(draft.selected_app(OTHER, 0), Some(42));
    assert_eq!(draft.selected_app(K, 1), Some(22));
    assert!(!draft.assign(K, 1, 11));
    assert!(!draft.assign(K, 2, 57));
    assert!(draft.assign(K, 1, 57));
    assert_eq!(draft.changed_games(&base), [57]);
    let mut expected = base.fields();
    expected
        .iter_mut()
        .find(|(k, _)| k == "rgShowcaseConfig[2_94][1][appid]")
        .unwrap()
        .1 = "57".into();
    assert_eq!(draft.fields(), expected);
    assert!(draft.updates(&base).unwrap().is_empty());
    let plan = Plan::build(&base, &draft).unwrap();
    assert_eq!(plan.steps, [Step::Form]);
    assert!(draft.corresponds(&plan.form));
    assert!(!base.corresponds(&plan.form));
}

#[test]
fn collector_bad_binding_blocks_the_whole_post_even_after_an_unrelated_change() {
    for markup in [
        FIELD.replace("[2_94]", "[2]"),
        FIELD.replace("[2_94]", "[2_95]"),
        format!("{FIELD}<input type='hidden' name='rgShowcaseConfig[2_94][1][appid]' value='22'>"),
        format!(
            "{FIELD}<input type='hidden' name='rgShowcaseConfig[2_94][1][appid][]' value='23'>"
        ),
        format!("{FIELD}<input type='hidden' name='rgShowcaseConfig[2_94][1]' value='23'>"),
    ] {
        let base = parse(&markup);
        assert!(base.loaded_phase() == Phase::ReadOnly);
        assert_eq!(base.order[..2], [OTHER, K]);
        let mut draft = base.clone();
        draft.order.swap(0, 1);
        assert!(draft.valid());
        assert_ne!(draft.fields(), base.fields());
        assert_eq!(draft.submission_fields(), Err(Error::Invalid));
        assert!(Plan::build(&base, &draft).is_none());
        let mut state = State {
            phase: base.loaded_phase(),
            draft: base.clone(),
            base,
            ..Default::default()
        };
        state.edit(Action::Swap(0, 1));
        assert!(!state.dirty() && state.phase == Phase::ReadOnly);
    }
}

#[test]
fn collector_sparse_metadata_matches_explicit_slots_and_never_guesses_missing_ones() {
    let fields =
        format!("{FIELD}<input type='hidden' name='rgShowcaseConfig[2_94][2][appid]' value='33'>");
    let sparse = r#"<div data-slotjson='{"slot":2,"appid":33}'></div><div data-slotjson=''></div><div data-slotjson='{"slot":0,"appid":11}'></div>"#;
    let mut draft = parse(&format!("{sparse}{fields}"));
    assert!(draft.loaded_phase() == Phase::Ready);
    assert_eq!(draft.collection(K), Some([11, 22, 33].as_slice()));
    assert!(draft.assign(K, 1, 57));
    assert!(draft.submission_fields().is_ok());
    assert!(parse(sparse).collection(K).is_none());
    for bad in [sparse.replace(":33", ":42"), sparse.replace(":2,", ":3,")] {
        let draft = parse(&format!("{bad}{fields}"));
        assert_eq!(draft.submission_fields(), Err(Error::Invalid));
    }
}

#[test]
fn collector_rejects_unbound_duplicate_or_displaced_slots() {
    for markup in [
        FIELD.replace("[1]", "[0]"),
        FIELD.replace("[1]", "[2]"),
        FIELD.replace("2_94", "2_95"),
        FIELD.replace("type='hidden'", "type='hidden' readonly"),
        FIELD.replace("value='22'", "value='11'"),
        FIELD.replace("value='22'", "value='4294967296'"),
        RAW.replace("94", "15"),
        RAW.replace(r#""94""#, "null"),
        RAW.replace(":11,", r#":11,"customization_type":null,"#),
        RAW.replace(":1,", ":0,"),
        RAW.replace(":1,", ":3,"),
        RAW.replace(":22", ":11"),
        RAW.replace(":22", ":null"),
        format!("{RAW}{}", FIELD.replace("22", "44")),
        String::new(),
    ] {
        let mut f = parse(&markup);
        assert!(f.collection(K).is_none(), "{markup}");
        assert!(!f.assign(K, 0, 57));
    }
}

#[test]
fn collector_json_writes_order_moves_and_verify_each_reread() {
    let base = parse(RAW);
    let mut draft = base.clone();
    assert!(draft.assign(K, 1, 57));
    assert!(draft.assign(K, 0, 22));
    assert_eq!(draft.updates(&base).unwrap(), [(K, 1, 57), (K, 0, 22)]);
    assert_eq!(draft.fields(), base.fields());
    let plan = Plan::build(&base, &draft).unwrap();
    assert_eq!(plan.steps, [step(1, 22, 57), step(0, 11, 22)]);
    let mut expected = base.clone();
    plan.advance(&mut expected, plan.steps[0]).unwrap();
    let partial = parse(&RAW.replace(":22", ":57"));
    assert!(partial.corresponds(&expected));
    assert!(!partial.corresponds(&draft));
    assert!(!base.corresponds(&expected));
    assert_eq!(
        plan.advance(&mut expected, plan.steps[0]),
        Err(Error::Invalid)
    );
    plan.advance(&mut expected, plan.steps[1]).unwrap();
    assert!(draft.corresponds(&expected));
    let mut cycle = draft.clone();
    assert!(cycle.assign(K, 1, 11));
    assert_eq!(
        cycle.updates(&base).unwrap(),
        [(K, 0, 0), (K, 1, 11), (K, 0, 22)]
    );
    let mut state = State {
        phase: Phase::Ready,
        draft: cycle,
        base,
        ..Default::default()
    };
    state.edit(Action::Review);
    assert!(state.phase == Phase::Review && state.note.is_none());
    assert_eq!(
        state.steps,
        [step(0, 11, 0), step(1, 22, 11), step(0, 0, 22)]
    );
    state.edit(Action::ClearSlot);
    assert!(state.reviewed_plan().is_some());
    state.steps.pop();
    assert!(state.reviewed_plan().is_none());
    state.phase = Phase::Reconcile;
    state.edit(Action::Review);
    state.edit(Action::Submit);
    assert!(state.phase == Phase::Reconcile);
}

#[test]
fn collector_hidden_exchange_is_one_form_and_clear_is_explicit() {
    let base = parse(FIELD);
    let mut draft = base.clone();
    assert!(!draft.exchange(K, 0, 0));
    assert!(!draft.exchange(K, 0, 2));
    assert!(draft.exchange(K, 0, 1));
    let plan = Plan::build(&base, &draft).unwrap();
    assert_eq!(plan.steps, [Step::Form]);
    let swapped = parse(
        &FIELD
            .replace("11", "33")
            .replace("22", "11")
            .replace("33", "22"),
    );
    assert!(plan.form.corresponds(&swapped));
    let mut state = State {
        base: base.clone(),
        draft: draft.clone(),
        phase: Phase::Ready,
        ..Default::default()
    };
    state.edit(Action::Review);
    assert_eq!(state.steps, [Step::Form]);
    assert_eq!(state.form_slots(), [step(0, 11, 22), step(1, 22, 11)]);
    assert!(draft.exchange(K, 1, 0));
    assert!(Plan::build(&base, &draft).unwrap().steps.is_empty());
    assert!(draft.assign(K, 0, 0));
    let clear = Plan::build(&base, &draft).unwrap();
    assert_eq!(clear.steps, [step(0, 11, 0)]);
    assert_eq!(clear.form.fields(), base.fields());
    for empty in ["", "0"] {
        let actual = parse(&FIELD.replace("11", empty));
        assert!(actual.corresponds(&draft));
        let mut moved = actual.clone();
        assert!(moved.exchange(K, 0, 1));
        let plan = Plan::build(&actual, &moved).unwrap();
        assert_eq!(plan.steps, [Step::Form]);
        let expected = parse(&FIELD.replace("22", empty).replace("11", "22"));
        assert!(plan.form.corresponds(&expected));
    }
}

#[test]
fn collector_blank_json_needs_a_prior_binding_and_exact_markers() {
    let base = parse(RAW);
    let blank = "<div data-slotjson=''></div>";
    let other = r#"<div data-slotjson='{"slot":1,"appid":22}'></div>"#;
    let sparse = format!("{other}{blank}");
    assert!(parse(&sparse).collection(K).is_none());
    let partial = read_after(&sparse, &base);
    assert_eq!(partial.collection(K), Some([0, 22].as_slice()));
    assert_eq!(partial.collection(OTHER), Some([42].as_slice()));
    let mut expected = base.clone();
    assert!(expected.assign(K, 0, 0));
    assert!(partial.corresponds(&expected));
    assert!(!partial.corresponds(&base));
    // Unidentified placeholders may already have existed before the first
    // write. Keep them out of the editor and require their exact count too.
    let with_blanks = parse(&format!("{RAW}{blank}{blank}"));
    let mut desired = with_blanks.clone();
    assert_eq!(desired.collection(K), Some([11, 22].as_slice()));
    assert!(!desired.assign(K, 2, 33));
    assert!(desired.assign(K, 0, 0));
    assert!(read_after(&format!("{sparse}{blank}{blank}"), &with_blanks).corresponds(&desired));
    assert!(!read_after(&sparse, &with_blanks).corresponds(&desired));
    for bad in [
        other.to_owned(),
        format!("{sparse}{blank}"),
        sparse.replace(":1,", ":2,"),
        sparse.replace(":22", ":55"),
        sparse.replace(":22", r#":22,"purchaseid":9"#),
        sparse.replace("''", "'{'"),
    ] {
        assert!(!read_after(&bad, &base).corresponds(&expected), "{bad}");
    }
    let cleared = read_after(&blank.repeat(2), &partial);
    assert_eq!(cleared.collection(K), Some([0, 0].as_slice()));
    assert!(parse(&blank.repeat(2)).collection(K).is_none());
    let mut moved = partial.clone();
    assert!(moved.exchange(K, 0, 1));
    assert_eq!(moved.updates(&partial).unwrap(), [(K, 1, 0), (K, 0, 22)]);
}

#[test]
fn collector_partial_save_restores_only_known_prefixes_to_a_draft() {
    let base = parse(RAW);
    let mut draft = base.clone();
    draft.order.swap(0, 1);
    assert!(draft.exchange(K, 0, 1));
    let mut state = State {
        phase: Phase::Ready,
        draft,
        base,
        ..Default::default()
    };
    state.edit(Action::Review);
    let plan = state.reviewed_plan().unwrap();
    assert_eq!(
        plan.steps,
        [Step::Form, step(0, 11, 0), step(1, 22, 11), step(0, 0, 22)]
    );
    let mut actual = plan.form.clone();
    state.phase = Phase::Reconcile;
    state
        .confirmed
        .store(1, std::sync::atomic::Ordering::Release);
    assert!(state.restore_draft(&actual).is_none());
    plan.advance(&mut actual, plan.steps[1]).unwrap();
    let recovery = state.restore_draft(&actual).unwrap();
    assert_eq!(recovery.order, state.draft.order);
    assert_eq!(recovery.collection(K), state.base.collection(K));
    assert_eq!(
        Plan::build(&actual, &recovery).unwrap().steps,
        [step(0, 0, 11)]
    );
    assert!(state.phase == Phase::Reconcile);
    let mut foreign = actual.clone();
    assert!(foreign.assign(OTHER, 0, 77));
    assert!(state.restore_draft(&foreign).is_none());
    plan.advance(&mut actual, plan.steps[2]).unwrap();
    // Two new writes would be impossible since the last confirmed step.
    assert!(state.restore_draft(&actual).is_none());
    state
        .confirmed
        .store(2, std::sync::atomic::Ordering::Release);
    let recovery = state.restore_draft(&actual).unwrap();
    assert_eq!(
        Plan::build(&actual, &recovery).unwrap().steps,
        [step(1, 11, 22), step(0, 0, 11)]
    );
    assert!(state.restore_draft(&state.draft).is_none());
}

#[test]
fn recheck_preserves_confirmed_slot_recovery_until_the_whole_plan_matches() {
    let base = parse(RAW);
    let mut draft = base.clone();
    draft.order.swap(0, 1);
    assert!(draft.exchange(K, 0, 1));
    let mut s = State {
        phase: Phase::Ready,
        draft,
        base,
        ..Default::default()
    };
    s.edit(Action::Review);
    let plan = s.reviewed_plan().unwrap();
    let mut actual = plan.form.clone();
    plan.advance(&mut actual, plan.steps[1]).unwrap();
    s.confirmed.store(1, std::sync::atomic::Ordering::Release);
    let recovery = s.restore_draft(&actual).unwrap();
    s.phase = Phase::Loading;
    assert!(!s.finish_recheck(Ok((actual.clone(), Previews::new()))));
    assert!(s.phase == Phase::Reconcile && s.confirmed() == 1);
    assert!(s.restore_draft(&actual).unwrap() == recovery);
    assert_eq!(s.steps, plan.steps);
    for &step in &plan.steps[2..] {
        plan.advance(&mut actual, step).unwrap();
    }
    s.confirmed
        .store(plan.steps.len() - 1, std::sync::atomic::Ordering::Release);
    s.phase = Phase::Loading;
    assert!(s.finish_recheck(Ok((actual, Previews::new()))));
    assert!(s.phase == Phase::Ready && !s.dirty());
    assert!(s.steps.is_empty() && s.confirmed() == 0);
}

#[test]
fn collector_no_write_for_a_removed_showcase() {
    let base = parse(RAW);
    let mut draft = base.clone();
    assert!(draft.exchange(K, 0, 1));
    draft.order[1] = Key(0, 0);
    assert!(!draft.assign(K, 0, 0));
    assert!(!draft.exchange(K, 0, 1));
    let plan = Plan::build(&base, &draft).unwrap();
    assert_eq!(plan.steps, [Step::Form]);
    assert_eq!(plan.form.collection(K), base.collection(K));
}

#[gpui::test]
fn collector_move_and_clear_require_current_slot_and_personal_license(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
    app.update(cx, |app, cx| {
        app.rt = crate::runtime::Runtime::preview();
        app.demo = true;
        let _transport = app.rt.steam.test_update_catalog(57, 42);
        app.rt.steam.set_test_personal(57, 100);
        app.goto(crate::P::Showcase);
        app.begin_steam_editor(false, Tab::Exhibits, cx);
        let base = parse(&RAW.replace(":11", ":57").replace(":22", ":0"));
        app.rt.decorations.editor.exhibits = State {
            base: base.clone(),
            draft: base,
            phase: Phase::Ready,
            ..Default::default()
        };
        let click = |app: &mut Launcher, action: Action, cx: &mut Cx| {
            app.exhibit_action(app.rt.decorations.editor.exhibits.token, action, cx)
        };
        click(app, Action::Games(K, 0), cx);
        let stale = app.rt.decorations.editor.exhibits.token;
        click(app, Action::Games(K, 1), cx);
        app.exhibit_action(stale, Action::ClearSlot, cx);
        let picker = app.rt.decorations.editor.exhibits.games.as_ref().unwrap();
        assert!(picker.can_exchange(0) && !picker.can_clear());
        assert!(!picker.can_exchange(1) && !picker.can_exchange(2));
        click(app, Action::Exchange(0), cx);
        let state = &app.rt.decorations.editor.exhibits;
        assert_eq!(state.draft.collection(K), Some([0, 57].as_slice()));
        assert_eq!(state.game_selection(K, 1).unwrap().app, 57);
        click(app, Action::Review, cx);
        let state = &app.rt.decorations.editor.exhibits;
        assert!(state.phase == Phase::Review);
        assert_eq!(state.steps, [step(0, 57, 0), step(1, 0, 57)]);
        assert!(state.form_slots().is_empty());
        click(app, Action::Back, cx);
        click(app, Action::Reset, cx);
        click(app, Action::Games(K, 0), cx);
        app.rt.prefs.private.insert("steam:57".into());
        click(app, Action::ClearSlot, cx);
        assert!(!app.rt.decorations.editor.exhibits.dirty());
        app.rt.prefs.private.clear();
        click(app, Action::Games(K, 0), cx);
        click(app, Action::ClearSlot, cx);
        click(app, Action::Review, cx);
        let state = &app.rt.decorations.editor.exhibits;
        assert_eq!(state.steps, [step(0, 57, 0)]);
        assert_eq!(state.collection_title(K, 57), Some("Test"));
        assert_eq!(state.draft.collection(K), Some([0, 0].as_slice()));
        app.rt.steam.licenses_changing = true;
        click(app, Action::Submit, cx);
        let state = &app.rt.decorations.editor.exhibits;
        assert!(state.phase == Phase::Ready && state.note.is_some() && state.dirty());
    });
}

#[gpui::test]
fn collector_picker_is_bound_to_the_clicked_slot_and_license(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
    app.update(cx, |app, cx| {
        app.rt = crate::runtime::Runtime::preview();
        app.demo = true;
        let _transport = app.rt.steam.test_update_catalog(57, 42);
        app.rt.steam.set_test_personal(57, 100);
        app.goto(crate::P::Showcase);
        app.begin_steam_editor(false, Tab::Exhibits, cx);
        let base = parse(RAW);
        app.rt.decorations.editor.exhibits = State {
            base: base.clone(),
            draft: base,
            phase: Phase::Ready,
            ..Default::default()
        };
        let click = |app: &mut Launcher, action: Action, cx: &mut Cx| {
            app.exhibit_action(app.rt.decorations.editor.exhibits.token, action, cx)
        };
        click(app, Action::Games(K, 0), cx);
        let stale = app.rt.decorations.editor.exhibits.token;
        click(app, Action::Games(K, 1), cx);
        app.exhibit_action(stale, Action::ChooseGame(57), cx);
        assert!(!app.rt.decorations.editor.exhibits.dirty());
        click(app, Action::ChooseGame(57), cx);
        assert_eq!(
            app.rt.decorations.editor.exhibits.draft.collection(K),
            Some([11, 57].as_slice())
        );
        assert_eq!(app.exhibit_games(K, 0).pages(), 0);
        click(app, Action::Review, cx);
        assert!(app.rt.decorations.editor.exhibits.phase == Phase::Review);
        app.rt.steam.licenses_changing = true;
        click(app, Action::Submit, cx);
        let s = &app.rt.decorations.editor.exhibits;
        assert!(s.phase == Phase::Ready && s.note.is_some() && s.dirty());
        click(app, Action::Reset, cx);
        assert_eq!(
            app.rt.decorations.editor.exhibits.draft.collection(K),
            Some([11, 22].as_slice())
        );
    });
}
