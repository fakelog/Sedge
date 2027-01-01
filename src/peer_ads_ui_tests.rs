//! Real GPUI Kit list/keyboard/dialog paint against an isolated synthetic
//! command channel. No account, real ad, native click report or web navigation.
use super::{Desktop, PaintedTree, active, chat};
use gpui_kit::{
    Entity, ScrollDelta, TestAppContext, VisualTestContext, component::IndexPath, point, px, size,
    test::TestWindowExt as _,
};
use std::time::{Duration, Instant};
use telegram_core::{
    AuthStage, Command, Event,
    sponsored_peers::{Command as C, Event as E, OpenKey, Peer, QueryLease, Target},
};
pub(super) const QUERY: &str = "studio search";
pub(super) const ROW: &str = "sponsored-peer-1-11";
fn frame(cx: &mut TestAppContext, visual: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_millis(40));
    visual.update(|w, cx| {
        w.simulate_next_frame(cx);
        w.render_frame(cx);
    });
    cx.run_until_parked();
}
pub(super) fn peer() -> Peer {
    Peer {
        target: Target {
            generation: 1,
            unique_id: 11,
            chat_id: 77,
        },
        title: "Illustration studio".into(),
        sponsor_info: "Fixture advertiser".into(),
        additional_info: "Sponsored public chat".into(),
        expires_at: Instant::now() + Duration::from_secs(300),
    }
}
pub(super) fn result(peer: Peer) -> Event {
    Event::SponsoredPeers(E::Results {
        generation: peer.target.generation,
        query: QUERY.into(),
        result: Ok(vec![peer]),
    })
}
pub(super) fn ordinary(count: usize) -> Event {
    let chats = (0..count)
        .map(|i| {
            let mut c = chat(100 + i as i64, false);
            c.title = format!("Ordinary result {}", i + 1);
            c
        })
        .collect();
    Event::ChatSearch {
        generation: 1,
        query: QUERY.into(),
        chats,
    }
}
fn setup(
    cx: &mut TestAppContext,
) -> (
    Entity<Desktop>,
    VisualTestContext,
    async_channel::Receiver<Command>,
    QueryLease,
) {
    let (app, mut visual, rx) = active(cx);
    visual.simulate_input("Retained search draft");
    visual.simulate_resize(size(px(1000.), px(720.)));
    visual.update(|w, cx| {
        w.activate_window();
        w.render_frame(cx);
        w.click("find-chats", cx);
    });
    cx.run_until_parked();
    visual.simulate_input(QUERY);
    assert!(rx.try_recv().is_err(), "no sponsored prefetch on typing");
    visual.simulate_keystrokes("enter");
    let Ok(Command::SearchPublicPeers {
        generation: 1,
        query,
        lease,
    }) = rx.try_recv()
    else {
        panic!("explicit public search intent")
    };
    assert_eq!(query, QUERY);
    assert!(rx.try_recv().is_err());
    (app, visual, rx, lease)
}
fn results(app: &Entity<Desktop>, visual: &mut VisualTestContext, count: usize, p: Peer) {
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(ordinary(count), w, cx);
            v.receive(result(p), w, cx);
        });
        w.render_frame(cx);
    });
}
fn commands(rx: &async_channel::Receiver<Command>) -> Vec<Command> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}
fn affirm_view(rx: &async_channel::Receiver<Command>) {
    let c = commands(rx);
    assert_eq!(
        c.len(),
        1,
        "only actual full painted sponsorship may report"
    );
    assert!(matches!(&c[0],Command::SponsoredPeers(C::View{target,..})if *target==peer().target));
}
#[gpui_kit::test]
fn sponsored_peer_actual_visible_paint_label_keyboard_review_and_exact_native_open(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx, lease) = setup(cx);
    visual.simulate_accessibility_activation();
    results(&app, &mut visual, 1, peer());
    frame(cx, &mut visual);
    affirm_view(&rx);
    visual.update(|w,cx|{
        assert!(w.find(ROW).visible());
        let tree=PaintedTree::capture(w,cx);
        assert!(!tree.lacks_text("Sponsored chat: Illustration studio. Fixture advertiser Sponsored public chat. Review and open chat"));
        assert!(!tree.lacks_text("Ordinary result 1"));
        app.update(cx,|v,cx|v.search_results.update(cx,|s,cx|{s.set_selected_index(Some(IndexPath::new(1)),w,cx);s.focus(w,cx);}));
    });
    visual.simulate_keystrokes("enter");
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("confirm-sponsored-peer").visible());
        let tree = PaintedTree::capture(w, cx);
        assert!(!tree.lacks_text("Open sponsored chat?"));
    });
    assert!(rx.try_recv().is_err(), "row activation only reviews");
    visual.update(|w, cx| w.click("confirm-sponsored-peer", cx));
    let Ok(Command::SponsoredPeers(C::Open { key, title, .. })) = rx.try_recv() else {
        panic!("explicit exact sponsored peer confirmation")
    };
    assert_eq!(key.target, peer().target);
    assert_eq!(title, "Illustration studio");
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(
                Event::SponsoredPeers(E::OpenReady {
                    key: OpenKey {
                        serial: key.serial + 1,
                        ..key
                    },
                }),
                w,
                cx,
            )
        });
        w.render_frame(cx);
        assert!(w.find("confirm-sponsored-peer").visible());
    });
    assert!(rx.try_recv().is_err());
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::SponsoredPeers(E::OpenReady { key }), w, cx)
        })
    });
    assert!(matches!(rx.try_recv(), Ok(Command::OpenChat(77))));
    assert!(matches!(rx.try_recv(), Ok(Command::ClearSearch)));
    assert!(rx.try_recv().is_err());
    assert!(!lease.current(1));
    visual.update(|_, cx| {
        let v = app.read(cx);
        assert_eq!(v.conversation.chat_id, Some(77));
        assert_eq!(v.conversation.draft(11), "Retained search draft");
    });
}
#[gpui_kit::test]
fn sponsored_peers_do_not_count_clipped_or_unpainted_rows_and_hide_on_window_inactive(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx, lease) = setup(cx);
    results(&app, &mut visual, 26, peer());
    frame(cx, &mut visual);
    assert!(
        commands(&rx).is_empty(),
        "a virtual row outside the viewport is not viewed"
    );
    // Move the actual list to a position where only the start of the
    // sponsored row enters the viewport. The ordinary measured row height
    // is also the sponsored row's uniform native height.
    visual.update(|w, cx| {
        let height = w.find(("result", 100u64)).bounds().size.height;
        let handle = app
            .read(cx)
            .search_results
            .read(cx)
            .scroll_handle()
            .base_handle();
        let viewport = handle.bounds();
        let distance = height * 26.5 - viewport.size.height;
        assert!(distance > px(0.));
        w.scroll(
            "search-result-list",
            ScrollDelta::Pixels(point(px(0.), -distance)),
            cx,
        );
        w.render_frame(cx);
    });
    frame(cx, &mut visual);
    visual.update(|w, cx| {
        let viewport = app
            .read(cx)
            .search_results
            .read(cx)
            .scroll_handle()
            .base_handle()
            .bounds();
        let row = w.find(ROW).bounds();
        assert!(
            row.top() < viewport.bottom() && row.bottom() > viewport.bottom(),
            "a partially painted sponsored row must actually intersect the lower clip"
        );
    });
    assert!(
        commands(&rx).is_empty(),
        "clipped sponsored content never reports a view"
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.search_results.update(cx, |s, cx| {
                s.set_selected_index(Some(IndexPath::new(26)), w, cx);
                s.focus(w, cx);
                s.scroll_handle().scroll_to_bottom();
                cx.notify();
            })
        });
        w.render_frame(cx);
    });
    frame(cx, &mut visual);
    affirm_view(&rx);
    visual.deactivate_window();
    frame(cx, &mut visual);
    assert!(!lease.current(1));
    visual.update(|w, cx| {
        assert!(w.try_find(ROW).is_none());
        assert_eq!(app.read(cx).conversation.draft(11), "Retained search draft");
    });
    assert!(commands(&rx).is_empty());
}
#[gpui_kit::test]
fn sponsored_peer_cancelled_open_and_late_events_cannot_restore_hidden_search(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx, lease) = setup(cx);
    results(&app, &mut visual, 1, peer());
    frame(cx, &mut visual);
    affirm_view(&rx);
    visual.update(|w, cx| w.click(ROW, cx));
    frame(cx, &mut visual);
    visual.update(|w, cx| w.click("confirm-sponsored-peer", cx));
    let Ok(Command::SponsoredPeers(C::Open { key, .. })) = rx.try_recv() else {
        panic!("explicit review")
    };
    visual.simulate_keystrokes("escape");
    frame(cx, &mut visual);
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(Event::SponsoredPeers(E::OpenReady { key }), w, cx);
            v.show_settings(w, cx);
        });
        w.render_frame(cx);
    });
    assert!(!lease.current(1));
    assert!(
        !commands(&rx)
            .iter()
            .any(|c| matches!(c, Command::OpenChat(_) | Command::SponsoredPeers(_)))
    );
    visual.update(|w, cx| {
        app.update(cx, |v, cx| {
            v.receive(result(peer()), w, cx);
            v.receive(Event::SponsoredPeers(E::OpenReady { key }), w, cx);
            v.receive(Event::Auth(AuthStage::Closed), w, cx);
        });
        w.render_frame(cx);
        assert!(w.try_find(ROW).is_none());
        assert!(w.try_find("confirm-sponsored-peer").is_none());
    });
    assert!(
        !commands(&rx)
            .iter()
            .any(|c| matches!(c, Command::OpenChat(_) | Command::SponsoredPeers(_)))
    );
}

