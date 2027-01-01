# Functional parity checklist

The reference is Telegram Desktop 7.6.0 and TDLib 1.8.73 (or a later explicitly
qualified version). Current backend baseline is TDLib 1.8.66; its native
pre-authorization lifecycle and offline formatted-text schema roundtrip were
checked. A domain is done only with a real control, an actual backend outcome,
and reproducible acceptance evidence. A supported TDLib
method alone is not an implemented feature.

| Domain | Acceptance target |
|---|---|
| Account/session | Phone/QR/2FA/email states, account recovery, reconnect, logout, account switching, expiration and private session storage |
| Daily messaging | Main/archive/folders (reviewed native archive settings), pins, unread and read receipts, search, history pagination, forum topics/comments, reply/edit/delete/forward, drafts, UTF-16 entities, typing, bounded timed mute/unmute/default (current native readback; authenticated NOT_RUN) |
| Media | Photo/video/file/album, upload and download, progress/cancel, audio and voice/video notes, stickers/GIF, reactions, polls, location; local playback and permission checks |
| Community | Contacts, profile, group/channel management, topics, invites, permissions, admin rights, scheduled and silent posts |
| Desktop integration | Notifications, settings, privacy and blocked users, active sessions, shortcut/navigation/accessibility, theme, export |
| Advanced | Stories, bots/inline actions, isolated Mini Apps, sponsored messages per API terms, supported payments/Stars/gifts/Premium/Business |
| Calls | Personal/group calling and media transport, device selection, permissions and screen sharing (TDLib signaling is not a media engine; separate tgcalls integration and device tests required) |

Ordinary in-chat search supports explicit native photo, video, document and audio filters, including filter-only browsing.
Selections never submit a search; paging is scoped to the exact filter and query. Secret chats, topic-specific filtering and live account acceptance are not covered.
Jump to date is an explicit current-chat lookup using TDLib’s last message on or before the chosen UTC day; the exact returned ordinary history anchor is verified before scrolling. Secret, protected and topic-specific chats are excluded. Authenticated acceptance remains NOT_RUN.

