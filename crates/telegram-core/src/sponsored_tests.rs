//! Synthetic TDLib JSON only. Select production transport requests locally;
//! no authenticated session, ad impression, click or browser request occurs.
use super::*;
use crate::sponsored::{self as ad, Command as C, Content, Event as E, Feed, Permit, Target};

const CHANNEL: i64 = -1000000010055;
const OTHER: i64 = -1000000010056;
const GROUP: i64 = 10055;
fn id(n: i64) -> i64 {
    ((i32::MAX as i64) << 20) + 2 + 8 * n
}
fn post(n: i64) -> i64 {
    n << 20
}
fn chat(id: i64, channel: bool) -> Value {
    json!({"@type":"chat","id":id,"title":"Synthetic channel",
        "type":{"@type":"chatTypeSupergroup","supergroup_id":GROUP,"is_channel":channel},
        "block_list":null,"has_protected_content":false,"permissions":{"@type":"chatPermissions","can_send_basic_messages":false}})
}
fn ad_row(n: i64, recommended: bool) -> Value {
    json!({"@type":"sponsoredMessage","message_id":id(n),"is_recommended":recommended,"can_be_reported":true,
        "content":{"@type":"messageText","text":{"@type":"formattedText","text":"Synthetic advertised text","entities":[]}},
        "sponsor":{"@type":"advertisementSponsor","url":"https://example.invalid/review","info":"Synthetic sponsor disclosure"},
        "title":"Synthetic sponsor title","button_text":"Visit","accent_color_id":0,"background_custom_emoji_id":"0","additional_info":"Synthetic additional disclosure"})
}
fn feed(spacing: i64, rows: Vec<Value>) -> Value {
    json!({"@type":"sponsoredMessages","messages_between":spacing,"messages":rows})
}
fn actual(s: &mut State, method: &str) -> Value {
    loop {
        let q = s.next_native_request().expect(method);
        if q["@type"] == method {
            return q;
        }
    }
}
fn method_count(s: &State, method: &str) -> usize {
    s.requests.iter().filter(|r| r["@type"] == method).count()
}
fn scope_event(s: &State, chat: i64) -> Option<u64> {
    s.events.iter().rev().find_map(|e| match e {
        Event::Sponsored(E::Scope {
            chat_id,
            view_generation,
        }) if *chat_id == chat => Some(*view_generation),
        _ => None,
    })
}
fn sponsor_identity(s: &mut State) {
    if s.access.known_own_user().is_none() {
        s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"55"}}));
    }
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
}
fn open(s: &mut State, chat_id: i64, is_channel: bool, count: i64) -> u64 {
    sponsor_identity(s);
    s.consume(json!({"@type":"updateNewChat","chat":chat(chat_id,is_channel)}));
    s.command(Command::OpenChat(chat_id));
    let request = actual(s, "openChat");
    wire_reply(s, &request, json!({"@type":"ok"}));
    let hist = actual(s, "getChatHistory");
    let rows: Vec<_> = (1..=count)
        .rev()
        .map(|i| {
            let mut m = raw(chat_id, post(i), "Synthetic ordinary post");
            m["date"] = json!(1000 + i);
            m["is_channel_post"] = json!(is_channel);
            m
        })
        .collect();
    wire_reply(s, &hist, json!({"@type":"messages","messages":rows}));
    s.view.generation
}
fn bind_command(s: &mut State, chat_id: i64, g: u64, ui: u64) -> ad::BindingPermit {
    let permit = ad::BindingPermit::new(chat_id, g, ui);
    s.command(Command::Sponsored(C::Bind {
        chat_id,
        view_generation: g,
        ui_generation: ui,
        permit: permit.clone(),
    }));
    permit
}
fn unbind(s: &mut State, chat_id: i64, g: u64, ui: u64) {
    s.command(Command::Sponsored(C::Unbind {
        chat_id,
        view_generation: g,
        ui_generation: ui,
    }));
}
fn list_result(s: &State, ui: u64) -> Option<&Result<Feed, String>> {
    s.events.iter().rev().find_map(|e| match e {
        Event::Sponsored(E::Feed {
            ui_generation,
            feed,
            ..
        }) if *ui_generation == ui => Some(feed),
        _ => None,
    })
}
fn bind(s: &mut State, g: u64, ui: u64, raw: Value) -> Feed {
    bind_command(s, CHANNEL, g, ui);
    let q = actual(s, "getChatSponsoredMessages");
    assert_eq!(q["chat_id"], CHANNEL);
    wire_reply(s, &q, raw);
    list_result(s, ui).unwrap().as_ref().ok().unwrap().clone()
}
fn setup() -> (State, u64, Feed) {
    let mut s = ready();
    let g = open(&mut s, CHANNEL, true, 5);
    assert_eq!(scope_event(&s, CHANNEL), Some(g));
    assert_eq!(method_count(&s, "getChatSponsoredMessages"), 0);
    let f = bind(
        &mut s,
        g,
        1,
        feed(
            2,
            vec![
                ad_row(1, false),
                ad_row(2, true),
                ad_row(3, false),
                ad_row(4, false),
            ],
        ),
    );
    (s, g, f)
}
fn view(s: &mut State, t: Target, serial: u64) -> Permit {
    let p = Permit::new(t, serial);
    s.command(Command::Sponsored(C::View {
        target: t,
        permit: p.clone(),
    }));
    p
}
fn disposition(s: &State, t: Target, serial: u64) -> Option<bool> {
    s.events.iter().rev().find_map(|e| match e {
        Event::Sponsored(E::ViewDisposition {
            target,
            serial: g,
            dispatched,
        }) if *target == t && *g == serial => Some(*dispatched),
        _ => None,
    })
}
fn link(s: &State, t: Target, serial: u64) -> Option<&Result<String, String>> {
    s.events.iter().rev().find_map(|e| match e {
        Event::Sponsored(E::LinkDisposition {
            target,
            serial: g,
            result,
        }) if *target == t && *g == serial => Some(result),
        _ => None,
    })
}
fn click(s: &mut State, t: Target, serial: u64, url: &str) -> ad::ClickPermit {
    let permit = ad::ClickPermit::new(t, serial);
    s.command(Command::Sponsored(C::Click {
        target: t,
        serial,
        url: url.into(),
        permit: permit.clone(),
    }));
    permit
}
fn no_ad_requests(s: &mut State) {
    while let Some(q) = s.next_native_request() {
        assert!(
            !matches!(
                kind(&q),
                "viewMessages" | "clickChatSponsoredMessage" | "getChatSponsoredMessages"
            ),
            "unexpected sponsored method"
        );
    }
}
#[test]
fn actual_open_only_advertises_capability_visible_exact_bind_fetches_without_history_mutation() {
    let mut s = ready();
    let g = open(&mut s, OTHER, false, 3);
    assert!(scope_event(&s, OTHER).is_none());
    bind_command(&mut s, OTHER, g, 1);
    no_ad_requests(&mut s);
    let g = open(&mut s, CHANNEL, true, 5);
    assert_eq!(scope_event(&s, CHANNEL), Some(g));
    no_ad_requests(&mut s);
    // Old UI/actor generation cannot fetch, even on the same chat.
    bind_command(&mut s, CHANNEL, g - 1, 2);
    no_ad_requests(&mut s);
    let f = bind(
        &mut s,
        g,
        3,
        feed(
            2,
            vec![
                ad_row(1, false),
                ad_row(2, true),
                ad_row(3, false),
                ad_row(4, false),
            ],
        ),
    );
    assert_eq!(ad::placements(5, &f), vec![(4, 0), (2, 1), (0, 2)]);
    assert_eq!(ad::placements(2, &f), vec![(1, 0)]);
    assert!(f.rows[1].recommended);
    assert_eq!(f.rows[0].target.ui_generation, 3);
    assert_eq!(
        f.rows[0].text().unwrap().sponsor_info,
        "Synthetic sponsor disclosure"
    );
    assert_eq!(s.view.rows.len(), 5);
    assert!(s.view.rows.keys().all(|i| !ad::is_sponsored_id(*i)));
    assert!(s.message(&raw(CHANNEL, id(1), "not ordinary")).is_none());
    // A malformed ordinary update cannot introduce a sponsored ID either.
    s.consume(json!({"@type":"updateNewMessage","message":raw(CHANNEL,id(1),"not ordinary")}));
    assert_eq!(s.view.rows.len(), 5);
    assert_eq!(method_count(&s, "viewMessages"), 0);
}

