# mote chat — HTML design

A standalone HTML/CSS/JS design prototype of the `mote chat` client (abus-inspired
acrylic layout, sidebar, multi-session state, activity card, settings and native
window controls). No build step or dependencies: open `index.html` in a browser.

The prototype uses mock data and simulates streaming replies so the layout and
interactions can be reviewed quickly before porting changes back to the Rune
client. The existing Rune client lives in `examples/mote-chat-rune/` and talks to
`examples/http-bridge.js`; this HTML file is design-only for now.

## Interactions

- Click sessions to switch; drafts and transcripts are kept per session.
- New chat / search / rename (double-click or pencil) / delete (two-click confirm).
- Assistant output and tool activity follow OpenCode's session-view code
  (`crates/session-view/src/style/{reasoning,outline}.rs`,
  `tools/{mod,chrome,trigger_inner}.rs`, `turns/{chrome,labels}.rs`,
  `activity/{label,rules}.rs`):
  - `Thinking` / `Thought` disclosure: 28pt trigger, label 13/16 440, shimmer
    while streaming; closed keeps the last bold heading; open hides the heading
    and shows `Thought <duration>`; body is 13/20 muted Markdown inset 12pt;
    disclosure triangle sits 6pt after the label, shown on hover/open.
  - Tool rows: 28pt single-line triggers with muted tool name, bright target
    (shell commands in 13/20 mono), 6pt dot + muted result; running title
    shimmers; group header uses OpenCode's activity grammar
    (`Ran 1 command · Read 1 file, 1 search`) with hover/open triangle and a
    2pt nested rail body.
- Switch sessions or start a new chat while a reply streams: the background turn
  keeps running and updates the sidebar (`Generating…`).
- Copy, Regenerate / Retry / Dismiss, collapsible Activity card.
- Settings is a session in the sidebar: selecting **Settings** (or the titlebar
  gear) opens the OpenCode-style settings shell inside the main column while the
  session list stays visible and **Settings** is highlighted like any session.
  Selecting a chat session, New chat, `Back to chat` or `Esc` returns to chat.
  Pages: Appearance, Chat, API, Connection, About, with working rail search.
- Caption controls simulate minimize / maximize / close.