Integrated slices: account authorization/sign-out, explicitly isolated Test DC
mode and profile storage (authenticated Test DC round trip NOT_RUN), own account and device
settings with verified revocation, reviewed own name/bio edits (correlated TDLib
acknowledgement and current native profile verification), simple primary username creation/replacement
(explicit availability check, separate review and matching native readback; no removal, aliases
or collectibles; authenticated acceptance NOT_RUN), reviewed own static main photo
from one local square JPEG, with metadata-free preview, correlated native upload
acknowledgement and matching changed current self photo ID/full-info (not
pixel proof; authenticated upload NOT_RUN; no fallback/animated edits), reviewed own birthday
setting/replacement (optional year, calendar validation, exact simple native
birthday visibility and current readback) and separately reviewed removal of an
existing own birthday (native null and matching own absence, custom/unavailable
audience permitted for removal only; no privacy edits or authenticated acceptance),
and explicit ordinary-peer static profile-photo history (bounded pages and one
verified local image at a time; authenticated history/download NOT_RUN), and
read-only TDLib local storage estimate /
category and top-10 chat statistics (populated-profile native acceptance
NOT_RUN; no aggregate storage optimization), saved contacts and individually
reviewed contact addition/removal (native membership change, acknowledgment
and matching current contact list/user state; not independent server refresh),
reviewed creation of private basic groups from explicitly selected loaded
contacts, with native roster verification and partial-result reporting
(authenticated creation NOT_RUN), individually reviewed addition of one saved contact to an existing
private basic group (native permission and matching membership readback; no
forwarded history, automatic retry or independent server refresh; authenticated
addition NOT_RUN), bounded read-only group/member and permitted channel subscriber overview
(actual native membership, visibility and roles; no member search, export or
background enumeration), read-only group/channel profile information and
individually reviewed title/description changes by verified ordinary-group
owners or administrators with native change-info permission (matching current
TDLib readback after acknowledgment; no independent server refresh),
archive/folders and reviewed creation of simple private chat folders from
explicitly chosen loaded chats (authenticated creation NOT_RUN), explicitly submitted global message
search of the account’s non-secret chats with optional UTC date bounds, bounded
native pages and exact cross-chat result identity (no public-post or paid search; unsupported topic
anchors open the chat only; authenticated acceptance NOT_RUN), scoped chat
organization, rich text with spoiler-safe previews, explicit text forwarding,
standard emoji reactions, scoped media downloads with exact generation and
actor-owned terminal state (including offscreen completion; cancel ACK is not
termination), explicit local static photo and ordinary non-premium regular WebP
sticker viewing (≤512 KiB and ≤512 px per side; no animated, video, mask, custom
or premium sticker preview), bounded installed regular non-premium static WebP
catalog/review/send using an existing verified complete native remote file ID
and fresh installed-source/free-chat permission (no auto-download or retry).
Eligible contiguous incoming ordinary JPEG photos with the same signed album
ID and typed sender are grouped in loaded history, with individual actions and
no inferred total, hidden media request or group-wide receipt. Authenticated
installed-pack access, sticker delivery and received-album history are NOT_RUN.
View-once, self-destructing, expired and secret media have explicit unavailable
states; generic download, playback and export require verified ordinary media
lifetime. Protected ordinary media remains metadata-only in this client.
Linux no-clobber export of verified received ordinary-chat attachments, explicit local Ogg
Opus voice/audio playback with scoped controls and native
decoder/ALSA null PCM proof (no automatic download or receipts), optional
received ordinary AAC-LC M4A (single track, 8 MiB, two minutes, complete
verified native decode and scoped local controls; sound-device output not
qualified), explicit bounded
voice-note record/review/play/send with fresh recipient/group permission and
private staging only on confirmed Send (currently ordinary text-writable chats;
voice-only groups, physical microphone and authenticated voice delivery not
qualified), optional local H.264 MP4 with silent or supported AAC playback, real native decode,
resampled stereo PCM/audio-master-clock frame scheduling and seek,
ordinary incoming video notes (known file ≤8 MiB, square ≤720 px, ≤10 minutes;
actual local H.264 square/duration validation, circular painted preview, explicit
Play; no automatic download, replay or native viewed update on preview),
prepared outgoing video notes (silent square H.264, ≤640 px, ≤60 seconds,
≤8 MiB; all-frame exterior check, circular first-frame review, separate native
video-note permission, no caption). Camera capture and authenticated delivery
of notes are not qualified. Also supported:
received ordinary GIF-style silent H.264 MP4 animations (known bounded size,
matching native geometry/duration and exact source, explicit local decode/play;
no audio track, autoplay, automatic looping, hidden playback or content-open),
reviewed document, JPEG photo, 2–10 ordered JPEG photo albums (10 MB each,
plain caption on photo one), and optional H.264 MP4 sending (8 MiB, 1280×720,
10 minutes, optional aligned AAC; metadata/sample framing rather than full
decode; digest-matched private staging, fresh media-specific rights,
explicit Send and exact native terminals). Album and video ownership is shared with
ordinary, scheduled, voice, poll and canonical comment sends; active recording
or transfer ownership blocks own-profile mutations. Grouped and keyboard-focusable
ordinary/forum/comment transcripts with loaded-message paging and IME-safe
navigation, normal foreground ordinary-text viewport read receipts
with exact painted body/ancestor viewport geometry (not virtual overdraw),
850 ms uninterrupted stable visibility and revocable per-dispatch authorization.
The native operation cumulatively marks messages through the viewed ID,
including earlier unseen messages, and may affect mentions, reactions and
views. Normal reporting in supported chats has no suppression preference;
settings/modal/search, preedit, inactive/hidden/unfocused, active capture/review
or media transfer, forum/comment and non-text scope do not authorize the
ordinary-text path. Anchored history is excluded unless an explicitly selected
global ordinary result has its exact current native open acknowledgment and
verified history, and earns fresh foreground paint. Exactly reviewed native MarkUnread pins
its current view only; a verified new native OpenChat can clear the marker
through genuinely visible already-read or outgoing server text, following
TDLib 1.8.66's independent marker-clear semantics. Native state remains
awaited, never guessed. Normal inbox reporting stays incoming-only. Reading
checks visible painted geometry with either editor or transcript focus. External occlusion, other
TDLib open-chat effects and actual authenticated
server behavior are not inferred from GPUI paint tests. The contextual outgoing
private read-time action uses TDLib 1.8.66 `can_get_read_date`, a fresh exact
native message and permission recheck, and one explicit `getMessageReadDate`.
Only the authoritative timestamp or typed unavailable/unread/too-old/privacy
result is shown; no read watermark inference, automatic query or privacy
change. Secret chats, bots/service users, unknown peers and nonordinary sources
are excluded. Authenticated acceptance is NOT_RUN.
Ordinary received singleton private bot messages expose native inline keyboard
labels and reviewed standard data callbacks only. Fresh chat, accessible bot
identity/username and exact native message/button source checks precede review
and are repeated after confirmation; the opaque callback bytes remain in the
actor. A single revocable foreground dispatch accepts typed response text/alert
but never opens a returned URL, infers external action success or retries an
ambiguous result. Uncertain responses disable that message's buttons for the
session. Password, games, payment, login, Web App, URL, switch, copy and other
button types, group/inline/forwarded bots, albums and ephemeral messages are
not supported by this path. Authenticated callback and external bot behavior
are NOT_RUN. Other integrated areas:
forum topic browsing and explicit scoped plain-text sending with independent
drafts and exact delivery correlation, opt-in encrypted device-only ordinary
chat/topic draft retention (no automatic cloud publication), explicit ordinary-chat
native plain draft preview and matching re-read before local copy into an
unchanged empty composer without a retained device copy, plus independently
reviewed create-only queue of exact plain local text when the native draft is
empty (native acceptance/readback, not server confirmation or CAS; no known
replacement, send, automatic retry, local clearing or authenticated acceptance;
formatting, replies, media and customized previews excluded), existing
regular/quiz poll voting and
reviewed plain regular/quiz creation and explicit native-permission-reviewed
poll closure with server-authoritative results, three reviewed
simple account privacy policies
(custom rules remain read-only), a reviewed native private-chat read timestamp
privacy setting (separate from normal read and typing behaviour), paginated
main block-list browsing and
explicit per-user/chat unblocking and reviewed contextual ordinary-private-user
blocking with identity recheck and two matching complete server-list scans,
generic desktop message alerts (explicit session-only opt-in; opaque optional v2 action, host NOT_RUN), ordinary-chat
activity and normal rate-limited typing leases revoked at reviewed
person changes, quiz creation, poll stopping and advanced text review. Reviewed
silent and absolute-date ordinary text delivery use the native clock and exact
scoped send owner. The scheduled-message list includes a reviewed timing-only
edit for its own in-memory single-text scheduled receipts; other rows stay
read-only. The exact old and new server-sub-ID/date identity, native edit
permission, clock margin and committed readback are verified. A native schedule
or retime acknowledgment is not recipient delivery or a forced server refresh.
Restored/other-device mutations and send-now are unsupported. Explicit
same-worker singleton scheduled removal is a separate reviewed action, not
ordinary message deletion. The signed TDLib 1.8.66 source resolves only
yet-unsent IDs to persistent ordinary IDs; the exact scheduled server class
uses separate scheduled storage and the `messages.deleteScheduledMessages`
RPC, never the ordinary delete RPC. Native local deletion may precede its
acknowledgment, and an already absent item can produce a no-op Ok. Sedge
requires an exact native acknowledgment and a complete bounded returned
scheduled list lacking the whole stable server sub-ID. This proves the
returned list lacks the item, not that the item never delivered or that the
list was forcibly refreshed from the server. The native scheduled-delete RPC
has no date/revision CAS, and TDLib can persist and replay its own request;
Sedge does not resubmit unknown results. Authenticated removal is NOT_RUN.
Explicit paginated voter results for eligible non-anonymous polls use native
option-specific pages. Authenticated visibility is NOT_RUN. Story-block changes, mass
unblocking, scoped replies and other scoped actions,
and topic read receipts remain unimplemented. Channel comments support verified
canonical discussion linkage, exact roots and scoped history with explicit
refresh and fresh post-specific comment-count permission review. Plain-text
comments require fresh exact source/roots and writable paid-free member proof;
memory-only drafts and delivery are source/thread-scoped. Independent discussion live
subscription is NOT_RUN. The native audio progress indicator has numeric
accessibility and measured light/dark contrast. Ordinary incoming, unlistened,
non-ephemeral, eligible downloaded Ogg Opus voice notes use a separate
actual-playback content-open operation. Native consumed PCM (ALSA delay or
successful drain, not submitted frames or seek position) mints one short,
revocable proof of the exact verified local file and deliberate chat/message
binding; the actor checks the current account, connection, acknowledged open
view and source at physical dispatch. Signed TDLib 1.8.66
`openMessageContent` can clear an exact unread mention and marks listened
content; it does not update the cumulative inbox horizon. Only native
`updateMessageContentOpened` or native message projections change the
listening label. No receipt is produced by download, waveform, unsent voice
review, hidden/obsolete context, already-listened/outgoing/ephemeral media
or playback progress alone. No claimed audible or authenticated delivery;
Received unviewed ordinary video notes use the same exact content-open owner
with a distinct typed witness: explicit Play, native progressing frame (or
consumed PCM clock for AAC), and actual GPUI image paint in the active,
visible, focused note dialog. The native decoded frame and painted witness
share the exact local file, message, scope and one-use revocable binding.
Paused/preload/seek frames, hidden/obsolete context and unpainted frames cannot
earn a proof; native `updateMessageContentOpened` or native message data alone
change the viewed label. The combined received-note and silent-animation
integration adds 12 backend and eight UI/model tests, plus two Mesa cases
(eight inspected wide/compact PNGs). Actual square H.264 decode, circular
paint and hidden revocation validate the silent-note path; native source
identity, exact local proof and typed note binding are checked independently.
The animation path has no audio output or note-opening authority: the real
same-file square worker rejects a note Play binding before movement and an
actual AAC track is rejected, not silently discarded. Explicit Download,
settlement, Play/Pause, source change, hidden-window dismissal and ordinary
rich-edit ownership were tested in native GPUI. A current reviewed text edit
withdraws an unclaimed note proof before physical dispatch, without faking a
viewed status. Actual received-note AAC acceptance, physical scanout/output,
authenticated note/animation downloads and note receipts are NOT_RUN.
Prepared silent outgoing video-note sending is supported with the optional
native-video feature. The decoder examines every frame, rejecting late
nonblack pixels outside the circle as well as unsupported tracks. Explicit
review, exact staged bytes, fresh video-note rights and private-recipient
restrictions precede the native inputMessageVideoNote. The exact pending
file and native terminal must match; unknown results retain their owner.
Camera recording and audible outgoing notes are unsupported; authenticated
upload and delivery remain NOT_RUN. Other ordinary non-note media and scoped
content-open coverage remain pending. Grouped native
transcripts expose list items with sender/time and masked content; tests inspect the GPUI Fast
painted AccessKit tree, not only control snapshots. Host AT-SPI/Orca/Wayland
accessibility is NOT_RUN. The read-only roster exposes exact participant names
and roles in native AccessKit list items; stale or revoked identities disappear
from both visible rows and the semantic tree.
TDLib 1.8.66 text-only channel sponsorship uses native placement and a
revocable foreground/latest-history binding. A complete painted text body
authorizes exactly one sponsored-ID view, with no ordinary read or marker
claim. Reviewed HTTPS buttons have a separate revocable native click.
Nullable native sponsor photo/link-preview pointers may be omitted or null;
required primitives remain strict. Unsupported media, sponsor photos,
spoilers, links/deep links, appearance, reports, anchored history, bot ads,
ordinary-message search ads and fullscreen video ads remain incomplete. Eighteen
backend regressions (including mixed ordinary/marker IDs), six GPUI
interaction tests and one real Mesa case with wide and compact captures
passed in the combined tree. Authenticated ad requests, impressions and
clicks remain NOT_RUN. This is not full compliance with
[Telegram API Terms §3.3](https://core.telegram.org/api/terms) and the
[sponsored-message requirements](https://core.telegram.org/api/sponsored-messages).
Public distribution remains gated on those missing and unqualified flows.

Sponsored public-chat search is separate from ordinary chat and message
results. Only the explicit current Search Telegram → Chats query requests
native getSearchSponsoredChats; no prefetch on typing/forwarding. Its
native sponsored-chat unique IDs are never ordinary chat or message IDs.
The compact uniform native List rows are visibly labeled; complete
foreground paint within the actual clipped viewport authorizes at most
one viewSponsoredChat per native ID. Offscreen or partially painted rows
report nothing. A deliberately selected row enters a full scrollable
disclosure review (native semantic labels); a separate confirmation
requires fresh correlated exact chat identity and native openSponsoredChat
before normal navigation. Revoked scope, expired identity and late or
unknown replies cannot open a hidden chat or website. Seven core and four
actual GPUI tests, including malformed or mismatched native method/target
envelopes, duplicate in-flight owners, partially clipped rows, exact keyboard
review/open behavior, complete metadata beyond the compact preview in the
scrollable review and stale-auth cancellation, pass. Actual Mesa wide
light and compact dark fixtures show sponsored label/title contrast
12.54:1, metadata 5.37:1 and dark review text 14.16:1, primary 7.26:1
at the strongest observed glyph coverage. Actual ad requests, impressions,
clicks and authenticated delivery remain NOT_RUN.

Reviewed editing is scoped to an exact own ordinary server text message.
The six native formatter entities and their UTF-16 ranges round-trip,
including style-only changes. Direct formattedText preserves Cyrillic,
supplementary emoji, decomposed combining marks and literal Markdown
characters without normalization or Markdown conversion; actual valid
nested typed links or unsupported code nesting stay read-only.
Unsupported source entities, active link previews and
unknown/protected/scheduled/thread sources remain read-only.
Native source and edit permission are checked before showing the separate
edit draft and again before explicit Save. Only an exact physically submitted
owner and native completed Message settle the edit; uncertainty remains
locked rather than retried. Reply identity and supported preview options are
preserved. Native reads may be cached and Telegram offers no compare-and-swap
edit; only observed changes and exact native completed responses establish the
local verdict. A reviewed, queued, dispatched or unverified edit blocks local
profile switching. Fourteen actor regressions, four actual GPUI interactions
(including existing message actions and a retired-worker epoch with reused
message/generation/token), and one serial Mesa case (wide/light and compact/dark
captures) passed in the combined tree. Authenticated edits remain NOT_RUN.

Selected quote replies use native inputTextQuote and inputMessageReplyToMessage
for an exact ordinary message in the same chat. The selected UTF-8 byte range
is converted to UTF-16 position and clipped supported source entities, not
matched by substring. Unsupported entities, hidden spoilers, protected
or unknown-lifetime messages, scheduled and topic sources remain unavailable.
Fresh native source, permissions and quote-length grants precede review
and dispatch. A separate reply draft retains the ordinary composer. The
foreground lease blocks a hidden or revoked unwired send; the exact physically
dispatched owner remains correlated until native settlement. Quote and video-note
review/queue/delivery are mutually exclusive. Thirteen focused quote actor tests
and 21 video/note actor tests cover mismatched synthetic envelopes and actual
staged-file cleanup. Two actual quote UI tests, six video upload UI tests and
separate quote/note Mesa renderers pass. The wide/light
and compact/dark review fixtures are byte-identical between focused and full
runs; sampled primary action contrast is 7.58:1 and 9.89:1. Authenticated
quoted replies and note delivery remain NOT_RUN.

The locked reconstructed source cb96f9e with optional native-video and
native-voice passed 604 backend tests (including actual MP4 metadata
inspection, FFmpeg decode, AAC resampling and seek), 265 UI/model tests,
4 offline TDLib 1.8.66 tests,
4 native Opus/ALSA null PCM tests, 1 actual A/V ALSA null PCM test,
1 literal-null capture and synthetic Opus encode/decode/review test,
1 actual GPUI received-voice PCM proof and all 44 serial Mesa llvmpipe fixture
renderers (924 checks, 119 PNGs). The ordinary configuration passed 574
backend and 249 UI/model tests (823 tests), eight separately repeated native
core tests and the actual GPUI received-voice PCM proof. Both native UI
test executables have no unresolved dependencies; the ordinary UI test ELF
has no FFmpeg or native recording dependencies. All-targets checks pass for
ordinary, no-feature, both optional features together and native-voice alone.
The qualified recovered source `57fc934` integrates manually reviewed ordinary
contact cards and static coordinates, a single eligible downloaded-copy removal
and exact desktop notification v2 actions. Send, cache review and physically
submitted delivery/readback have distinct typed owners. Contact/location
uncertainty keeps the send reservation; unresolved cache removal quarantines
only the file and its aliases. A notification cannot displace either review or
pending owner; returning to foreground never automatically opens a deferred
request. No address-book import, phone or map actions, device location, bulk
cache cleanup or forced desktop activation is implemented.

Qualification of this source: both optional features passed 635 backend and
289 GPUI/model tests, 10 local native tests (including signed TDLib pre-auth
and synthetic literal-null media), one actual GPUI null-PCM proof, and 48 serial
software-Mesa renderers (983 checks; 137 PNGs). The default configuration
passed 605 backend and 273 GPUI/model tests, four signed local TDLib tests
and four focused actual Mesa renderers (886 checks; 18 PNGs). Default null
audio tests were not repeated after the optional literal-null library's
sandbox socket warnings. All four all-target feature configurations and
standalone default and both-optional offline production links pass; both
ELFs resolve all declared dependencies. No production executable was launched.
Authenticated sending/removal, actual host notification delivery/activation,
physical devices and real compositor acceptance remain NOT_RUN.

The qualified appearance checkpoint `ab33584` adds a reversible, session-only
100%/125% interface size. It uses Kit's global font and monospace size; its
Root sets the window rem unit used by scalable controls and the existing
45rem layout breakpoint, without overriding display DPI. Two actual GPUI
tests verify rendered radio geometry, painted accessibility selection/focus,
palette reload, the 840px two-to-one-pane transition with draft retention, and
wheel/Tab/arrow restoration at the 420×400 minimum window. The two new
wide-light/compact-dark appearance captures are byte-identical across feature
configurations. Rendered body and supporting text contrast is at least 5.92:1.
The preference is held only in memory; it is not a Telegram or host setting.

Exact optional qualification: 648 core + 296 GPUI/model, four signed TDLib
pre-auth/schema checks, one local Opus decode check and 50 serial Mesa tests
(999 passed; 143 PNGs). Exact default qualification: 618 core + 280 GPUI/model,
the same five native local checks and 43 serial Mesa tests (946 passed;
126 PNGs). All five all-target feature matrices and standalone offline default
and both-optional production links pass with resolved ELF dependencies.
Previously restricted ALSA socket paths were not repeated; PCM qualification
on this checkpoint, actual account and host/device acceptance remain NOT_RUN.
The production binaries were linked and inspected, not launched.

Local profile switching binds the chosen production or Test DC directory
and existing inode (or an exclusively unoccupied slot). Retained read-only
directory handles prevent inode recycling after unlink/recreate; the worker
holds the root descriptor separately from its flock. A new receiver may
start only after actual native Closed, profile lock drop and ACTIVE release.
The current session is closed, not logged out; no migration or automatic
login occurs. Pending native owners, including hidden/ambiguous bot callbacks,
block switching. Old callback text and links never cross worker/session
generations. Tests exercise selected slots, unlink/recreate descriptor
lifetime, actual flock release, stale
switch rejection, and two sequential signed TDLib preauthorization receivers
without parameters or credentials. Two GPUI profile interactions and two
cross-profile bot interactions exercise exact hidden pending/unknown owners,
old worker rejection and manual local selection. One Mesa case captures the
wide and narrow review. Storage identity checks are not protection against a
process with the same user's filesystem access. Real authenticated profile
switching is NOT_RUN.
The bot callback integration adds eight backend regressions, three actual
GPUI interactions and one serial Mesa case (two captures), covering exact
fresh native button/source, distinct confirmation, sticker-owner exclusion,
native open acknowledgement, deactivation/cancellation before dispatch,
post-dispatch settlement, typed alert and ambiguous response lockdown.
The timing-only edit integration adds eleven backend regressions, three
native GPUI interactions and a serial Mesa fixture with wide/compact review
and native calendar captures. Tests cover exact same-worker singleton
provenance, stable native scheduled server sub-ID with old/new date-bearing
message IDs, two native permission and clock checks, nullable pointer
omission without required scalar defaults, independent member/transfer and
receipt scopes, pre-dispatch cancellation, and exact post-ack committed
readback. Unverified outcomes remain reserved without automated retry.
Authenticated timing changes and actual delivery are NOT_RUN.
The combined scheduled-removal integration adds ten backend regressions,
five native GPUI interactions and one actual Mesa renderer (three inspected
wide/compact review and list captures). Tests cover same-worker singleton
provenance, exact scheduled deletion namespace and Saved Messages permissions,
real physical dispatch, bounded complete-list absence, optimistic native
deletion, loss of ownership, rekey/delivery ambiguity, stale global scope,
and shared album/group/ordinary-read-date ownership. Unverified results stay
reserved even under contradictory late UI events. A newly selected outgoing
message needs a fresh one-use read-date offer after the native owner settles;
a hidden query cannot consume it. No authenticated cancellation or delivery
has been performed.
The TDLib 1.8.66 inbound adapter preserves documented omitted nullable
custom pointers as explicit nulls only on known native schema objects and
envelopes after client/request correlation. Required fields are never
defaulted, non-null or malformed values remain unchanged, and outgoing
requests are untouched. The signed generator and an actual offline
synchronous native serializer test confirm omitted custom pointers versus
present required primitives. The combined suites exercise native read,
typing, reaction, poll, block-review and terminal-message paths with both
omitted and explicit nulls while rejecting malformed/required-field
negatives. Authenticated traffic remains NOT_RUN.
The incoming-media integration verifies ordinary static WebP including the
signed nullable premium-animation pointer, actual alpha/geometry decode and
exact download/view ownership, and explicit unavailable states for expiring
or secret content. Revoked lifetimes cannot retain generic local proof or
submit queued download, save, content-open or manual read of the restricted
latest ID. The native worker and actual GPUI control tests require consumed
PCM, not submitted frames, fake positions or seek alone; the renderer confirms
authoritative listened status and light/dark progress contrast. Protected
ordinary media remains metadata-only. Actual account and speaker delivery
remain NOT_RUN. The renderer runs are serial because local player fixtures
share a process-wide media lease; randomized private attachment-fixture names
prevent collisions.

The installed static WebP catalog/send and received JPEG album integration adds
16 backend tests, 12 UI/model tests and two serial Mesa cases (eight inspected
PNG captures). Sticker tests verify physical catalog/pack/permission reads,
bounded local pages, the signed nullable premium-animation pointer, verified
synthetic cache, complete reusable remote file identity, free recipient rights,
prewire cancellation, exact singleton delivery (never album-tagged), and
ordinary read revocation. Reviews use actual metadata or explicitly decoded
cache, not placeholder thumbnails. Received album tests verify signed native
identity, typed sender, loaded partial runs and per-message rows/actions,
restriction on mixed/spoiler/secret/expired/protected/unknown members, and a
loaded page update behind the active sticker review. There is no hidden
query/download/view or receipt; an album-tagged voice cannot authorize a
singleton content-open. Authenticated sticker access/delivery and received
album history remain NOT_RUN.

The combined global-search and photo-album integration adds 22 backend tests,
10 native GPUI interactions and two serial Mesa renderers with desktop/compact
captures. Global search uses only account-owned non-secret chat messages,
explicit server cursors, masked spoilers/protected previews and exact current
result identities. Secret, expiring, unknown-lifecycle and sponsored IDs are
excluded. An explicitly selected ordinary anchor must be returned by current
native history and matching open acknowledgment before fresh normal receipt
paint; previews never authorize read/content-open/typing or sponsor reports.
Search revokes the channel binding; only a new actual latest-history surface
can rebind. Same-view accepted manual unread is preserved. Hidden scheduled-mutation or
album callbacks cannot clear a current query, and scope changes withdraw only
pre-dispatch native media/scheduled-mutation owners. Album tests verify local JPEG bytes and
ordered private stages, current native rights and exact native request shape,
unique pending/final item IDs and group identity, omitted nullable pointers
without scalar defaults, exact ordinary lifetime, partial or unknown outcomes
and no focus or draft theft after navigation. No automatic retry or individual
send fallback. Authenticated global search and photo-album delivery remain
NOT_RUN; mixed/video albums are not implemented.
Normal read/typing fixtures verify exact native painted geometry, no virtual
overdraw or elapsed-without-paint view, revocation on real scroll/focus changes,
no hidden member-modal activity, and fresh same-account native context/lease
after reauthorization. The manual marked-unread same-view/reopen refinement verifies actual reviewed
native wire/ack, stale false snapshots, a new native open generation, and no
optimistic marker update, together with exact real painted outgoing-text
body geometry in both test builds.
Host notification, authenticated typing/read-receipt delivery, actual compositor
occlusion behavior, physical microphone capture,
audible output, real A/V synchronization/display, populated-profile storage
statistics, authenticated Test DC interoperability, authenticated
silent/scheduled delivery, retiming and scheduled removal, authenticated own-profile/poll/contact/comment changes,
authenticated voice/video delivery and received-voice content-open,
authenticated static sticker viewing, installed-pack access/delivery, received
album history, restart recovery of unverified native state, real desktop chooser and
authenticated export permission acceptance remain NOT_RUN. Other media formats
remain pending.
Authenticated member-overview access is NOT_RUN. Integrated tests cover exact
roster permission, scope and late native replies; existing reviewed voice/video
and advanced delivery owners survive a refused member review without cancellation.
The contextual group information and outgoing read-time integration adds 21
backend tests in the optional build (20 ordinary), seven actual GPUI controls,
and two serial Mesa renderers (five PNGs). It verifies current native group
rights, separate title/description review, exact acknowledgment and TDLib
readback, read-date source/permission and typed results, one-use lookup and
expiry. Global search, manual unread, ordinary read/typing, received-content
proof and sponsored bindings remain scoped; rejected group reviews preserve
approved, queued and physically submitted album, voice/video and scheduled
mutation owners. Authenticated group/channel information, group edits and outgoing
read-time requests are NOT_RUN.

Archive behavior uses signed TDLib 1.8.66 get/setArchiveChatListSettings,
with exact three-flag preflight and readback. The unknown-chat gate is read-only;
the dormant folder flag remains unchanged while keeping all unmuted chats
archived. Archive/read-date writes share one native session mutation owner,
including unresolved physical writes, because TDLib merges both into its
server global privacy object. There is no cross-device CAS or Sedge automatic
chat movement; authenticated settings changes remain NOT_RUN.

Read timestamp privacy uses only the signed TDLib 1.8.66
`getReadDatePrivacySettings` / `setReadDatePrivacySettings` methods with the
explicit required `show_read_date` bool. The native setter fetches global
privacy settings and modifies its read-date field; the app never builds a
global privacy RPC or offers a local receipt suppression control. Native
account/connection, review revision, exact physically dispatched request and
fresh current readback must match. Acceptance alone does not establish
success; unknown/conflicting results require explicit refresh, not retry.
Per the signed TL, people allowed to see online status can still see read
dates, and restricting read dates limits reciprocal read-date visibility for
non-Premium users. Both integrated configurations pass eight new actor
checks and three new actual GPUI interactions, including shared Settings
mutation ownership, unknown/stale reviews, actual current readback and
normal native read/typing after a confirmed restrictive read-date fixture.
Five privacy render captures include the compact timestamp review and wide
setting with normal read and typing guidance. Neither authenticated changes
nor cross-client acceptance have been performed.

Verify with unit/transport fixtures first; then a consenting test account and
a second client, including restart, offline/reconnect, pending operation errors,
native GUI and hardware-dependent features. Never claim parity from mocks,
headless checks or API availability alone.

**Distribution/parity gates.** Telegram API Terms §1.4 require expected read and
typing behavior; suppression/ghost preferences are not offered. Native read and
content-view coverage beyond the verified received-voice path (other ordinary
media, topics, comments and channels),
scoped typing/activity, and official sponsored channel messages under §3.3
are remaining release gates, as are the authenticated checks above. This is
not a fully qualified distributable Telegram client yet.

See [TDLib documentation](https://core.telegram.org/tdlib/getting-started),
[Telegram API Terms](https://core.telegram.org/api/terms) and
[Telegram Desktop](https://github.com/telegramdesktop/tdesktop). Public
distribution requires separate review of branding, API credentials and terms.