#[test]
fn text_only_projection_preserves_recommended_order_and_does_not_show_unqualified_media() {
    let mut s = ready();
    let g = open(&mut s, CHANNEL, true, 4);
    let mut photo = ad_row(1, false);
    photo["content"] = json!({"@type":"messagePhoto","photo":{}});
    let mut avatar = ad_row(2, true);
    avatar["sponsor"]["photo"] = json!({"@type":"photo"});
    let mut spoiler = ad_row(3, false);
    spoiler["content"]["text"]["entities"] = json!([{"@type":"textEntity","offset":0,"length":9,"type":{"@type":"textEntityTypeSpoiler"}}]);
    let f = bind(
        &mut s,
        g,
        1,
        feed(1, vec![photo, avatar, spoiler, ad_row(4, true)]),
    );
    assert!(
        f.rows[..3]
            .iter()
            .all(|r| matches!(r.content, Content::Unsupported))
    );
    assert!(f.rows[1].recommended);
    assert!(f.rows[3].text().is_some());
    for (i, r) in f.rows[..3].iter().enumerate() {
        view(&mut s, r.target, i as u64 + 1);
        assert_eq!(disposition(&s, r.target, i as u64 + 1), Some(false));
        click(
            &mut s,
            r.target,
            i as u64 + 1,
            "https://example.invalid/review",
        );
        assert!(link(&s, r.target, i as u64 + 1).is_some_and(Result::is_err));
    }
    no_ad_requests(&mut s);
}

