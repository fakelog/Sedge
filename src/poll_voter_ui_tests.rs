//! Real native controls, in-process synthetic native events only.
use super::{PaintedTree, active, poll_fixture};
use gpui_kit::{TestAppContext, test::TestWindowExt as _};
use telegram_core::{
    Command, Event,
    poll_voters::{Command as C, Event as E, Page},
};
const MID: i64 = 5 << 20;
#[gpui_kit::test]
fn voter_results_are_explicit_answer_scoped_paged_and_closed_on_scope_change(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx) = active(cx);
    visual.update(|w, _| w.activate_window());
    cx.run_until_parked();
    visual.simulate_accessibility_activation();
    let mut m = poll_fixture(false, 41);
    m.id = MID;
    let p = m.poll.as_mut().unwrap();
    p.is_anonymous = false;
    p.can_see_results = true;
    p.can_get_voters = true;
    p.options[0].voter_count = Some(25);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| v.receive(Event::Message(m.clone()), w, cx));
        w.render_frame(cx);
        w.click(("poll-voters", MID as u64), cx);
        w.render_frame(cx);
        assert!(w.find("poll-voter-option-morning").visible());
        assert!(rx.try_recv().is_err());
        w.click("poll-voter-option-morning", cx);
        w.render_frame(cx);
    });
    let Ok(Command::PollVoters(C::Open {
        target,
        option,
        generation,
        permit,
    })) = rx.try_recv()
    else {
        panic!("explicit option")
    };
    assert_eq!(target.message, MID);
    assert_eq!(option, "morning");
    assert!(permit.active());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::PollVoters(E::Page {
                    target: target.clone(),
                    option: option.clone(),
                    generation,
                    result: Ok(Page {
                        offset: 0,
                        approximate_count: 25,
                        names: vec![Some("Synthetic voter".into()), None],
                        next: Some(2),
                        bounded: false,
                    }),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(PaintedTree::capture(w, cx).label_values("Synthetic voter") > 0);
        assert!(w.find("voters-next").visible());
        w.click("voters-next", cx);
        w.render_frame(cx);
        assert!(PaintedTree::capture(w, cx).lacks_text("Synthetic voter"));
        // A duplicate older page in the same dialog does not own this offset.
        app.update(cx, |v, cx| {
            v.receive(
                Event::PollVoters(E::Page {
                    target: target.clone(),
                    option: option.clone(),
                    generation,
                    result: Ok(Page {
                        offset: 0,
                        approximate_count: 25,
                        names: vec![Some("Stale page".into())],
                        next: Some(1),
                        bounded: false,
                    }),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(PaintedTree::capture(w, cx).lacks_text("Stale page"));
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::PollVoters(C::Next{generation:g,offset:2,..})) if g==generation)
    );
    visual.update(|w, cx| {
        m.poll.as_mut().unwrap().is_anonymous = true;
        m.poll.as_mut().unwrap().can_get_voters = false;
        app.update(cx, |v, cx| v.receive(Event::Message(m), w, cx));
        w.render_frame(cx);
        assert!(w.try_find(("poll-voters", MID as u64)).is_none());
        assert!(!permit.active());
        app.update(cx, |v, cx| {
            v.receive(
                Event::PollVoters(E::Page {
                    target,
                    option,
                    generation,
                    result: Ok(Page {
                        offset: 2,
                        approximate_count: 25,
                        names: vec![Some("Late hidden voter".into())],
                        next: None,
                        bounded: false,
                    }),
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(PaintedTree::capture(w, cx).lacks_text("Late hidden voter"));
    });
    assert!(
        matches!(rx.try_recv(),Ok(Command::PollVoters(C::Close{generation:g})) if g==generation)
    );
    assert!(rx.try_recv().is_err());
}
