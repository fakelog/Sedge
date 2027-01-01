# Sedge

An independent, unofficial Telegram desktop client in Rust. Native UI is built
with GPUI Kit (GPUI Fast backend); Telegram protocol and account state are
handled by the official TDLib JSON API. This project does not use Telegram's
official logo or imply endorsement.

## Development

- Rust 1.101.0; dependencies are pinned by Cargo.lock.
- Linux GPUI development libraries for Wayland/X11, font loading and Vulkan.
- A compatible system TDLib JSON shared library (`libtdjson.so`), minimum
  1.8.66 (native offline lifecycle and formatted-text schema verified).
- Linux local Ogg Opus playback requires system `libopusfile.so.0` and
  `libasound.so.2` with an available default PCM device.
- Your own Telegram API ID and hash, obtainable from <https://my.telegram.org>.
  Enter them in Sedge locally; never commit account/session data or login codes.

```sh
cargo test --locked -p telegram-core
cargo check --locked --all-targets
cargo run --locked --release
```

Optional Linux local video playback and MP4 sending: build with
`cargo run --locked --release --features native-video`. This requires a C
compiler, pkg-config and matching FFmpeg development headers/shared libraries
(libavformat 61, libavcodec 61, libavutil 59, libswscale 8, libswresample 5;
FFmpeg 7.1.5 tested). The default build does not link FFmpeg and disables video
preview and MP4 upload. The bounded subset is one H.264 MP4 video stream (8 MiB,
1280×720, 10 minutes, up to 60 fps), optionally with one aligned mono/stereo
AAC track (16–96 kHz, zero-based timelines within 40 ms of each other).
Unsupported codecs, timelines, or interleaving fail explicitly. Video opens
paused; audible playback requires explicit **Play with sound**, then real ALSA
output and its consumed-sample clock. A missing device is an error, not a
silent fallback. Audio and video share one local playback session.
Received ordinary video notes use the same bounded verified local decoder
(known size ≤8 MiB, square side ≤720 px, duration ≤10 minutes), with an
independent check of their actual encoded dimensions and duration before any
frame or audio output. Open the downloaded note to a paused circular preview;
playback requires an explicit Play action. Unsupported, protected, secret,
ephemeral or malformed notes do not acquire a playback grant.
**Attach → Video note…** accepts a prepared silent H.264 MP4 (up to 8 MiB,
640 × 640, and 60 seconds). Every decoded frame must already be black outside
the circle. Review its real first frame, then choose **Send video note**.
The actor checks fresh video-note permission and the exact staged bytes;
private recipient restrictions are checked before review and confirmation.
No caption, recording, cropping or transcoding is offered. Only exact native
delivery can settle the request; an unknown result is not retried.
Received ordinary GIF-style MP4 animations use a distinct silent-only preview
path: verified local H.264, known bounded size, matching native geometry and
duration, Download then explicit Play, Pause, Seek and Stop. No audio track,
autoplay, loop, hidden playback or content-open report; native GIF and
unsupported formats remain unavailable for preview.
Outgoing MP4 upload uses the same bounded track format, additionally rejecting
rotated or nonsquare geometry. Select one local file, review its actual dimensions,
duration and size, then explicitly send in an ordinary free chat with verified
video-message permission. Metadata and sample framing are inspected without
decoding or playback; SHA-256 and a second native inspection verify the private
staged copy. Upload progress or an ambiguous acknowledgment is not delivery.
No thumbnail, streaming or other outgoing video format is exposed.
Distribution of FFmpeg-linked builds requires review of the selected FFmpeg
configuration's license terms.

Optional Linux voice recording: `cargo run --locked --release --features native-voice`
(or combine with `native-video`). Requires a C compiler, pkg-config, ALSA,
libopus and libogg development headers/shared libraries, and libopusfile for
review playback. The ordinary build explicitly disables recording. The microphone
opens only after verified native voice-message permission and an explicit Record
click within 30 seconds of the permission result (one use); capture is bounded
to 60 seconds of 48 kHz mono PCM. Stop closes the input before encoding, review
and playback stay in memory, and only a separate Send action
stages a private Ogg Opus upload after another native permission check. Cancel,
context/permission loss and capture-window deactivation stop recording; nothing
is sent by recording or listening. Capture and playback share one media lease.
The current entry point is limited to ordinary text-writable chats; voice-only
groups and scoped topic/comment recording are not exposed. A real microphone
requires normal operating-system audio permissions. The application grants no
device access. Distribution must respect the linked native-library licenses.