#[test]
fn empty_native_list_is_empty_and_invalid_duplicate_or_mixed_ordinary_ids_fail_closed() {
    let mut s = ready();
    let g = open(&mut s, CHANNEL, true, 5);
    let f = bind(&mut s, g, 1, feed(0, vec![]));
    assert!(f.rows.is_empty());
    for n in 2..=5 {
        unbind(&mut s, CHANNEL, g, n - 1);
        bind_command(&mut s, CHANNEL, g, n);
        let q = actual(&mut s, "getChatSponsoredMessages");
        let mut ordinary = ad_row(2, false);
        ordinary["message_id"] = json!(post(10));
        let raw = match n {
            2 => feed(1, vec![ad_row(1, false), ad_row(1, true)]),
            3 => feed(1, vec![ordinary]),
            4 => feed(-1, vec![ad_row(1, false)]),
            _ => json!({"@type":"error","message":"fixture error"}),
        };
        wire_reply(&mut s, &q, raw);
        assert!(list_result(&s, n).is_some_and(Result::is_err));
    }
    no_ad_requests(&mut s);
}
#[test]
fn view_needs_exact_placed_target_fresh_revocable_permit_and_physical_dispatch_only() {
    let (mut s, _, f) = setup();
    let t = f.rows[0].target;
    let absent = f.rows[3].target; // spacing leaves no slot in 5 loaded posts
    view(&mut s, absent, 1);
    assert_eq!(disposition(&s, absent, 1), Some(false));
    let p = view(&mut s, t, 2);
    p.revoke();
    no_ad_requests(&mut s);
    assert_eq!(disposition(&s, t, 2), Some(false));
    let wrong = Target {
        ui_generation: 99,
        ..t
    };
    view(&mut s, wrong, 3);
    assert_eq!(disposition(&s, wrong, 3), Some(false));
    view(&mut s, t, 4);
    assert_eq!(disposition(&s, t, 4), None);
    let q = actual(&mut s, "viewMessages");
    assert_eq!(q["chat_id"], CHANNEL);
    assert_eq!(q["message_ids"], json!([t.message_id]));
    assert_eq!(q["source"], json!({"@type":"messageSourceChatHistory"}));
    assert_eq!(q["force_read"], false);
    assert_eq!(disposition(&s, t, 4), Some(true));
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    assert_eq!(s.view.rows.len(), 5);
    view(&mut s, t, 5);
    assert_eq!(disposition(&s, t, 5), Some(false));
    no_ad_requests(&mut s);
}

#[test]
fn zero_spacing_uses_only_newest_native_ad_and_empty_settled_channel_has_single_slot() {
    let mut s = ready();
    let g = open(&mut s, CHANNEL, true, 0);
    let f = bind(
        &mut s,
        g,
        1,
        feed(0, vec![ad_row(1, false), ad_row(2, true)]),
    );
    let invalid = f.rows[1].target;
    view(&mut s, invalid, 1);
    assert_eq!(disposition(&s, invalid, 1), Some(false));
    let valid = f.rows[0].target;
    view(&mut s, valid, 2);
    let q = actual(&mut s, "viewMessages");
    assert_eq!(q["message_ids"], json!([id(1)]));
    assert_eq!(disposition(&s, valid, 2), Some(true));
    assert!(s.view.rows.is_empty());
}

