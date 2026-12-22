# Changelog

Notable changes in each version. Format:
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), versions:
[SemVer](https://semver.org/).

To release: move the content of "Unreleased" under a
`## [x.y.z] - YYYY-MM-DD` heading, set the same version in `Cargo.toml`,
then push the `vx.y.z` tag. The GitHub release reuses that section.

## [Unreleased]

### Added
- Click the picture in a profile card to see it full size.

### Changed
- The message box grows with long texts, up to about 40% of the window.

### Fixed
- After pasting a long text, the cursor and the end of the text stay in sight.
- The notification of a webhook (GitLab…) names the webhook, not whoever
  set it up, and shows what its attachment says instead of nothing.
- A member can no longer pass for someone else by writing a webhook's name
  on a message of their own, and Linux notifications show markup as text.

## [0.8.0] - 2026-12-15

### Added

- The viewer goes through all the pictures of a message: arrows, the left
  and right keys, and a strip of thumbnails under the picture.

### Fixed

- A click on a notification opens the message itself: a reply in its
  thread, any other message shown in its channel. It only opened the
  channel, where a reply in a followed thread is not shown.
- Emojis under the names Mattermost gives them, such as
  `:smiling_face_with_3_hearts:`, `:flag-fr:` or `:man-woman-boy:`, were
  shown as text. The picker and reactions now use these names too, so the
  web app shows the same emoji.
- On Windows, the demo and development builds no longer take over the Start
  menu shortcut, so a pinned Matterfew no longer opens one of them.
- A picture written in a message (`![alt](address)`), such as a GIF from a
  GIF picker, was not shown.
- `serde_json` is updated to 1.0.157, past three security advisories
  (RUSTSEC-2026-0649, 0650 and 0659).

### Security

- A picture address in a message, a link preview or a webhook attachment can
  no longer make the app call a service on your own machine, whether by
  number, by a name that resolves to it or through a redirect.

## [0.7.0] - 2026-12-06

### Added

- A plus button at the top of the list of members adds someone to the
  channel.
- A right click on a message opens its menu, the one behind its "more"
  button. A link or an image under the pointer keeps its own menu.

### Changed

- The colour behind your own messages, a mention or a hovered message runs
  from one edge of the pane to the other, instead of stopping short of both.
- A direct message no longer shows the other person's profile in a panel on
  its right: the profile opens from their name in the header.
- Channels with unread messages are set in bold in the sidebar.
- Team icons are larger and fill their tile, the open team wears a ring in
  the accent colour, and logos are no longer jagged.
- Plus buttons (teams, sidebar, direct messages, members, bookmarks) share
  one quieter look: a faint plus, with no tile behind it until hovered.
- "Go to a channel" finds a person by first name, last name or nickname as
  well as by username, and shows their name beside a username.
- Suggestions after an at sign show the person's name beside their
  username; those of the search field find a person by any of their names.

### Fixed

- Webhook notifications whose attachment has no fields came out blank, with
  only their time: the server writes such an empty list as `null`.
- Animated GIFs play: attached ones (shown from the file itself, the
  server's preview being a still frame), in the image viewer and in link
  previews.
- The image viewer no longer lets white specks through from behind it, at
  the corners of images and of the "New messages" notice.

## [0.6.0] - 2026-11-30

### Added

- Right-click an attached image to copy it or save it; the viewer has a
  copy button too. On Linux, copying an image needs a Wayland session.
- Several servers: a plus button under the teams joins a team or adds a
  server. A click on a server shows it, without signing out of the others;
  a right click signs out of it.

### Changed

- System messages (someone joined or left, a header changed) are a light
  line in the manner of notifications, without avatar or name.
- The team bar is always shown, even with a single team.
- Editing a message puts the caret at the end of its text instead of the
  start.
- The window's title bar takes the colours of the Mattermost theme: the
  native bar is coloured on Windows 11 (light or dark on Windows 10), and
  macOS gets a bar drawn in the theme with the traffic lights over it.

### Fixed

- A person writing right after a webhook set up under their own account is
  named again, instead of running on from the webhook's messages.
- macOS: the application is signed (ad hoc), so that a downloaded copy is no
  longer reported as "damaged" on Apple Silicon. It still has to be allowed
  once in System Settings > Privacy & Security.
- A link to a channel you have not joined offers to join it, instead of
  opening it without a name and out of the list.
- Emojis are drawn at the size they are shown at: their curves no longer come
  out jagged, which a dark theme made obvious.
- The channel name in the header is no longer cut short next to the search
  field: the field narrows first, and becomes a magnifier button when the
  column is too narrow for it.
- The Links tab of the files panel goes back through the last 1,000 messages
  of the channel instead of only those on screen, and "Older links" goes
  further.

## [0.5.0] - 2026-11-26

### Changed

- New typography, the same on every desktop: Nunito Sans for text and
  Bricolage Grotesque for titles, both embedded.
- Four text sizes instead of fifteen (12, 13, 15 and 18), with messages set
  at 15 on a 22 line.
- A flatter, more typographic look: every panel shares one surface, the
  channel's name is set large, days are headings, the composer has no box.
  The sidebar colours of the Mattermost theme are no longer used.
- Each channel lights the top of its conversation with its own colour.
- Channel icons are a symbol (public, private, group) on a light tint of the
  channel's colour, instead of initials on a saturated gradient.
- MCP server: it gives its own name, marks its tools read-only, and lists
  50 channels at a time, with a filter by name.

### Fixed

- Webhook messages (GitLab…) show the integration's icon instead of the
  picture of whoever created the webhook.
- In a run of notifications, the first one no longer stands further from the
  next than the others do.
- Titles of issue and pull request notifications line up, whatever the label
  before them.
- The channel list follows what happens elsewhere at once, instead of after a
  restart: a channel you are added to or removed from, one that is archived,
  restored or made private, a conversation someone starts with you.

## [0.4.0] - 2026-11-25

### Added

- Redesigned message box: a rounded card with only "+" (attach, mention,
  formatting bar, preview, Markdown help), emoji and a round send button
  that lights up when there is something to send; formatting appears above
  selected text.
- Spelling suggestions and "Add to dictionary" show in a small bubble when
  the cursor is on an underlined word, instead of a bar in the message box.
- The Unreads section of the sidebar can be collapsed, like a category.
- Linux: text selected with the mouse is pasted by a middle click, in the
  message box and the search field too.
- Clicking the time of a message shows it in context, as in the web client:
  from a thread, in the channel; a reply in the channel opens its thread.
- Right-clicking a link offers to copy or open it.
- Pasting a web address over selected text turns it into a Markdown link.
- Spell checking accepts English words as well as the interface language,
  and suggests corrections from both.
- Spell checking on Linux and macOS, with the system Hunspell dictionaries
  or the bundled French and English ones (LibreOffice, MPL 2.0 / SCOWL).
- A sent message shows at once, faded until the server confirms it; if
  sending fails, the reason and Retry / Edit / Discard appear under it.
- Dragging files over the channel or a thread shows where to drop them.
- MCP server (beta, read-only, off by default): an assistant such as Claude
  Code can search and read messages through Matterfew. Turn it on in
  Settings > Advanced.

### Fixed

- Linux: notifications of a read channel are now really closed (GNOME only
  lets the connection that sent a notification close it).
- Flatpak: the launcher badge count was dropped by the sandbox.
- Linux (Wayland): clicking a notification brings the window forward.
- The profile beside a direct message lines up with the channel header.
- A server error shown at startup now clears once the connection is back.
- A right click on a link no longer opens it.
- Spelling marks from a previous text (sent message, other channel's draft)
  no longer linger in the message box.
- Windows spell checking no longer flags hyphenated words whose parts are
  correct ("dites-moi").
- macOS: formatting shortcuts use Cmd (⌘B, ⌘I…) instead of Ctrl, and the
  tooltips say so.
- Spell checking waits for a pause in typing instead of underlining words
  still being typed; errors already marked stay in place meanwhile.
- Shift+Enter inserted a line break and then sent the message; it now only
  goes to the next line. Alt+Enter goes to the next line too, and
  Ctrl+Enter closes an open code block before sending, as in the web client.
- Flatpak: files dragged from the home folder can be attached (the app now
  has read-only access to it; flatpak asks to confirm this on update). A
  dropped file still out of reach shows a message pointing to the paperclip.
- No more "server not responding" error for a quiet connection or after the
  computer wakes up; a dropped connection only shows the offline banner
  while it reconnects.
- Scrolling down with the mouse wheel when already at the bottom of a long
  channel no longer shows the button to jump to new messages.

## [0.3.0] - 2026-11-24

### Added

- Mouse back and forward buttons move through the channel history.
- Clicking the text of a message opens its thread, unless "Click to open
  threads" is turned off in the display settings.
- With threads shown in the channel, replies sit on a panel along a thread
  line, and a run of replies away from its thread starts with the message
  it answers.

### Changed

- Own messages keep their tint but no longer have a vertical bar, which now
  only marks threads.
- Bot notifications show their time right after the title.
- GitHub issue and pull request notifications are a single muted line where
  only the title stands out.
- The "Threads" entry of the sidebar only shows with collapsed threads, as
  in the web client.

### Fixed

- Enter in the server field of the login screen starts the login.
- Direct and group messages closed in another client, or never opened, no
  longer show in the sidebar.
- `diff` and `patch` code blocks had no colours.
- Quoted message previews keep their Markdown formatting.
- Linux: bold text and unread channels were not bold when the system font is
  a variable font (Ubuntu Sans, Cantarell).
- Linux: notifications of a channel are closed once it is read, so the
  launcher badge no longer lingers.
- Bot messages other than GitHub or GitLab notifications no longer get a
  colour guessed from their wording.
- Channels read or marked unread in another client (web, mobile) now update here.
- Some emoji names (`:unicorn_face:`, `:male-teacher:`) showed as text.
- Linux: the launcher badge follows server events instead of redraws, and the
  urgency hint no longer resets its count.

## [0.2.1] - 2026-11-23

### Added

- Settings window: notifications (with a choice of sounds), display,
  sidebar and advanced options.
- Keywords highlighted in messages, like mentions.
- Do not disturb with a duration.
- Sidebar filter for unread channels only.
- Close a direct or group message.
- Join and leave teams, edit team settings.
- File uploads: progress, cancel, server limits shown before sending.
- Message length counter and limit.
- Formatting help in the composer.
- Right panel can be widened.
- Rich editor (beta): formatting shown while typing.
- Syntax highlighting in code blocks.
- Automatic updates: signed download and restart for the Windows installer,
  the macOS app and the AppImage; flatpak repository on GitHub Pages; a
  notice with a link for snap and .deb.

### Fixed

- Snap: crash at startup on AMD GPUs; login page that did not load.
- Linux: "Log in via Mattermost" failed under Wayland.
- Linux: no title bar under GNOME on Wayland.
- Flatpak: built on the GNOME 51 runtime (47 reached end of life).

## [0.2.0] - 2026-11-22

### Added

- Server links and `~channel` open in the app.
- Paste images and files into a message.
- New direct and group messages; browse public and archived channels.
- Threads: follow or unfollow, team-wide Threads view.
- Custom status, message reminders, forwarding.
- Per-channel notification preferences.
- Channel settings, bookmarks and member roles; rename and delete categories.
- Search in a channel's files and links; PDF preview.
- Retry, edit or discard a message that failed to send.
- Confirmation before @channel, @all and @here; add a mentioned person to
  the channel.
- Direct messages: warning when the other person is away or in do not
  disturb.
- Recent emojis, "who reacted" tooltips, new message toasts.
- Banner when the connection to the server is lost.
- More keyboard shortcuts (list with Ctrl+/ or F1); send with Ctrl+Enter
  when the server preference asks for it.
- Accessibility: screen reader labels, F6 to move between input areas.

### Changed

- The app is now called **Matterfew** (`orthagh/matterfew`); settings, cache
  and sign-in saved under the old name are picked up on first launch.
- Sidebar and status menu polish.

## [0.1.0] - 2026-11-21

First public release.

### Added

- Sign-in through the server page (GitLab, password, two-factor
  authentication), by email or by token, stored in the system keyring.
- Mattermost-style sidebar: categories, sorting, unreads, favorites, mute,
  drag and drop; create channels and invite people.
- Messages: Markdown, emojis, reactions, threads, pinned and saved messages,
  attachments, link previews, integrations.
- Search with filters and history, recent mentions, Ctrl+K switcher.
- Profile and team cards, channel info panel, member list.
- Composer: formatting, preview, autocomplete (people, channels, emojis,
  slash commands).
- Server theme and a layout that adapts to narrow windows.
- Windows: notifications, taskbar badge, tray icon, single instance, spell
  check.
- Local message cache and a WebSocket that catches up after a disconnect.
- Interface in English, French and Brazilian Portuguese (`MM_LANG` forces
  one).
- Installers for Windows, macOS and Linux (snap and flatpak).