Sedge creates a private session directory under the user's XDG data directory.
The session directory must not be shared. New profiles use a random 256-bit
TDLib database key in a separate private file and an exclusive profile lock.
An existing profile without its original key is left unchanged; select a fresh
profile instead. The key resides alongside the database and does not protect
against another process with the same filesystem access. Real encrypted database
open after account authorization has not yet been tested; secret chats remain disabled.
Login is explicit; no account is used automatically by tests. Local source-only verification is distinct
from an authenticated multi-device integration test.

For packaging, install the executable as `sedge-desktop`, the desktop entry
under `share/applications/`, and the original SVG icon as
`share/icons/hicolor/scalable/apps/io.github.fakelog.Sedge.svg`.

### Isolated Telegram test DC (manual acceptance)

Start a separate test instance with `cargo run --locked -- --test-dc` (or
`sedge-desktop --test-dc`). The title and persistent Test DC banner identify
the test lane. Production remains the default. Test mode uses separate
`sedge-test-dc` / `sedge-test-dc-profile-N` directories under the XDG data
root and a private identity marker. It does not open or migrate existing
production profiles. Enter authorized test credentials locally, or set only
`TELEGRAM_TEST_API_ID` and `TELEGRAM_TEST_API_HASH`; production variables
are not read in test mode.

For authenticated acceptance, use only consenting test identities and their
authorized credentials. Verify the banner, explicit sign-in, send/receive
between those test identities, reconnect, and sign-out. Confirm production
profiles remain untouched. Do not use production identities, shared public
test accounts, or real personal conversations. The TDLib test-mode parameter,
path isolation and UI are locally tested; authenticated test-DC round trips
are **NOT RUN**.

## Functional qualification

Existing regular and quiz polls display native results and support explicit voting
and permitted changes/retraction. Explicit creation supports plain regular polls and
quizzes with reviewed original correct-option positions and an optional explanation.
Stopping an ordinary-chat poll requires fresh native edit permission, explicit
confirmation and a fresh exact closed-message read after native acknowledgment.
Counts and quiz answers are not inferred from pending or hidden native results.
Unverified closure is not success or a retry instruction. Non-anonymous polls
with native-visible results support an explicit, paginated voter view for one
option. Anonymous polls do not expose voters. Authenticated poll operations and
restart reconciliation have not been qualified.

- Account: phone, code, password, QR and email authorization, registration,
  private profiles and confirmed sign-out. Switch local profile closes only
  the current session and waits for native closure plus lock release; it
  does not log out, copy or delete account data. The review retains read-only
  directory handles so an unlinked inode cannot be silently reused. Open the
  selected profile explicitly afterward. Only one active session per process; pending native
  operations must settle first, and an unverified worker exit requires
  restarting Sedge. Account and Devices settings show
  native identity and session information. Name and bio changes use explicit
  before/after review and require correlated TDLib acceptance and a matching
  current profile reading. Profile editing is unavailable while a recording or
  an explicitly owned attachment transfer remains active. Simple primary username
  creation/replacement has its own availability check, review and matching native
  readback; removal, aliases and collectibles remain unsupported (authenticated
  acceptance NOT_RUN). Own main-photo editing accepts one square JPEG (160–1280
  pixels), previews a metadata-free prepared copy and uploads only after a
  separate confirmation. A correlated native Ok and changed static self photo
  in the current native account/full-info readings are required. The processed
  image is not independently downloaded; authenticated upload NOT_RUN. Birthday
  setting/replacement uses a valid day and month with an optional year, no guessed
  date, and an explicit review of the current simple Telegram birthday audience.
  The exact birthday and visibility rules are checked before sending and after
  native acceptance. Removing an existing birthday is a separate review and
  native null request with exact own absence readback, even when its audience
  is custom or unreadable. Sedge does not change or recheck privacy during
  removal. Reads are current native state, not a forced server refresh.
  Authenticated birthday changes NOT_RUN; phone, public/fallback and animated
  photo editing remain unsupported.
  Another device's session can be revoked explicitly, with a subsequent authoritative session-list check. Privacy
  settings show phone number, last seen/online and profile photo visibility;
  simple policies have reviewed changes, while ordered custom rules are read-only.
  A separate reviewed native account setting controls private-chat read
  timestamps. People allowed to see your online status can still see those
  timestamps; non-Premium users who restrict theirs also lose access to
  others' read timestamps. Normal read check marks and typing are unchanged.
  The exact setting is rechecked before applying it and read again after
  Telegram accepts it; uncertain results require an explicit refresh. Actual
  authenticated privacy changes remain NOT_RUN. Archive settings explicitly load
  and review whether unmuted chats return to the chat list, stay archived only
  when explicitly included/pinned in folders, or all stay archived. Sedge
  preserves the unknown-chat auto-archive/mute flag and the dormant folder bit.
  Archive and read-timestamp writes share one native account-operation owner;
  all archive flags are rechecked and read back. A missing native terminal
  blocks another such write until settlement or session close. This does not
  lock other Telegram sessions, and Sedge does not move chats itself.
  Authenticated archive preference changes are NOT_RUN.
  Blocked settings list the main account block list with paginated human
  identities. Explicitly reviewed unblocking of one user or chat requires two
  complete matching scans of the server list. Chat actions can also block an
  eligible ordinary private user after a separate identity review and the
  same server verification. No optimistic result, automatic retry, spam report,
  history deletion, mass changes or story-block conversion. Blocking groups,
  bots, support/service accounts and the current user is not offered.