#[test]
fn physical_recheck_refuses_mixed_ordinary_ids_forged_owner_and_hidden_scope() {
    for scenario in [
        "force",
        "source",
        "mixed",
        "ordinary",
        "hidden",
        "connection",
        "identity",
        "unbind",
        "switch",
        "wrong_method",
        "fake_reply",
    ] {
        let (mut s, g, f) = setup();
        let t = f.rows[0].target;
        view(&mut s, t, 1);
        let q = s
            .requests
            .iter_mut()
            .find(|r| r["@type"] == "viewMessages")
            .unwrap();
        let mut fake = None;
        match scenario {
            "force" => q["force_read"] = json!(true),
            "source" => q["source"] = json!({"@type":"messageSourceOther"}),
            "mixed" => q["message_ids"] = json!([t.message_id, post(2)]),
            "ordinary" => q["message_ids"] = json!([post(2)]),
            "wrong_method" => q["@type"] = json!("clickChatSponsoredMessage"),
            "fake_reply" => fake = Some(q.clone()),
            _ => {}
        }
        if let Some(q) = fake {
            wire_reply(&mut s, &q, json!({"@type":"ok"}));
        }
        match scenario {
            "hidden" => s.command(Command::Settings(
                crate::settings::SettingsCommand::Browse { generation: 1 },
            )),
            "connection"=>s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateConnecting"}})),
            "identity"=>s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"56"}})),
            "unbind" => unbind(&mut s, CHANNEL, g, 1),
            "switch" => s.command(Command::OpenChat(OTHER)),
            _ => {}
        }
        no_ad_requests(&mut s);
        assert_eq!(disposition(&s, t, 1), Some(false), "{scenario}");
    }
    let (mut s, _, f) = setup();
    s.request(
        Request::Close,
        json!({"@type":"viewMessages","chat_id":CHANNEL,
        "message_ids":[post(1),f.rows[0].target.message_id],
        "source":{"@type":"messageSourceChatHistory"},"force_read":true}),
    );
    no_ad_requests(&mut s);
}
#[test]
fn native_fetch_is_not_a_view_and_early_or_hidden_binding_never_releases_stale_feed() {
    let mut s = ready();
    let g = open(&mut s, CHANNEL, true, 3);
    bind_command(&mut s, CHANNEL, g, 1);
    let never = dispatch(&mut s, "getChatSponsoredMessages");
    wire_reply(&mut s, &never, feed(0, vec![ad_row(1, false)]));
    assert!(list_result(&s, 1).is_some_and(Result::is_err));
    unbind(&mut s, CHANNEL, g, 1);
    let permit = bind_command(&mut s, CHANNEL, g, 2);
    permit.revoke(); // even before the actor receives Unbind
    no_ad_requests(&mut s);
    assert!(list_result(&s, 2).is_some_and(Result::is_err));
    unbind(&mut s, CHANNEL, g, 2);
    bind_command(&mut s, CHANNEL, g, 3);
    let q = actual(&mut s, "getChatSponsoredMessages");
    unbind(&mut s, CHANNEL, g, 3);
    bind_command(&mut s, CHANNEL, g, 4);
    let new = actual(&mut s, "getChatSponsoredMessages");
    wire_reply(&mut s, &q, feed(0, vec![ad_row(1, false)]));
    assert!(list_result(&s, 3).is_none());
    assert!(list_result(&s, 4).is_none());
    wire_reply(&mut s, &new, feed(0, vec![ad_row(1, false)]));
    let f = list_result(&s, 4).unwrap().as_ref().ok().unwrap();
    assert_eq!(f.rows[0].target.ui_generation, 4);
    assert_eq!(method_count(&s, "viewMessages"), 0);
    assert_eq!(method_count(&s, "clickChatSponsoredMessage"), 0);
}
#[test]
fn exact_reviewed_https_button_click_releases_only_after_physical_native_selection() {
    let (mut s, g, f) = setup();
    let t = f.rows[0].target;
    click(&mut s, t, 1, "https://other.invalid/");
    assert!(link(&s, t, 1).is_some_and(Result::is_err));
    assert_eq!(method_count(&s, "clickChatSponsoredMessage"), 0);
    click(&mut s, t, 2, "https://example.invalid/review");
    assert!(link(&s, t, 2).is_none());
    let q = actual(&mut s, "clickChatSponsoredMessage");
    assert_eq!(q["chat_id"], CHANNEL);
    assert_eq!(q["message_id"], t.message_id);
    assert_eq!(q["is_media_click"], false);
    assert_eq!(q["from_fullscreen"], false);
    assert_eq!(
        link(&s, t, 2).unwrap().as_ref().ok().map(String::as_str),
        Some("https://example.invalid/review")
    );
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    // A deliberate repeat is allowed to open, without fabricating another
    // native click. Cache lifetime and viewed IDs survive exact rebinding.
    view(&mut s, t, 2);
    let q = actual(&mut s, "viewMessages");
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    let expiry = f.rows[0].expires_at;
    unbind(&mut s, CHANNEL, g, 1);
    let next = bind(&mut s, g, 2, feed(0, vec![ad_row(1, false)]));
    assert_eq!(next.rows[0].expires_at, expiry);
    let t = next.rows[0].target;
    view(&mut s, t, 3);
    assert_eq!(disposition(&s, t, 3), Some(false));
    click(&mut s, t, 3, "https://example.invalid/review");
    assert!(link(&s, t, 3).is_some_and(Result::is_ok));
    no_ad_requests(&mut s);
}
#[test]
fn button_unsafe_urls_and_stale_or_tampered_click_never_release_a_link() {
    let mut s = ready();
    let g = open(&mut s, CHANNEL, true, 7);
    let urls = [
        "file:///tmp/fixture",
        "http://example.invalid",
        "https://user:secret@example.invalid/",
        "https://127.0.0.1/",
        "https://t.me/example",
        "https://example.invalid\\@evil.invalid/",
        "https://host.local/",
    ];
    let rows = urls
        .into_iter()
        .enumerate()
        .map(|(i, url)| {
            let mut r = ad_row(i as i64 + 1, false);
            r["sponsor"]["url"] = json!(url);
            r
        })
        .collect();
    let f = bind(&mut s, g, 1, feed(1, rows));
    for (i, r) in f.rows.iter().enumerate() {
        assert!(r.text().is_some_and(|t| t.url.is_none()));
        click(&mut s, r.target, i as u64 + 1, urls[i]);
        assert!(link(&s, r.target, i as u64 + 1).is_some_and(Result::is_err));
    }
    no_ad_requests(&mut s);
    for scenario in ["tamper", "unbind", "fake_ack", "revoke"] {
        let (mut s, g, f) = setup();
        let t = f.rows[0].target;
        let permit = click(&mut s, t, 1, "https://example.invalid/review");
        match scenario {
            "tamper" => {
                s.requests
                    .iter_mut()
                    .find(|r| r["@type"] == "clickChatSponsoredMessage")
                    .unwrap()["is_media_click"] = json!(true)
            }
            "unbind" => unbind(&mut s, CHANNEL, g, 1),
            "revoke" => permit.revoke(),
            _ => {
                let q = s
                    .requests
                    .iter()
                    .find(|r| r["@type"] == "clickChatSponsoredMessage")
                    .unwrap()
                    .clone();
                wire_reply(&mut s, &q, json!({"@type":"ok"}));
            }
        }
        no_ad_requests(&mut s);
        assert!(link(&s, t, 1).is_some_and(Result::is_err), "{scenario}");
    }
}

