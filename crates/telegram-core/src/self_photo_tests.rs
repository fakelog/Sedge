//! Synthetic own-account/profile-photo fixtures; no actual native upload.
use super::*;
use crate::{
    media::SelectedProfilePhoto,
    self_profile::{PhotoIdentity, PhotoSnapshot},
};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::PathBuf,
};
const OLD: i64 = 9_007_199_254_740_997;
const NEW: i64 = 9_007_199_254_741_007;
const PUBLIC: i64 = 9_007_199_254_741_011;
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).unwrap();
        let p = std::env::temp_dir().join(format!(
            "sedge-static-photo-{}-{:032x}",
            std::process::id(),
            u128::from_be_bytes(nonce)
        ));
        fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
        Self(p)
    }
    fn jpeg(&self, w: u32, h: u32) -> PathBuf {
        let p = self.0.join("synthetic.jpg");
        let rgb = image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
        });
        rgb.save(&p).unwrap();
        p
    }
    fn proof(&self) -> SelectedProfilePhoto {
        SelectedProfilePhoto::select_jpeg(&self.jpeg(256, 256))
            .unwrap()
            .0
    }
    fn actor(&self) -> State {
        let mut s = opened(true);
        s.options.data_dir = self.0.clone();
        s
    }
    fn staged_count(&self) -> usize {
        fs::read_dir(&self.0)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|d| d.file_name().to_string_lossy().starts_with(".upload-"))
            .count()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn main_photo(id: i64, animated: bool) -> Value {
    json!({"@type":"profilePhoto","id":id.to_string(),"has_animation":animated,"is_personal":false})
}
fn me(owner: i64, id: Option<i64>, animated: bool) -> Value {
    let mut v = own(owner, "Test", "Account");
    if let Some(id) = id {
        v["profile_photo"] = main_photo(id, animated);
    }
    v
}
fn full_photo(id: i64, animated: bool) -> Value {
    let mut v = json!({"@type":"chatPhoto","id":id.to_string(),"added_date":123,"sizes":[]});
    if animated {
        v["animation"] = json!({"@type":"animatedChatPhoto"});
    }
    v
}
fn info(id: Option<i64>, animated: bool, public: Option<i64>) -> Value {
    let mut v = json!({"@type":"userFullInfo"});
    if let Some(id) = id {
        v["photo"] = full_photo(id, animated);
    }
    if let Some(id) = public {
        v["public_photo"] = full_photo(id, false);
    }
    v
}
fn physical(s: &mut State, method: &str) -> Value {
    let q = s.next_native_request().expect("native request");
    assert_eq!(kind(&q), method);
    q
}
fn read(s: &mut State, id: Option<i64>, animated: bool, public: Option<i64>) {
    let m = physical(s, "getMe");
    let f = physical(s, "getUserFullInfo");
    assert_eq!(f["user_id"], 55);
    wire_reply(s, &m, me(55, id, animated));
    wire_reply(s, &f, info(id, animated, public));
}
fn begin(s: &mut State, id: Option<i64>, animated: bool, public: Option<i64>) -> Snapshot {
    cmd(
        s,
        C::Begin {
            serial: 1,
            field: Field::Photo,
        },
    );
    read(s, id, animated, public);
    snapshot(s)
}
fn confirm(s: &mut State, base: Snapshot, photo: SelectedProfilePhoto) {
    cmd(
        s,
        C::ConfirmPhoto {
            serial: 1,
            base,
            photo,
        },
    );
}
fn queued(s: &mut State, d: &Temp) -> Snapshot {
    let b = begin(s, Some(OLD), false, Some(PUBLIC));
    confirm(s, b.clone(), d.proof());
    read(s, Some(OLD), false, Some(PUBLIC));
    assert_eq!(d.staged_count(), 1);
    b
}
fn staged(q: &Value) -> PathBuf {
    PathBuf::from(q["photo"]["photo"]["path"].as_str().unwrap())
}
fn result(s: &State) -> &Outcome {
    outcome(s).expect("settlement")
}
#[test]
fn reviewed_photo_needs_explicit_confirm_and_matching_current_native_identity() {
    let d = Temp::new();
    let mut s = d.actor();
    let b = begin(&mut s, Some(OLD), true, Some(PUBLIC));
    assert_eq!(
        b.value,
        P::Photo(PhotoSnapshot {
            main: Some(PhotoIdentity {
                id: OLD,
                animated: true
            }),
            public: Some(PUBLIC),
            sticker: false
        })
    );
    let path = d.jpeg(256, 256);
    let raw = fs::read(&path).unwrap();
    let mut with_comment = raw[..2].to_vec();
    let comment = b"Synthetic metadata omitted from prepared image";
    with_comment.extend([0xff, 0xfe]);
    with_comment.extend(u16::try_from(comment.len() + 2).unwrap().to_be_bytes());
    with_comment.extend(comment);
    with_comment.extend(&raw[2..]);
    fs::write(&path, &with_comment).unwrap();
    let (proof, preview) = SelectedProfilePhoto::select_jpeg(&path).unwrap();
    assert_eq!(
        (preview.width, preview.height, proof.dimension()),
        (256, 256, 256)
    );
    assert_eq!(preview.rgba.len(), 256 * 256 * 4);
    assert!(!proof.bytes().windows(comment.len()).any(|p| p == comment));
    assert_eq!(d.staged_count(), 0);
    assert!(s.next_native_request().is_none());
    let reviewed = proof.bytes().to_vec();
    fs::write(&path, b"not the reviewed image anymore").unwrap();
    confirm(&mut s, b, proof);
    assert_eq!(d.staged_count(), 0);
    read(&mut s, Some(OLD), true, Some(PUBLIC));
    let q = physical(&mut s, "setProfilePhoto");
    let p = staged(&q);
    assert_eq!(q["photo"]["@type"], "inputChatPhotoStatic");
    assert_eq!(q["photo"]["photo"]["@type"], "inputFileLocal");
    assert_eq!(q["is_public"], false);
    assert_eq!(q.as_object().unwrap().len(), 4);
    assert!(p.starts_with(&d.0) && p != path);
    assert_eq!(fs::read(&p).unwrap(), reviewed);
    assert_eq!(fs::metadata(&p).unwrap().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(p.parent().unwrap()).unwrap().mode() & 0o777,
        0o700
    );
    assert!(s.next_native_request().is_none());
    s.consume(json!({"@type":"ok","@extra":"99999"}));
    s.consume(json!({"@type":"updateUser","user":me(56,Some(NEW),false)}));
    assert!(p.exists());
    assert!(outcome(&s).is_none());
    s.consume(json!({"@type":"updateUser","user":me(55,Some(NEW),false)}));
    s.consume(json!({"@type":"updateUserFullInfo","user_id":55,"user_full_info":info(Some(NEW),false,Some(PUBLIC))}));
    wire_reply(&mut s, &q, json!({"@type":"ok"}));
    assert!(!p.exists());
    assert!(outcome(&s).is_none());
    read(&mut s, Some(NEW), false, Some(PUBLIC));
    assert!(
        matches!(result(&s),Outcome::Verified(P::Photo(p)) if p.main==Some(PhotoIdentity{id:NEW,animated:false})&&p.public==Some(PUBLIC))
    );
    assert!(s.next_native_request().is_none());
    assert_eq!(d.staged_count(), 0);
}
#[test]
fn admission_rejects_non_square_out_of_bounds_non_jpeg_and_symlinks() {
    let d = Temp::new();
    for (x, y) in [(256, 128), (159, 159), (1281, 1281)] {
        assert!(SelectedProfilePhoto::select_jpeg(&d.jpeg(x, y)).is_err());
    }
    let src = d.jpeg(160, 160);
    let alias = d.0.join("alias.jpg");
    std::os::unix::fs::symlink(&src, &alias).unwrap();
    assert!(SelectedProfilePhoto::select_jpeg(&alias).is_err());
    fs::write(&src, b"not jpeg").unwrap();
    assert!(SelectedProfilePhoto::select_jpeg(&src).is_err());
    assert_eq!(d.staged_count(), 0);
}
#[test]
fn photo_preflight_rejects_identity_main_public_and_ambiguous_photo_changes() {
    let d = Temp::new();
    for variant in 0..4 {
        let mut s = d.actor();
        let b = begin(&mut s, Some(OLD), false, Some(PUBLIC));
        confirm(&mut s, b, d.proof());
        let m = physical(&mut s, "getMe");
        let f = physical(&mut s, "getUserFullInfo");
        match variant {
            0 => {
                wire_reply(&mut s, &m, me(56, Some(OLD), false));
                wire_reply(&mut s, &f, info(Some(OLD), false, Some(PUBLIC)));
            }
            1 => {
                wire_reply(&mut s, &m, me(55, Some(NEW), false));
                wire_reply(&mut s, &f, info(Some(NEW), false, Some(PUBLIC)));
            }
            2 => {
                wire_reply(&mut s, &m, me(55, Some(OLD), false));
                wire_reply(&mut s, &f, info(Some(OLD), false, Some(PUBLIC + 10)));
            }
            _ => {
                wire_reply(&mut s, &m, me(55, Some(OLD), false));
                wire_reply(&mut s, &f, info(None, false, Some(PUBLIC)));
            }
        }
        assert!(matches!(result(&s), Outcome::Rejected(_)));
        assert_eq!(d.staged_count(), 0);
        assert!(s.next_native_request().is_none());
    }
}
#[test]
fn exact_write_envelope_and_staged_bytes_remain_required() {
    let d = Temp::new();
    for variant in 0..5 {
        let mut s = d.actor();
        queued(&mut s, &d);
        let index = s
            .requests
            .iter()
            .position(|q| kind(q) == "setProfilePhoto")
            .unwrap();
        let q = &mut s.requests[index];
        let p = staged(q);
        match variant {
            0 => q["is_public"] = json!(true),
            1 => q["photo"]["photo"]["path"] = json!("/not-reviewed.jpg"),
            2 => q["@type"] = json!("deleteProfilePhoto"),
            3 => q["user_id"] = json!(56),
            _ => fs::write(&p, b"tampered").unwrap(),
        }
        assert!(s.next_native_request().is_none());
        s.tick_settings(Instant::now() + Duration::from_secs(31));
        assert!(!p.exists());
        assert_eq!(d.staged_count(), 0);
        assert!(matches!(result(&s), Outcome::Rejected(_)));
    }
    let mut s = d.actor();
    assert!(!s.allow_native_profile_dispatch(&json!({"@type":"setProfilePhoto"}), Instant::now()));
}
#[test]
fn mismatched_readback_and_conflicting_native_updates_never_verify() {
    let d = Temp::new();
    for variation in 0..6 {
        let mut s = d.actor();
        queued(&mut s, &d);
        let q = physical(&mut s, "setProfilePhoto");
        if variation == 5 {
            s.consume(json!({"@type":"updateUser","user":me(55,Some(NEW+1),false)}));
            s.consume(json!({"@type":"updateUser","user":me(55,Some(NEW),false)}));
        }
        wire_reply(&mut s, &q, json!({"@type":"ok"}));
        let m = physical(&mut s, "getMe");
        let f = physical(&mut s, "getUserFullInfo");
        match variation {
            0 => {
                wire_reply(&mut s, &m, me(55, Some(OLD), false));
                wire_reply(&mut s, &f, info(Some(OLD), false, Some(PUBLIC)));
            }
            1 => {
                wire_reply(&mut s, &m, me(55, Some(NEW), true));
                wire_reply(&mut s, &f, info(Some(NEW), true, Some(PUBLIC)));
            }
            2 => {
                wire_reply(&mut s, &m, me(55, Some(NEW), false));
                wire_reply(&mut s, &f, info(Some(NEW + 1), false, Some(PUBLIC)));
            }
            3 => {
                wire_reply(&mut s, &m, me(55, Some(NEW), false));
                wire_reply(&mut s, &f, info(Some(NEW), false, Some(PUBLIC + 1)));
            }
            4 => {
                wire_reply(&mut s, &m, me(56, Some(NEW), false));
                wire_reply(&mut s, &f, info(Some(NEW), false, Some(PUBLIC)));
            }
            _ => {
                wire_reply(&mut s, &m, me(55, Some(NEW), false));
                wire_reply(&mut s, &f, info(Some(NEW), false, Some(PUBLIC)));
            }
        }
        assert!(
            matches!(result(&s), Outcome::Unverified(_)),
            "variation {variation}"
        );
        assert!(s.next_native_request().is_none());
        assert_eq!(d.staged_count(), 0);
    }
}
#[test]
fn submitted_upload_retains_stage_until_native_closed_when_terminal_unknown() {
    let d = Temp::new();
    for variant in 0..3 {
        let mut s = d.actor();
        queued(&mut s, &d);
        let q = physical(&mut s, "setProfilePhoto");
        let p = staged(&q);
        match variant {
            0 => s.tick_settings(Instant::now() + Duration::from_secs(181)),
            1 => wire_reply(&mut s, &q, json!({"@type":"unexpected"})),
            _ => authorize(&mut s, "authorizationStateClosing"),
        }
        assert!(p.is_file());
        assert!(matches!(result(&s), Outcome::Unverified(_)));
        assert!(s.settings.switch_busy());
        assert!(s.next_native_request().is_none());
        authorize(&mut s, "authorizationStateClosed");
        assert!(!p.exists());
        assert_eq!(d.staged_count(), 0);
    }
}
#[test]
fn cancel_before_wire_or_terminal_error_cleans_stage_without_retry() {
    let d = Temp::new();
    let mut s = d.actor();
    queued(&mut s, &d);
    cmd(&mut s, C::Cancel { serial: 1 });
    assert!(s.next_native_request().is_none());
    assert_eq!(d.staged_count(), 0);
    assert!(matches!(result(&s), Outcome::Rejected(_)));
    let mut s = d.actor();
    queued(&mut s, &d);
    let q = physical(&mut s, "setProfilePhoto");
    let p = staged(&q);
    wire_reply(
        &mut s,
        &q,
        json!({"@type":"error","code":400,"message":"synthetic"}),
    );
    assert!(!p.exists());
    assert!(matches!(result(&s), Outcome::Rejected(_)));
    assert!(s.next_native_request().is_none());
}
#[test]
fn native_nullable_empty_photo_and_exact_own_preflight_read() {
    let d = Temp::new();
    let mut s = d.actor();
    let b = begin(&mut s, None, false, None);
    assert!(matches!(&b.value,P::Photo(p) if p.main.is_none()&&p.public.is_none()));
    confirm(&mut s, b, d.proof());
    let q = physical(&mut s, "getMe");
    let full = s
        .requests
        .iter_mut()
        .find(|r| kind(r) == "getUserFullInfo")
        .unwrap();
    full["user_id"] = json!(56);
    assert!(s.next_native_request().is_none());
    wire_reply(&mut s, &q, me(55, None, false));
    s.tick_settings(Instant::now() + Duration::from_secs(31));
    assert!(matches!(result(&s), Outcome::Rejected(_)));
    assert_eq!(d.staged_count(), 0);
    let mut s = opened(false);
    cmd(
        &mut s,
        C::Begin {
            serial: 1,
            field: Field::Photo,
        },
    );
    assert!(s.next_native_request().is_none());
}