- Conversations: main/archive/folders, reviewed creation of simple private folders
  from explicitly chosen loaded chats, server chat, in-chat and cross-chat message search, history,
  live updates, drafts, formatted text, replies, reviewed rich-text edits and scoped
  deletion with refreshed permissions. Chat actions cover archive/unarchive,
  list-specific pins, explicit mark read/unread and per-chat notifications:
  indefinite mute, reviewed 1-hour/8-hour/1-day/1-week mute, explicit unmute,
  and the inherited chat-type default. Complete native setting objects are
  checked before the write and the requested mute state is checked on readback;
  expiration is handled by TDLib, not an application timer. Server sync and
  authenticated acceptance remain NOT_RUN.
  An own ordinary server text message can be edited after two exact native
  source/permission checks. The editor keeps bold, italic, underline, strike,
  code and spoilers in a separate draft with UTF-16 native entity ranges;
  format-only changes are supported. Unsupported existing entities or link
  previews remain read-only instead of losing metadata. The original preview
  policy is preserved. Save needs the exact native completed message; a
  changed or uncertain result is not a success or a client retry. TDLib reads
  may be cached; this is not a server compare-and-swap. Local profile switching
  waits for the exact native edit owner to settle.
  **Quote selection…** opens a separate editor for an eligible ordinary text
  message. Select the exact passage and review a plain-text reply. UTF-16
  position and supported source styles are retained, including repeated or
  supplementary Unicode text. Telegram's quote-length limit, exact source and
  send permission are checked again before dispatch. Protected, hidden,
  unsupported or scoped sources cannot be quoted here. The ordinary draft
  stays untouched; closing the review revokes unwired permission, not a
  physically submitted delivery.
  Normal read receipts are automatic in supported ordinary incoming text chats;
  no setting suppresses them. At least half the exact painted text body must
  remain visible for 850 ms in the active, presented conversation, with ordinary
  composer or transcript focus and stable geometry. The native read-through-ID
  can also read earlier unseen messages and update mentions, reactions and view
  state. A short revocable authorization is checked at physical dispatch;
  hidden/prefetched, stale, search/modal/preedit and capture/transfer states do
  not establish a view. A reviewed native MarkUnread action pins only that
  current view; reopening with a verified new native context can clear the
  marker via actually visible already-read or outgoing server text. Normal
  inbox receipts remain incoming-only. No optimistic marker change. Manual
  mark-read is separate. Topic/comment/channel and other media-content reporting,
  actual compositor occlusion and authenticated native
  delivery remain unqualified or unimplemented as detailed in PARITY.md.
  Message actions offers Read time only for a native-permitted recent own
  outgoing ordinary private message with a known regular person. An explicit
  click rechecks the exact selected message and fresh `can_get_read_date`
  before one `getMessageReadDate`. A native timestamp or explicit unread,
  too-old, privacy or unavailable result is shown; no timestamp is inferred
  from a read marker. No background lookup or privacy change.
  Ordinary received singleton private-bot messages show native inline keyboard
  labels. A standard callback opens an explicit bot/button review; Send to bot
  repeats current native chat, bot and message checks before one callback.
  Response text/alerts are displayed as bot-provided content. Links, password,
  payment, Web App and other button types are unavailable; no URL is opened
  or callback retried automatically. An ambiguous response locks that message's
  buttons for the session. Authenticated bot interactions remain NOT_RUN.
  Explicit text delivery options support
  ordinary and silent sending, and reviewed absolute scheduled dates in
  verified free ordinary chats. Scheduled messages can be browsed. Changing
  the scheduled time is limited to a single ordinary text message actually
  scheduled by this worker, with exact native permission and time review,
  both old and new times safely in the future, and native acknowledgment plus
  exact committed scheduled readback. Restored, other-client, forwarded,
  album, paid and repeating schedules are read-only. Native readback is not a
  forced server refresh or recipient delivery. The same-worker singleton can
  also be explicitly removed with fresh native deletion permission and a safe
  future margin. An actual native acknowledgment and complete returned list
  without the stable scheduled ID do not prove the message never delivered.
  Sedge does not retry unverified actions; TDLib may internally replay its
  persisted scheduled-delete request. Send-now and authenticated scheduling
  changes remain unqualified.
  Global message search uses an explicit query in the account’s non-secret chats,
  an optional inclusive UTC calendar-date range, and native opaque pages (40 per request, up to five pages/200 results); it
  does not search public posts or spend Stars. Result previews and accessibility
  text mask spoilers and protected content. Topics/unsupported anchors explicitly
  open only their chat. Search never automatically opens a chat or reports reads
  or listened content. After deliberate selection, exact acknowledged ordinary
  history and actual foreground paint can resume normal receipts in eligible
  chats. Sponsored IDs and secret, expiring or unknown-lifecycle messages are
  excluded; search suspends channel ads until a real latest-history surface
  returns. Authenticated global search and cross-client acceptance remain NOT_RUN.