#[test]
fn initial_latest_history_must_be_proven_even_when_a_live_post_arrived_first() {
    for bad in [
        json!({"@type":"error","message":"synthetic history failure"}),
        json!({"@type":"messages","messages":null}),
        json!({"@type":"messages","messages":[raw(CHANNEL,id(1),"not history")]}),
    ] {
        let mut s = ready();
        sponsor_identity(&mut s);
        s.consume(json!({"@type":"updateNewChat","chat":chat(CHANNEL,true)}));
        s.command(Command::OpenChat(CHANNEL));
        let q = actual(&mut s, "openChat");
        wire_reply(&mut s, &q, json!({"@type":"ok"}));
        let g = s.view.generation;
        assert_eq!(scope_event(&s, CHANNEL), Some(g));
        s.consume(json!({"@type":"updateNewMessage","message":raw(CHANNEL,post(77),"Live while loading")}));
        bind_command(&mut s, CHANNEL, g, 1);
        assert!(list_result(&s, 1).is_some_and(Result::is_err));
        let q = actual(&mut s, "getChatHistory");
        wire_reply(&mut s, &q, bad);
        bind_command(&mut s, CHANNEL, g, 2);
        assert!(list_result(&s, 2).is_some_and(Result::is_err));
        no_ad_requests(&mut s);
    }
}

#[test]
fn expired_paint_and_click_leases_cannot_physically_dispatch() {
    let (mut s, _, f) = setup();
    let t = f.rows[0].target;
    view(&mut s, t, 1);
    click(&mut s, t, 1, "https://example.invalid/review");
    assert_eq!(method_count(&s, "viewMessages"), 1);
    assert_eq!(method_count(&s, "clickChatSponsoredMessage"), 1);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    no_ad_requests(&mut s);
    assert_eq!(disposition(&s, t, 1), Some(false));
    assert!(link(&s, t, 1).is_some_and(Result::is_err));
}

#[test]
fn opening_native_member_overview_revokes_exact_ad_binding_even_without_ui_unbind() {
    native_information_scope_revokes_sponsor(false);
}

#[test]
fn opening_native_group_info_revokes_exact_ad_binding_even_without_ui_unbind() {
    native_information_scope_revokes_sponsor(true);
}

