# ADR 0008: Menus: context first, one model, native on macOS

Status: accepted

## Context

Two things were asked for: a context menu on right click that does more
than iTerm2's, and menus for finding features and running actions that
have no key bound, with macOS's Help menu.

iTerm2's context menu lists about thirty items whatever was clicked:
new windows and tabs, scp, mail, triggers, annotations, splits, moving
and burying sessions, profiles, and a Terminal State submenu. Most of it
is the menu bar again, and the one item about what was clicked (open the
selection as a URL) is buried. Its Terminal State submenu is the gem: a
program that crashed leaves mouse reporting, bracketed paste or the
kitty keyboard protocol on, and the menu turns them off.

meltty draws everything with wgpu and has no UI framework (ADR 0001).
On macOS, users expect the system's menus: their look, VoiceOver
(meltty has no accessibility tree otherwise), the menu bar and Help's
search field. Linux has no toolkit meltty can ask for a menu without
taking on GTK or Qt.

## Decision

- **The context menu is about what was clicked.** Its first line names
  it: the real target of an OSC 8 link (the text shown can say
  something else, so this is a security matter), a URL, a file that
  exists relative to the pane's directory, a git commit (only inside a
  work tree, found by looking for `.git` upward, never by running git),
  an image, the command block with its exit status and time. Then the
  items for each thing found, the selection, Paste and Paste from
  History, the pane, Terminal State, and the user's own items
  (`[[context_menu.actions]]`: a program and its arguments, with
  placeholders replaced inside one argument each, never through a
  shell). Disabled items stay out unless they teach something.
  Deliberately not there: scp, mail, triggers, annotations, burying,
  editing the session, profiles.
- **One menu model.** `menu/` builds menus as data: entries (an action,
  titled as in the command palette with its keys from the live
  keybindings; a mode to turn off; a context command), headers,
  separators and submenus, checked or disabled. The menu bar is a table
  of nodes (`menu/bar.rs`), so an action added later goes in with one
  line, and a test checks that every action is in some menu. The
  context menu, the macOS menu bar and the Linux menu button are all
  built from it, and all of it is tested without a window.
- **Native on macOS.** The model becomes `NSMenu`s: the context menu
  pops up from the run loop (not inside winit's event handler, so panes
  keep reading their programs and windows keep drawing while AppKit
  tracks the menu modally), and the menu bar replaces winit's, with the
  system's Services, Window and Help menus. Items show the keys bound to
  their actions as key equivalents but never act on them: the menus
  decline key equivalents while a terminal window has the keyboard, so
  a key goes through the keybinding table and the overlays once, as
  always (ADR 0005). Menus are brought up to date as they open, from
  the state the event loop last gave.
- **Drawn on Linux.** meltty draws the menus like the command palette,
  in the theme's colours: keyboard navigation, submenus that flip to
  stay in the window, HiDPI. The unified title row gets a menu button
  that opens the menu bar's menus; a right click on the row's empty
  space too. `MELTTY_DRAWN_MENU=1` shows the drawn menus on macOS, so
  scripted runs and snapshots cover them there.

## Consequences

- Each new action needs a line in `menu/bar.rs` (the test fails
  otherwise) and a title the menus can use.
- macOS's context menu cannot be drawn in a frame PNG: its building is
  tested on the main thread in its own test binary, and scripted runs
  close it after a few seconds.
- With the window manager's title bar on Linux (`window.decorations =
  "full"`, the default) there is no menu button, so the context menu
  ends with Menus ▸ there: one item, last, rather than a menu about
  everything, and the menus can still be found without a key to learn.
- The pane's part of the context menu keeps to what is used most
  (splits, zoom, broadcast, Move Pane ▸ with only the moves that can
  take it somewhere, close) and gathers the rest in Pane ▸ (name,
  colour, watches, rotating, the scrollback in a pager), so it grows
  with what a pane can do without becoming the menu bar again, and a
  click on an empty spot gives a menu no longer than before; a right
  click on a pane's title bar shows just that part, opened out, the
  pane itself first.
- A tab has a menu too, on a right click (macOS's Control-click): the
  actions on the current tab, which the click makes it, with their keys;
  it ends with Menus ▸ where the context menu does.
- The drawn menus have no accessibility tree, like the rest of meltty
  on Linux.