#[test]
fn first_photo_waits_for_exact_late_native_full_update_then_rechecks_once() {
    let d = Temp::new();
    for variant in 0..3 {
        let mut s = d.actor();
        let b = begin(&mut s, None, false, None);
        confirm(&mut s, b, d.proof());
        read(&mut s, None, false, None);
        let q = physical(&mut s, "setProfilePhoto");
        wire_reply(&mut s, &q, json!({"@type":"ok"}));
        let m = physical(&mut s, "getMe");
        let f = physical(&mut s, "getUserFullInfo");
        wire_reply(&mut s, &m, me(55, Some(NEW), false));
        wire_reply(&mut s, &f, info(None, false, None));
        assert!(outcome(&s).is_none());
        assert!(s.next_native_request().is_none());
        s.consume(json!({"@type":"updateUserFullInfo","user_id":56,"user_full_info":info(Some(NEW),false,None)}));
        assert!(s.next_native_request().is_none());
        if variant == 0 {
            s.consume(json!({"@type":"updateUserFullInfo","user_id":55,"user_full_info":info(Some(NEW),false,None)}));
            read(&mut s, Some(NEW), false, None);
            assert!(
                matches!(result(&s),Outcome::Verified(P::Photo(p)) if p.main==Some(PhotoIdentity{id:NEW,animated:false}))
            );
        } else if variant == 1 {
            s.tick_settings(Instant::now() + Duration::from_secs(31));
            assert!(matches!(result(&s), Outcome::Unverified(_)));
        } else {
            s.consume(json!({"@type":"updateUserFullInfo","user_id":55,"user_full_info":info(Some(NEW),false,None)}));
            let m = physical(&mut s, "getMe");
            let f = physical(&mut s, "getUserFullInfo");
            wire_reply(&mut s, &m, me(55, Some(NEW), false));
            wire_reply(&mut s, &f, info(None, false, None));
            assert!(matches!(result(&s), Outcome::Unverified(_)));
        }
        assert!(s.next_native_request().is_none());
        assert_eq!(d.staged_count(), 0);
    }
}