fn native_information_scope_revokes_sponsor(group_info: bool) {
    use crate::{group_info::Command as G, members::MemberCommand as M};
    let mut s = ready();
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"55"}}));
    let g = open(&mut s, CHANNEL, true, 5);
    let binding = bind_command(&mut s, CHANNEL, g, 1);
    let q = actual(&mut s, "getChatSponsoredMessages");
    wire_reply(&mut s, &q, feed(0, vec![ad_row(1, false)]));
    let target = list_result(&s, 1).unwrap().as_ref().ok().unwrap().rows[0].target;
    view(&mut s, target, 1);
    click(&mut s, target, 1, "https://example.invalid/review");
    assert_eq!(method_count(&s, "viewMessages"), 1);
    assert_eq!(method_count(&s, "clickChatSponsoredMessage"), 1);

    // Actual info/roster preflight is intentionally left pending. Its loading
    // modal is already a separate native scope.
    s.command(if group_info {
        Command::GroupInfo(G::Browse {
            chat_id: CHANNEL,
            generation: 1,
        })
    } else {
        Command::Members(M::Browse {
            chat_id: CHANNEL,
            generation: 1,
        })
    });
    assert_eq!(s.group_info_open(), group_info);
    assert_eq!(s.members_open(), !group_info);
    assert!(!binding.is_live());
    assert_eq!(disposition(&s, target, 1), Some(false));
    assert!(link(&s, target, 1).is_some_and(Result::is_err));
    no_ad_requests(&mut s);

    let denied = bind_command(&mut s, CHANNEL, g, 2);
    assert!(!denied.is_live());
    assert!(list_result(&s, 2).is_some_and(Result::is_err));
    view(&mut s, target, 2);
    assert_eq!(disposition(&s, target, 2), Some(false));
    click(&mut s, target, 2, "https://example.invalid/review");
    assert!(link(&s, target, 2).is_some_and(Result::is_err));
    no_ad_requests(&mut s);

    s.command(if group_info {
        Command::GroupInfo(G::Dismiss {
            chat_id: CHANNEL,
            generation: 1,
        })
    } else {
        Command::Members(M::Dismiss {
            chat_id: CHANNEL,
            generation: 1,
        })
    });
    assert!(!s.members_open() && !s.group_info_open());
    let f = bind(&mut s, g, 3, feed(0, vec![ad_row(1, false)]));
    assert_ne!(f.rows[0].target, target);
    view(&mut s, f.rows[0].target, 3);
    let q = actual(&mut s, "viewMessages");
    assert_eq!(q["message_ids"], json!([target.message_id]));
    assert_eq!(q["force_read"], false);
    assert_eq!(disposition(&s, f.rows[0].target, 3), Some(true));
}

#[test]
fn final_native_view_guard_claims_only_prevalidated_sponsored_owner_once() {
    let (mut s, _, f) = setup();
    let t = f.rows[0].target;
    let unread = s.chats[&CHANNEL].unread_count;
    s.consume(
        json!({"@type":"updateChatIsMarkedAsUnread","chat_id":CHANNEL,"is_marked_as_unread":true}),
    );
    assert_eq!(s.chats[&CHANNEL].marked_unread, Some(true));
    let p = view(&mut s, t, 1);
    let wire = dispatch(&mut s, "viewMessages");
    let now = std::time::Instant::now();
    // The ordinary receipt guard alone is not authorization of a sponsor ID.
    assert!(!s.allow_native_receipt_dispatch(&wire, now));
    assert!(s.allow_sponsored_dispatch(&wire, now));
    assert_eq!(disposition(&s, t, 1), None);
    // Revocation between independent physical guards must still win.
    p.revoke();
    assert!(!s.allow_native_receipt_dispatch(&wire, now));
    assert_eq!(disposition(&s, t, 1), Some(false));

    view(&mut s, t, 2);
    let q = actual(&mut s, "viewMessages");
    assert_eq!(q["message_ids"], json!([t.message_id]));
    assert_eq!(disposition(&s, t, 2), Some(true));
    assert!(!s.allow_native_receipt_dispatch(&q, std::time::Instant::now()));
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    assert_eq!(s.chats[&CHANNEL].unread_count, unread);
    assert_eq!(s.chats[&CHANNEL].marked_unread, Some(true));
    assert!(!s.events.iter().any(|e| matches!(
        e,
        Event::ReadReceipts(crate::read_receipts::Event::AttemptFailed)
    )));
}

#[test]
fn disconnected_channel_binding_cannot_resume_old_generation_on_reconnect() {
    let (mut s, g, f) = setup();
    let t = f.rows[0].target;
    view(&mut s, t, 1);
    s.consume(
        json!({"@type":"updateConnectionState","state":{"@type":"connectionStateConnecting"}}),
    );
    assert_eq!(disposition(&s, t, 1), Some(false));
    no_ad_requests(&mut s);
    let denied = bind_command(&mut s, CHANNEL, g, 2);
    assert!(!denied.is_live());
    assert!(list_result(&s, 2).is_some_and(Result::is_err));
    no_ad_requests(&mut s);

    s.events.clear();
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    assert_eq!(scope_event(&s, CHANNEL), Some(g));
    assert_eq!(method_count(&s, "getChatSponsoredMessages"), 0);
    let f = bind(&mut s, g, 3, feed(0, vec![ad_row(1, false)]));
    view(&mut s, t, 2);
    assert_eq!(disposition(&s, t, 2), Some(false));
    view(&mut s, f.rows[0].target, 3);
    let q = actual(&mut s, "viewMessages");
    assert_eq!(q["message_ids"], json!([t.message_id]));
    assert_eq!(disposition(&s, f.rows[0].target, 3), Some(true));
}