#[gpui_kit::test]
fn sponsored_peer_compact_review_keeps_full_native_metadata_without_opening_chat(
    cx: &mut TestAppContext,
) {
    let (app, mut visual, rx, lease) = setup(cx);
    visual.simulate_accessibility_activation();
    visual.simulate_resize(size(px(460.), px(620.)));
    let mut ad = peer();
    ad.title = "Synthetic public peer with a longer native title".into();
    ad.sponsor_info = "Synthetic full advertiser disclosure. ".repeat(24);
    ad.additional_info = "Synthetic supplementary sponsorship disclosure. ".repeat(24);
    results(&app, &mut visual, 1, ad.clone());
    frame(cx, &mut visual);
    affirm_view(&rx);
    visual.update(|w, cx| {
        assert!(w.find(ROW).visible());
        let ordinary = w.find(("result", 100u64)).bounds().size.height;
        assert_eq!(w.find(ROW).bounds().size.height, ordinary);
        w.click(ROW, cx);
    });
    frame(cx, &mut visual);
    visual.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("sponsored-peer-review-details").visible());
        assert!(w.find("confirm-sponsored-peer").visible());
        assert!(w.find("cancel-sponsored-peer").visible());
        let tree = PaintedTree::capture(w, cx);
        assert_eq!(tree.label_values(&ad.title), 1);
        assert_eq!(tree.label_values(&ad.sponsor_info), 1);
        assert_eq!(tree.label_values(&ad.additional_info), 1);
        w.scroll(
            "sponsored-peer-review-details",
            ScrollDelta::Pixels(point(px(0.), px(-2800.))),
            cx,
        );
        w.render_frame(cx);
        assert!(w.find("confirm-sponsored-peer").visible());
        assert!(w.find("cancel-sponsored-peer").visible());
    });
    assert!(
        commands(&rx).is_empty(),
        "review and scrolling do not open any chat or website"
    );
    visual.simulate_keystrokes("escape");
    frame(cx, &mut visual);
    assert!(lease.current(1));
    assert!(commands(&rx).is_empty());
}
