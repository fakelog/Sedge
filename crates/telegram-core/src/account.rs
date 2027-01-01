//! Account authorization transitions and explicit destructive sign-out.
use super::{Request, State, error, kind, string};
use crate::{AuthStage, Event};
use serde_json::{Value, json};
#[derive(Default)]
pub(super) struct Account {
    registration_generation: u64,
    registration_terms: Option<Value>,
    logout: Option<Logout>,
}
#[derive(Default)]
struct Logout {
    ack: bool,
    observed: bool,
    interrupted: bool,
}
impl Account {
    pub(super) fn signing_out(&self) -> bool {
        self.logout.is_some()
    }
}
fn simple_input(value: &str, limit: usize) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= limit
        && !value.chars().any(char::is_control)
}
impl State {
    pub(super) fn email_address(&mut self, value: String) {
        let address = value.trim();
        if self.auth != AuthStage::EmailAddress
            || !simple_input(address, 320)
            || !address.contains('@')
        {
            self.fail("Enter an email address during Telegram's email authorization step.");
            return;
        }
        self.submit_auth(json!({"@type":"setAuthenticationEmailAddress","email_address":address}))
    }
    pub(super) fn email_code(&mut self, value: String) {
        let code = value.trim();
        if !matches!(self.auth, AuthStage::EmailCode { .. }) || !simple_input(code, 128) {
            self.fail("Enter the code for the email authorization step.");
            return;
        }
        self.submit_auth(json!({"@type":"checkAuthenticationEmailCode","code":{"@type":"emailAddressAuthenticationCode","code":code}}))
    }
    pub(super) fn registration_stage(&mut self, v: &Value) -> AuthStage {
        let tos = &v["terms_of_service"];
        let terms = tos["text"]["text"].as_str();
        let min_age = tos["min_user_age"]
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .filter(|v| *v >= 0);
        if kind(tos) != "termsOfService"
            || terms.is_none()
            || min_age.is_none()
            || tos["show_popup"].as_bool().is_none()
        {
            self.account.registration_terms = None;
            return AuthStage::Unsupported(
                "Telegram registration terms could not be displayed.".into(),
            );
        }
        // Bind the explicit agreement to the complete object provided by TDLib,
        // including formattedText entities that may change while a popup is open.
        let unchanged = self.account.registration_terms.as_ref() == Some(tos)
            && matches!(self.auth, AuthStage::Registration { .. });
        if !unchanged {
            self.account.registration_generation += 1;
            self.account.registration_terms = Some(tos.clone())
        }
        AuthStage::Registration {
            generation: self.account.registration_generation,
            terms: string(&tos["text"]["text"]),
            min_age: min_age.expect("validated minimum age"),
            show_popup: tos["show_popup"] == true,
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn register(
        &mut self,
        generation: u64,
        first_name: String,
        last_name: String,
        accept_terms: bool,
        confirm_min_age: bool,
        disable_notification: bool,
    ) {
        let AuthStage::Registration {
            generation: current,
            min_age,
            ..
        } = self.auth
        else {
            self.fail("Registration is unavailable at this authorization step.");
            return;
        };
        if current != generation || !accept_terms || (min_age > 0 && !confirm_min_age) {
            self.fail("Review the current terms of service and confirm the applicable minimum age before registering.");
            return;
        }
        let first = first_name.trim();
        let last = last_name.trim();
        if !simple_input(first, 64)
            || last.chars().count() > 64
            || last.chars().any(char::is_control)
        {
            self.fail("First name is required; each name must contain at most 64 characters.");
            return;
        }
        self.submit_auth(json!({"@type":"registerUser","first_name":first,"last_name":last,"disable_notification":disable_notification}))
    }
    pub(super) fn sign_out(&mut self) {
        if self.auth != AuthStage::Ready || self.account.signing_out() {
            self.events.push_back(Event::SignOutResult(Err(
                "There is no ready session to sign out of.".into(),
            )));
            return;
        }
        self.account.logout = Some(Logout::default());
        self.finish_contact_management_session();
        self.finish_context_block_session();
        self.close_settings();
        self.forum.close();
        self.thread.close();
        self.cancel_obsolete_scoped_checks();
        self.invalidate_organization();
        self.cancel_forward_scope("Sign-out began before forwarding was submitted.");
        self.cancel_reaction_scope("Sign-out began before the reaction was submitted.");
        self.cancel_poll_preflight("Sign-out began before the vote was submitted.");
        self.cancel_voice_scope("Sign-out began.");
        self.cancel_poll_creation_scope("Sign-out began before poll creation was submitted.");
        self.cancel_video_scope("Sign-out began before video dispatch.");
        self.cancel_album_scope("Sign-out began before album dispatch.");
        self.cancel_text_delivery_scope("Sign-out began before text delivery was submitted.");
        self.cancel_text_edit_scope("Sign-out began before text edit submission.");
        self.request(Request::SignOut, json!({"@type":"logOut"}));
    }
    pub(super) fn observe_logout(&mut self) {
        if let Some(logout) = &mut self.account.logout {
            logout.observed = true
        }
    }
    pub(super) fn logout_reply(&mut self, v: &Value) {
        let Some(logout) = &mut self.account.logout else {
            return;
        };
        if kind(v) == "ok" {
            logout.ack = true
        } else {
            self.account.logout = None;
            self.events
                .push_back(Event::SignOutResult(Err(if kind(v) == "error" {
                    error(v)
                } else {
                    "Unexpected TDLib sign-out response.".into()
                })));
        }
    }
    pub(crate) fn interrupt_sign_out(&mut self) {
        self.close_members_scope();
        self.close_group_info_scope();
        // The transport is closing, regardless of whether logOut was active.
        self.forum.close();
        self.thread.close();
        self.cancel_voice_scope("The native transport is closing.");
        self.cancel_poll_creation_scope("The native transport is closing.");
        self.cancel_video_scope("The native transport is closing before video dispatch.");
        self.cancel_album_scope("The native transport is closing before album dispatch.");
        self.cancel_text_delivery_scope("The native transport is closing.");
        self.cancel_text_edit_scope("The native transport is closing.");
        self.cancel_obsolete_scoped_checks();
        self.cancel_forward_scope("The session is closing before forwarding was submitted.");
        self.cancel_reaction_scope("The session is closing before the reaction was submitted.");
        self.cancel_poll_preflight("The session is closing before the vote was submitted.");
        self.finish_blocked_session();
        self.finish_contact_management_session();
        self.finish_context_block_session();
        if let Some(logout) = &mut self.account.logout {
            logout.interrupted = true
        }
    }
    pub(crate) fn finished_close(&mut self) {
        if self.auth == AuthStage::Closed {
            return;
        }
        self.clear_closed_session();
        self.account.registration_terms = None;
        if let Some(logout) = self.account.logout.take() {
            // TDLib's correlated Ok means its logOut request completed. Closed
            // alone can just mean 'close', process shutdown, or an expired session.
            let result = if logout.ack && logout.observed && !logout.interrupted {
                Ok(())
            } else {
                Err("The session closed without a confirmed TDLib sign-out. Verify the session in Telegram before relying on it.".into())
            };
            let confirmed = result.is_ok();
            self.events.push_back(Event::SignOutResult(result));
            if confirmed {
                self.remove_drafts_after_logout();
            }
        }
        self.auth = AuthStage::Closed;
        self.events.push_back(Event::Auth(AuthStage::Closed));
    }
}