#[test]
fn channel_open_and_connection_alone_never_authorize_native_sponsor_without_identity() {
    let mut s = ready();
    s.consume(json!({"@type":"updateConnectionState","state":{"@type":"connectionStateReady"}}));
    s.consume(json!({"@type":"updateNewChat","chat":chat(CHANNEL,true)}));
    s.command(Command::OpenChat(CHANNEL));
    let q = actual(&mut s, "openChat");
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    let q = actual(&mut s, "getChatHistory");
    wire_reply(&mut s, &q, json!({"@type":"messages","messages":[]}));
    let g = s.view.generation;
    assert!(scope_event(&s, CHANNEL).is_none());
    let denied = bind_command(&mut s, CHANNEL, g, 1);
    assert!(!denied.is_live());
    no_ad_requests(&mut s);
    s.consume(json!({"@type":"updateOption","name":"my_id","value":{"@type":"optionValueInteger","value":"55"}}));
    assert_eq!(scope_event(&s, CHANNEL), Some(g));
    assert_eq!(method_count(&s, "getChatSponsoredMessages"), 0);
    let f = bind(&mut s, g, 2, feed(0, vec![]));
    assert!(f.rows.is_empty());
}

#[test]
fn signed_native_json_omits_optional_ad_pointers_but_required_fields_stay_strict() {
    let mut s = ready();
    let g = open(&mut s, CHANNEL, true, 5);
    let canonical = ad_row(1, false);
    assert!(canonical["sponsor"].get("photo").is_none());
    assert!(canonical["content"].get("link_preview").is_none());
    let mut explicit = ad_row(2, true);
    explicit["sponsor"]["photo"] = Value::Null;
    explicit["content"]["link_preview"] = Value::Null;
    let mut malformed_photo = ad_row(3, false);
    malformed_photo["sponsor"]["photo"] = json!(false);
    let mut malformed_preview = ad_row(4, false);
    malformed_preview["content"]["link_preview"] = json!([]);
    let mut missing_required = ad_row(5, false);
    missing_required
        .as_object_mut()
        .unwrap()
        .remove("button_text");
    let f = bind(
        &mut s,
        g,
        1,
        feed(
            1,
            vec![
                canonical,
                explicit,
                malformed_photo,
                malformed_preview,
                missing_required,
            ],
        ),
    );
    assert!(f.rows[..2].iter().all(|r| r.text().is_some()));
    assert!(f.rows[1].recommended);
    assert!(
        f.rows[2..]
            .iter()
            .all(|r| matches!(r.content, Content::Unsupported))
    );
    for (i, r) in f.rows[2..].iter().enumerate() {
        view(&mut s, r.target, i as u64 + 1);
        assert_eq!(disposition(&s, r.target, i as u64 + 1), Some(false));
    }
    unbind(&mut s, CHANNEL, g, 1);
    bind_command(&mut s, CHANNEL, g, 2);
    let q = actual(&mut s, "getChatSponsoredMessages");
    let mut no_flag = ad_row(6, false);
    no_flag.as_object_mut().unwrap().remove("is_recommended");
    wire_reply(&mut s, &q, feed(0, vec![no_flag]));
    assert!(list_result(&s, 2).is_some_and(Result::is_err));
    no_ad_requests(&mut s);
}

