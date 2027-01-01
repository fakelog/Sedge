extern crate gpui_kit as gpui;

mod account;
mod attachment_export;
mod attachments;
mod audio_player;
mod block_user;
mod bot_keyboard;
mod cache_removal_ui;
mod chat_date_jump;
mod chat_list;
mod chat_organization;
mod cloud_draft_ui;
mod contact_card_ui;
mod contact_management;
mod contacts;
mod conversation;
mod desktop;
mod discovery;
mod folder_creation_ui;
mod forum;
mod forwarding;
mod global_search_dates;
mod group_info;
mod location_ui;
mod member_overview;
mod message_actions;
mod navigation;
mod notifications;
mod photo_viewer;
mod poll_creation;
mod poll_stop;
mod poll_voter_ui;
mod polls;
mod private_drafts;
mod profile;
mod profile_photo_ui;
mod profile_switch;
mod quote_ui;
mod reactions;
mod read_receipts;
mod rich_edit_ui;
mod rich_text;
mod settings_workspace;
mod sponsored;
mod sponsored_peers;
mod text_delivery;
mod theme;
mod thread_view;
mod timeline;
mod transcript;
mod typing;
mod video_content_ui;
mod video_viewer;
mod voice_recorder;

use desktop::Desktop;
use gpui_kit::{component::Theme, *};
use telegram_core::DcMode;

fn launch_mode(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<DcMode, &'static str> {
    let mut args = args.into_iter();
    match (args.next(), args.next()) {
        (None, None) => Ok(DcMode::Production),
        (Some(flag), None) if flag == "--test-dc" => Ok(DcMode::Test),
        _ => Err("Usage: sedge-desktop [--test-dc]"),
    }
}
fn main() {
    let dc = match launch_mode(std::env::args_os().skip(1)) {
        Ok(mode) => mode,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    gpui_kit::application()
        .with_assets(attachments::SedgeAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            navigation::init(cx);
            reactions::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(1024.), px(720.)), cx)),
                window_min_size: Some(size(px(420.), px(400.))),
                titlebar: Some(TitlebarOptions {
                    title: Some(
                        match dc {
                            DcMode::Production => "Sedge",
                            DcMode::Test => "Sedge — Test DC",
                        }
                        .into(),
                    ),
                    ..Default::default()
                }),
                app_id: Some(
                    match dc {
                        DcMode::Production => "io.github.fakelog.Sedge",
                        DcMode::Test => "io.github.fakelog.Sedge.TestDC",
                    }
                    .into(),
                ),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                Theme::sync_system_appearance(Some(window), cx);
                window
                    .observe_window_appearance(|w, cx| Theme::sync_system_appearance(Some(w), cx))
                    .detach();
                cx.new(|cx| Desktop::new_with_dc(window, cx, dc))
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}

#[cfg(test)]
mod launch_tests {
    use super::{DcMode, launch_mode};
    #[test]
    fn test_dc_is_explicit_not_the_default_or_a_positional_match() {
        assert_eq!(launch_mode([]), Ok(DcMode::Production));
        assert_eq!(launch_mode(["--test-dc".into()]), Ok(DcMode::Test));
        for args in [
            vec!["test-dc".into()],
            vec!["--test-dc".into(), "--test-dc".into()],
            vec!["--unknown".into()],
        ] {
            assert!(launch_mode(args).is_err());
        }
    }
}