- Members: Chat actions opens a read-only group/member or channel subscriber
  overview after checking current native group identity, membership and visibility.
  Basic groups use their native roster; supergroups and permitted channels show
  recent members in explicit pages of up to 40, capped at 200 entries. Channels
  require administrator access; hidden-member lists are labeled as limited to
  visible administrators and bots. No raw IDs, address-book access, member search,
  export, invitations or background enumeration. Native full-info reads can be
  cached by TDLib; this is not an independently refreshed complete directory.
  Participant names and roles use native list accessibility semantics. A member
  review does not cancel an existing voice, video or advanced delivery owner.
- Group info: inspect the native title and description of an eligible group or
  channel. In an ordinary group, current owners and administrators with change
  info rights can review one title or description edit at a time. Confirmation
  rechecks the exact previous information and permission; success requires a
  native acknowledgment and matching correlated readback. Channel and special
  group edits are not offered. TDLib reads may be cached; this is not an
  independent server refresh. Authenticated group changes remain NOT_RUN.
- Appearance: Settings → Appearance offers the default interface size (100%)
  and a larger size (125%) for text and rem-based controls. The current size
  lasts until Sedge closes, respects the compact layout breakpoint and leaves
  the system display scale unchanged. It does not change Telegram settings.
- Drafts: optional device-only retention in Settings → Drafts, off by default.
  New committed ordinary-chat text with supported formatting, and plain topic
  text, are retained in an encrypted, authenticated private file scoped to the
  account, profile and DC.
  A normal close retains it; opting out or confirmed sign-out removes the
  active saved file. Existing memory drafts are saved only after a new edit.
  Replies, edits, attachment captions and all comment drafts are excluded.
  Device retention never automatically publishes drafts to Telegram. In an
  explicitly open ordinary writable private/group chat or Saved Messages,
  **Chat actions → Cloud draft** can review
  current native plain text and copy it into an unchanged empty memory composer
  after a second matching native read, only if no saved device copy exists.
  Reply, formatting, effects, suggested posts, media and customized previews
  are excluded. No cloud draft is set, cleared or automatically consumed by
  this action; ordinary text sends use native `clear_draft: false`, which leaves
  nonlocal text drafts intact under signed TDLib 1.8.66's send path. Sedge does
  not promise independent server refresh, and authenticated acceptance is
  NOT_RUN. When the current native draft is empty, a separate review can queue
  exact supported plain local text for Telegram synchronization without changing
  the composer. Known nonempty drafts are never replaced here; TDLib's cached
  preflight has no server CAS, so an unseen concurrent device draft may still
  be overwritten. The signed setter acknowledges local TDLib state and queues
  asynchronous server saving, not a server acknowledgment. Sedge verifies the
  current native text and does not automatically retry. Authenticated queue
  acceptance is NOT_RUN; replacement and automatic cloud sync are unsupported.
  The key lives with the profile; deletion is not secure erasure of backups
  or encrypted remnants of an interrupted write.