#[test]
fn global_search_retires_native_ad_binding_and_excludes_sponsored_ids_from_preview_or_anchor() {
    use crate::GlobalSearchDestination as D;
    let mut s = ready();
    let native_g = open(&mut s, CHANNEL, true, 5);
    // The known regular (non-forum, non-direct) channel supports an exact
    // ordinary history anchor, but its ordinary anchored view has no ads.
    s.consume(
        json!({"@type":"updateSupergroup","supergroup":{"@type":"supergroup","id":GROUP,
        "is_channel":true,"is_forum":false,"is_direct_messages_group":false,
        "is_broadcast_group":false,"paid_message_star_count":0,
        "status":{"@type":"chatMemberStatusMember"}}}),
    );
    let binding = bind_command(&mut s, CHANNEL, native_g, 1);
    let request = actual(&mut s, "getChatSponsoredMessages");
    wire_reply(&mut s, &request, feed(0, vec![ad_row(1, false)]));
    let old_target = list_result(&s, 1).unwrap().as_ref().ok().unwrap().rows[0].target;
    view(&mut s, old_target, 10);
    click(&mut s, old_target, 10, "https://example.invalid/review");
    assert_eq!(method_count(&s, "viewMessages"), 1);
    assert_eq!(method_count(&s, "clickChatSponsoredMessage"), 1);
    // An obsolete global callback is not an actual search or visibility change.
    s.command(Command::SearchGlobalMessages {
        generation: 0,
        query: "stale".into(),
        offset: String::new(),
        dates: Default::default(),
    });
    assert!(binding.is_live());
    assert_eq!(method_count(&s, "viewMessages"), 1);
    s.command(Command::SearchGlobalMessages {
        generation: 1,
        query: "channel".into(),
        offset: String::new(),
        dates: Default::default(),
    });
    assert!(!binding.is_live());
    assert_eq!(disposition(&s, old_target, 10), Some(false));
    assert!(link(&s, old_target, 10).is_some_and(Result::is_err));
    let search = actual(&mut s, "searchMessages");
    let ordinary = post(4);
    let mut hit = raw(CHANNEL, ordinary, "Actual ordinary anchor");
    hit["can_be_saved"] = true.into();
    hit["ephemeral_message_id"] = 0.into();
    hit["self_destruct_in"] = 0.0.into();
    hit["is_channel_post"] = true.into();
    // Signed converter legitimately omits nullable topic/sending/scheduling/
    // self_destruct_type/restriction/receiver pointers, but never numeric
    // ephemeral_message_id or self_destruct_in.
    let mut impostor = hit.clone();
    impostor["id"] = id(1).into();
    let mut incomplete = hit.clone();
    incomplete["id"] = post(3).into();
    incomplete
        .as_object_mut()
        .unwrap()
        .remove("self_destruct_in");
    let mut expiring = hit.clone();
    expiring["id"] = post(2).into();
    expiring["self_destruct_in"] = json!(25.);
    wire_reply(
        &mut s,
        &search,
        json!({"@type":"foundMessages","messages":[impostor,incomplete,expiring,hit.clone()],"next_offset":"","total_count":4}),
    );
    let rows = s
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::GlobalMessageSearch {
                generation: 1,
                hits,
                ..
            } => Some(hits),
            _ => None,
        })
        .expect("native global page");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (rows[0].chat_id, rows[0].message_id, rows[0].destination),
        (CHANNEL, ordinary, D::Message)
    );
    let hidden = bind_command(&mut s, CHANNEL, native_g, 2);
    assert!(!hidden.is_live());
    s.command(Command::Sponsored(C::Refresh {
        chat_id: CHANNEL,
        view_generation: native_g,
        ui_generation: 1,
    }));
    assert!(
        !s.requests
            .iter()
            .any(|r| matches!(kind(r), "openChat" | "getChatHistory"))
    );
    no_ad_requests(&mut s);
    // An injected sponsored-ID activation cannot open or report a normal view.
    s.command(Command::OpenGlobalSearchResult {
        generation: 1,
        chat_id: CHANNEL,
        message_id: id(1),
        destination: D::Message,
    });
    assert_eq!(s.view.generation, native_g);
    assert!(
        !s.requests
            .iter()
            .any(|r| matches!(kind(r), "openChat" | "getChatHistory"))
    );
    no_ad_requests(&mut s);
    // Closing search alone cannot revive the old foreground native binding.
    s.command(Command::ClearSearch);
    no_ad_requests(&mut s);
    let rebound = bind_command(&mut s, CHANNEL, native_g, 3);
    assert!(rebound.is_live());
    let fetch = actual(&mut s, "getChatSponsoredMessages");
    wire_reply(&mut s, &fetch, feed(0, vec![ad_row(1, false)]));
    // Another deliberate exact search+selection opens historical ordinary
    // content, never the channel's latest sponsored-message surface.
    s.command(Command::SearchGlobalMessages {
        generation: 2,
        query: "channel".into(),
        offset: String::new(),
        dates: Default::default(),
    });
    assert!(!rebound.is_live());
    let search = actual(&mut s, "searchMessages");
    wire_reply(
        &mut s,
        &search,
        json!({"@type":"foundMessages","messages":[hit.clone()],"next_offset":"","total_count":1}),
    );
    s.command(Command::OpenGlobalSearchResult {
        generation: 2,
        chat_id: CHANNEL,
        message_id: ordinary,
        destination: D::Message,
    });
    let opened = actual(&mut s, "openChat");
    assert_eq!(opened["chat_id"], CHANNEL);
    wire_reply(&mut s, &opened, json!({"@type":"ok"}));
    let history = actual(&mut s, "getChatHistory");
    assert_eq!(history["from_message_id"], ordinary);
    wire_reply(
        &mut s,
        &history,
        json!({"@type":"messages","messages":[hit]}),
    );
    assert!(s.view.global_anchor_verified);
    assert!(s.view.anchored);
    let fresh_g = s.view.generation;
    assert_ne!(fresh_g, native_g);
    assert_ne!(scope_event(&s, CHANNEL), Some(fresh_g));
    let anchored = bind_command(&mut s, CHANNEL, fresh_g, 4);
    assert!(!anchored.is_live());
    no_ad_requests(&mut s);
}