- Forums: verified forum supergroups expose a searchable, paginated topic
  directory and scoped history. Verified open, visible, writable and free
  topics accept explicit plain-text sends. Each topic has a separate draft
  and matching delivery acknowledgment; normal-chat drafts and attachment
  reviews stay separate. Topic replies, other scoped actions and topic
  read receipts are not supported.
- Channel comments: native post-specific permission and reciprocal linked
  discussion verification, exact thread/root history, pagination and explicit
  refresh. Comment counts open a fresh post-specific permission review. Verified
  writable, paid-free discussion groups accept explicit plain-text comments after
  fresh source, roots, permissions and link checks. Each source/thread has a
  separate draft and exact delivery result. Reply, attachment and other scoped
  actions remain unsupported. No extra discussion open/join or read receipt is
  sent. Native updates are applied when received; independent live subscription
  is not qualified.
- Contacts and messages: saved contacts and reviewed single-person removal;
  adding an existing ordinary private-chat user without a phone number or
  phone-sharing exception. A matching native update, acknowledgment and current
  contact list/user state are required; these reads are not a forced server
  reload. No address-book import. New private basic groups support reviewed
  creation with 1–32 explicitly selected loaded contacts and report partial
  native results. In an ordinary available private conversation, Profile photos
  shows explicit pages of up to 10 history entries (at most 50) with one selected
  static file opened at a time from the verified private cache or a bounded
  native download. Personal/public photos are excluded by TDLib; native reads
  can be cached, and animated playback/editing are not supported. Authenticated
  history and photo downloading remain NOT_RUN.
  In a selected basic group, Contacts → Add member reviews
  one loaded saved contact. The native role, invite permission and absence of
  membership are rechecked before a single confirmed addition (zero earlier
  messages requested); successful results require current native group and
  ordinary membership readback. Failed and unverified results are distinct;
  there is no automatic invitation or retry. Native reads are not forced
  server reloads. Contact changes and contextual blocking use
  separate reviews, but only one may be pending at a time. Attach → Contact card
  or Static location accepts manually entered values only, with an exact reviewed
  recipient, a separate Send and fresh native permissions. No address-book import,
  identity lookup, device location, map service or live tracking. Eligible received
  cards and coordinates are plain noninteractive rows. Unknown delivery is not retried.
  Spoiler-safe previews; attributed single-text-message forwarding with explicit
  destination and matched delivery; standard emoji reactions and authoritative counts.
- Media: eight received media types with scoped download/cancel and transfer
  progress. An accepted cancellation is not native termination; the exact
  owned download remains pending until observed inactive or completed, even
  after navigation. Reviewed document (128 MiB) and JPEG photo (10 MB) sending,
  including ordered 2–10 JPEG photo albums (10 MB each, caption on photo one).
  Explicit Review and Send recheck native photo permissions and the exact selected
  bytes before private staging. One native album request owns all item outcomes;
  navigation can withdraw only before physical dispatch. Partial, uncertain or
  mismatched terminal results are not retried or called successful. Incoming
  ordinary JPEG photo albums group only eligible contiguous loaded messages
  with the same native album ID and typed sender. Each photo retains its own
  actions; mixed, protected, expiring and unknown members prevent grouping.
  The label counts loaded photos, not the server's full album. No automatic
  fetching or content-open/read receipt. Mixed/video albums and authenticated
  album acceptance remain unqualified.
  Local viewing of eligible downloaded static photos and ordinary non-premium
  regular WebP stickers (explicit View after verified local download, ≤512 KiB,
  ≤512 pixels on each side, matching native dimensions and real static decode).
  Animated, video, mask, custom emoji and premium stickers have no preview
  action. The installed regular non-premium static WebP sticker picker uses
  explicit pages (up to 128 packs and 256 stickers per pack), native emoji and
  pack metadata, and an optional explicitly opened verified cached image.
  Send requires a reviewed choice, fresh installed-source and ordinary
  free-chat sticker permission, and an existing complete native remote file ID.
  No automatic download, pack installation, draft consumption or retry of an
  unverified delivery. Authenticated installed-pack access and sticker delivery
  remain NOT_RUN.
  Opening a received sticker neither automatically fetches media nor sends a
  read/content-open event. View-once, self-destructing, expired and secret media
  have explicit unavailable states; protected ordinary media is metadata-only.
  Generic local viewing/export require verified ordinary lifetime. Explicit local play,
  pause, seek and stop for downloaded, unprotected single-link Ogg Opus
  voice/audio in ordinary chats (16 MiB, 10 minutes). Playback uses real Opus
  decode and ALSA output, with native null PCM tested. Optional native-video
  also enables received ordinary AAC-LC M4A (single audio stream, 8 MiB, two
  minutes). Explicit Play M4A uses the verified downloaded file, bounded decode
  and the existing local controls. No autoplay, download or listened receipt.
  Sound-device delivery of M4A is not qualified. Optional native-voice
  supports scoped microphone recording, Ogg Opus waveform review, in-memory
  playback, explicit native voice-note sends and correlated transfer/delivery.
  No physical microphone test or authenticated delivery is qualified. Optional
  native-video builds offer local H.264 MP4 with silent or supported AAC playback in
  ordinary chats, using real BGRA/48 kHz stereo PCM decode, audio-master-clock
  frame scheduling, pause and seek. Real A/V playback on ALSA null is tested;
  physical A/V synchronization/display/output, other formats and media
  forwarding remain unqualified. Playback does not fetch files. Verified
  unlistened received Ogg Opus voice messages in supported ordinary views
  report their exact content opening only after native PCM consumption,
  never after a download, seek, waveform display or unsent recording review.
  Received, unviewed ordinary video notes use a separate typed playback
  binding. Only a genuinely advanced native frame after explicit Play,
  actually painted in the active visible focused note dialog, can mint a
  short-lived exact content-open proof. Download, paused preview, seek,
  hidden/obsolete context or an unpainted frame cannot mark viewed. The
  actor revalidates the source and binding at physical native dispatch;
  only native message state or a native content-open update changes the
  displayed listening/viewed status. The operation may clear the exact
  unread mention, but is not a cumulative inbox read. Other media
  content-open coverage, physical display/output and authenticated delivery
  remain pending. Reviewed outgoing MP4 and photo albums share exact chat delivery
  ownership with voice, ordinary/scheduled messages, polls and scoped comments;
  profile changes wait for native media settlement. Authenticated video delivery
  remains unqualified.
  Linux Save as exports eligible received locally verified attachments in
  ordinary chats up to 4 GiB after two current native permission checks,
  without replacing existing files. Requires anonymous temporary files and
  atomic linking; real desktop chooser and authenticated save permission
  acceptance remain NOT_RUN.
- Desktop: native light/dark UI, compact layout, focus-aware navigation and
  IME-safe composer/search actions. Tab reaches the grouped conversation, topic
  or comment transcript; Page Up/Down and Home/End navigate loaded messages
  only while that transcript has focus. Each grouped message has native list
  semantics, sender/time context and spoiler-safe accessible text. Settings → Storage
  reads current TDLib local-usage estimates and a bounded native category/top-10 chat
  breakdown on explicit entry or refresh. The snapshots are independent; no
  optimizer or whole-disk scan is performed. Message actions → Remove download
  reviews one eligible complete received cache file; TDLib owns removal and
  verified absence requires matching native readback and the old file to be gone.
  Messages and separately saved files stay; an unknown copy is quarantined, not
  retried. Populated-profile statistics and authenticated removal are NOT_RUN.
  Session-only opt-in alerts use TDLib notification groups and the Linux portal.
  Only generic text and, where v2 supports it, an opaque one-use Open action leave
  the app; no preview or chat ID. Silent notifications are skipped. A native
  settings-chat ID governs mute (including mention/reply exceptions), separately
  from the conversation opened by an action. A current action may open a known
  chat in safe natural foreground. Inactive or busy actions wait up to 30
  seconds for explicit in-app Open/Dismiss; no forced activation. Host portal
  delivery and activation are NOT_RUN. Ordinary chats show
  native sender activity. Normal typing reports deliberate committed edits in
  the supported ordinary conversation without a suppression setting; draft
  text and restoration are never sent as typing activity. Authenticated typing
  delivery has not been tested.

Channel sponsorship supports text-only native ads with native spacing, sponsor
disclosures and reviewed HTTPS buttons. A full foreground text paint authorizes
a sponsored-ID view, separate from the ordinary read watermark or marker.
The combined suite covers native nullable-pointer JSON, revoked visibility
and click leases, member scopes and reconnect. Explicit Search Telegram → Chats
also requests native sponsored public chats for the same query. Compact
results are distinctly labeled and use a separate native sponsored-ID view
only for a fully painted foreground row. Opening requires a separate full
disclosure review, exact fresh chat identity and native click acceptance.
Typed permits also bind the precise native method and sponsored peer/ID;
a duplicate envelope cannot retire an already submitted owner. No automatic
chat or website opens. Sponsored results in ordinary message
search, ad media, bot and video ads, reports and in-app deep links remain
incomplete. Authenticated
ad requests, impressions and clicks are NOT_RUN; see `PARITY.md` for the
terms and gaps.

The TDLib inbound adapter canonicalizes documented nullable custom pointers
only on recognized native objects after client/request correlation, without
defaulting required data or rewriting requests.

Local qualification of reconstructed source cb96f9e with both optional
native-video and native-voice: 924 checks, including 44 serial Mesa offscreen
renderers (119 PNGs), ten offline native TDLib, Opus, A/V and voice
capture/review tests, and one actual GPUI received-voice PCM proof using
literal ALSA null. The ordinary configuration passes 823 functional tests
plus eight repeated native core tests and the actual GPUI PCM proof. The
ordinary UI test executable does not link FFmpeg or native recording libraries. Both optional features together,
ordinary, no-feature and native-voice alone pass all-targets checks. Native test
windows verify the painted AccessKit tree and normal read/typing behavior,
including actual focused editor/viewport geometry, no hidden member-modal
activity, revocable physical dispatch and fresh native scopes after
reauthorization. The manual-unread fixture preserves the accepted marker in
its original view, then verifies normal reading through actual painted
already-read/outgoing text after a fresh native reopen.
The timing and removal tests verify native singleton ownership, exact
scheduled IDs and permissions, safe clock margins, cancellation before
dispatch, ambiguous outcomes, and painted local/UTC reviews. Shared album,
search, group-info and one-use read-time regressions preserve exact native
owners without hidden callbacks or duplicate writes. Authenticated timing
edits/removal, own-profile changes, login/delivery, real populated storage
statistics, actual chooser behavior, host AT-SPI/Orca, physical microphone
capture and audible/display hardware remain unqualified.
Contextual information tests verify exact group membership and change-info
rights, before/after review, native readback, and fresh outgoing read-time
permission/source with typed result fixtures. Ordinary read/typing, received
content and sponsored binding revoke only the hidden or unwired proofs; existing
reviewed album, video, voice and scheduled mutation owners remain intact. Actual
GPUI controls and five contextual Mesa captures passed. Authenticated member
access, group/channel information, group edits and outgoing read-time requests
remain NOT_RUN.
The incoming-media integration verifies static WebP and alpha rendering,
required native lifetime facts, revocation before download/save/manual read,
and exact received-voice PCM reporting without an optimistic listened label.
Authenticated sticker viewing and received-voice content-open delivery remain
NOT_RUN.
The integrated search/album tests verify explicit opaque pages, fresh ordinary
anchor paint, no hidden native views or sponsored/content reports, exact staged
photo order and individual native delivery owners. Authenticated acceptance
of both slices remains NOT_RUN. See `PARITY.md` for the detailed test breakdown
and acceptance milestones.
