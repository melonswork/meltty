# ADR 0005: Default keybindings

Status: accepted

Every binding is an entry in the config's keybinding table and can be
rebound or removed (`"none"`). Defaults:

## Both platforms: Terminator set

| Keys | Action |
| --- | --- |
| ctrl+shift+o | split down (new pane below) |
| ctrl+shift+e | split right (new pane on the right) |
| ctrl+shift+w | close pane |
| ctrl+shift+t | new tab |
| ctrl+shift+i | new window |
| ctrl+shift+q | close window |
| ctrl+shift+x | toggle zoom (maximize pane) |
| ctrl+shift+z | toggle zoom (Terminator's scaled zoom, the font keeps its size) |
| ctrl+shift+c / ctrl+shift+v | copy / paste |
| ctrl+shift+f | find |
| ctrl+shift+arrows | resize pane |
| ctrl+shift+n / ctrl+shift+p | next / previous pane |
| ctrl+pagedown / ctrl+pageup | next / previous tab |
| ctrl+shift+pagedown / ctrl+shift+pageup | move tab right / left |
| shift+pageup / shift+pagedown | scroll a page |
| ctrl+shift+r | reset |
| ctrl+shift+g | reset and clear |
| f11 | fullscreen |

## Linux only

Terminator's pane focus and the rest of its set, plus keys for what
macOS binds to Command: tabs by number on alt+1 … alt+9 as in GNOME
Terminal and Konsole, the others on keys Terminator leaves free. Quit
has no key: closing the last window quits, and ctrl+shift+q closes a
window as in Terminator. Find next/previous are Enter/Shift+Enter in
the search bar.

| Keys | Action |
| --- | --- |
| alt+arrows | focus pane in that direction (Terminator) |
| ctrl+tab / ctrl+shift+tab | next / previous pane (Terminator; on macOS they go through tabs) |
| ctrl+plus or ctrl+= / ctrl+minus / ctrl+0 | font size up / down / reset (Terminator; macOS has them on cmd and leaves these to programs: ctrl+- is undo in readline and Emacs, as in iTerm2 and Terminal.app) |
| super+t | toggle broadcast input to all panes in tab (Terminator's group all in tab) |
| ctrl+alt+a | name the tab (Terminator's edit tab title) |
| ctrl+alt+shift+x | name the pane (Terminator's edit terminal title, ctrl+alt+x, with shift) |
| ctrl+shift+a | select all (GNOME Terminal) |
| shift+insert | paste the primary selection (xterm, VTE) |
| ctrl+shift+k | clear scrollback |
| ctrl+alt+shift+o | open the scrollback in a pager, in a new tab (kitty's show_scrollback; macOS's cmd+shift+o; ctrl+shift+o is split down) |
| ctrl+shift+home / ctrl+shift+end | scroll to top / bottom |
| alt+shift+up / alt+shift+down | jump to previous / next prompt |
| alt+shift+a | select and copy the output of the last command |
| alt+shift+m | set a mark (a stop for the prompt jumps) |
| ctrl+shift+space | copy mode (vi-style keyboard selection) |
| ctrl+shift+j | quick select: hints on what is on the screen, typed to copy, open or paste it (macOS's cmd+shift+j) |
| ctrl+shift+h | paste history |
| ctrl+shift+d | show or hide timestamps (iTerm2's cmd+shift+e is split right here) |
| ctrl+alt+shift+z | undo close (ctrl+shift+z is toggle zoom) |
| ctrl+alt+shift+f | password manager (iTerm2's cmd+alt+f) |
| super+shift+f, ctrl+alt+shift+g | find in all panes (iTerm2's cmd+shift+f, Find Globally) |
| super+p, ctrl+alt+shift+p | command palette (macOS's cmd+p) |
| super+e, ctrl+alt+shift+e | jump to session (macOS's cmd+e) |
| alt+1 … alt+9 | go to tab n (GNOME Terminal, Konsole) |
| ctrl+, | settings window (Zed, VS Code) |
| ctrl+shift+, | open config file |
| menu, shift+f10 | context menu at the cursor or selection (the Menu key; GTK's and Windows' shift+f10) |

Terminator's super+shift+t (ungroup) is not bound: broadcast is one
toggle, so super+t stops it again. Neither are its super+r and
shift+super+r (rotate): the user did not ask for Super there, KDE
Plasma's Spectacle starts and stops a screen recording on Meta+R, and
the ctrl+alt+shift+r twin is GNOME's key for its screencast UI, so
rotating the layout has no Linux key; the command palette has it.
Swapping panes by direction has no Linux key either: Terminator has
none, and GNOME takes the combos it would get (ctrl+alt+shift+arrows
and super+shift+arrows move windows between workspaces); the command
palette has it, and so does swapping it with a pane picked from a list
(`swap_pane_with`, no key on either platform, also in Pane ▸ Swap) or
moving it beside one (`move_pane_to`, also in the Pane menu); the
context menu's Move Pane ▸ has both.
Making the selection the search's query (`use_selection_for_find`,
iTerm2's cmd+e) has no key on either platform: cmd+e jumps to a
session, as the user chose; the Edit menu, the context menu and the
palette have it. Close Other Tabs (`close_other_tabs`) has none
either, as `close_tab` has none on macOS: cmd+w closes the pane
(iTerm2's Close, which takes the tab with its last pane), cmd+shift+w
is Close Window in every macOS app and cmd+alt+w is something else in
each (Safari's Close Other Tabs, Finder's Close All Windows), so no key
is unambiguous; it is in the Shell menu;
nor has Move Tab to New Window (`move_tab_to_new_window`), in the
Window menu; a tab's own menu (a right click on it) has both.
Programs get ctrl+alt+letter as ESC
and the control character (Emacs's C-M-f is forward-sexp in `emacs
-nw`), so new keys do not take them: undo close and the password
manager add shift (ctrl+alt+shift+z, ctrl+alt+shift+f), and so do
naming the pane (Terminator's ctrl+alt+x) and find in all panes' twin,
on g for globally as f is taken (ctrl+alt+shift+g):
the usual
encoding sends those as the same bytes as without shift, so programs
hardly ever bind them, and C-M-f typed without shift still reaches the
program. The command palette is on super+p, Super standing in for
macOS's Command as the user asked, and also follows them
(ctrl+alt+shift+p): GNOME and KDE Plasma switch displays with super+p
and take it before meltty sees it, ctrl+shift+p is Terminator's previous
pane and ctrl+p reaches programs. Jumping to a session follows the
same pattern (super+e, and ctrl+alt+shift+e because KDE Plasma and
Ubuntu open the file manager with super+e), and so does finding in all
panes (super+shift+f, iTerm2's cmd+shift+f as the user asked, and
ctrl+alt+shift+g for desktops that take Super combos).
ctrl+alt+a is Terminator's and stays. Picking a pane's colour
(`pane_color`) has no key on either platform: it is rare, and the
command palette has it; so do opening and saving a named layout
(`open_layout`, `save_layout`), which the Shell menu has too, and
watching a pane for activity or silence (`watch_activity`,
`watch_silence`), also in the Pane menu and the context menu. Prompt jumps sit on alt+shift+arrows,
next to the alt+arrows pane focus, because Terminator's ctrl+shift+arrows
resize panes.

## macOS only: natural text editing + iTerm2 conventions

On macOS alt+arrows belong to text navigation, so pane focus moves to
cmd+alt+arrows (iTerm2), and swapping panes to the same with shift.
Rotating the layout has no key there (Terminator's super+r would be
cmd+r, which other terminals use for other things); the command
palette has it.

| Keys | Action |
| --- | --- |
| cmd+left / cmd+right | line start / end (`line_start`, `line_end`): `^A` / `^E` at a shell, Home / End in full-screen programs |
| alt+left / alt+right | send `ESC b` / `ESC f` (word back / forward) |
| alt+backspace | send `ESC DEL` (delete word back) |
| cmd+backspace | send `^U` (delete to line start) |
| alt+delete | send `ESC d` (delete word forward) |
| cmd+c / cmd+v / cmd+a | copy / paste / select all |
| cmd+t / cmd+n | new tab / new window |
| cmd+w | close pane |
| cmd+d / cmd+shift+d | split right / split down |
| cmd+alt+arrows | focus pane in that direction |
| cmd+[ / cmd+] | previous / next pane |
| cmd+shift+[ / cmd+shift+] | previous / next tab |
| ctrl+tab / ctrl+shift+tab | next / previous tab (Terminal, iTerm2, Safari: every macOS app with tabs) |
| cmd+shift+left / cmd+shift+right | move tab left / right (iTerm2; ctrl+shift+pageup/pagedown need fn on a MacBook) |
| cmd+1 … cmd+9 | go to tab n |
| cmd+shift+enter | toggle zoom |
| cmd+ctrl+arrows | resize pane |
| cmd+alt+shift+arrows | swap the focused pane with its neighbour that way (the focus keys with shift) |
| cmd+f, cmd+g, cmd+shift+g | find, next, previous |
| cmd+shift+f | find in all panes (iTerm2's Find Globally) |
| cmd+k | clear scrollback |
| cmd+shift+o | open the scrollback in a pager, in a new tab (kitty's show_scrollback) |
| cmd+up / cmd+down | scroll a line (iTerm2) |
| cmd+home / cmd+end | scroll to top / bottom (iTerm2) |
| cmd+plus or cmd+= / cmd+minus / cmd+0 | font size |
| cmd+shift+up / cmd+shift+down | jump to previous / next prompt |
| cmd+shift+a | select and copy the output of the last command (iTerm2) |
| cmd+shift+m | set a mark, a stop for the prompt jumps (iTerm2) |
| cmd+shift+c | copy mode (vi-style keyboard selection, iTerm2) |
| cmd+shift+j | quick select: hints on what is on the screen, typed to copy, open or paste it ("jump"; free on both platforms) |
| cmd+shift+h | paste history (iTerm2) |
| cmd+shift+e | show or hide timestamps (iTerm2) |
| cmd+z | undo close of a pane or tab (iTerm2) |
| cmd+alt+f | password manager (iTerm2) |
| cmd+p | command palette |
| cmd+e | jump to session: any pane of any window, the one focused before first |
| cmd+alt+i | toggle broadcast input to all panes in tab |
| cmd+shift+i | name the tab |
| cmd+i | name the pane (iTerm2's Edit Session) |
| cmd+ctrl+f | fullscreen |
| cmd+m | minimize the window |
| cmd+, | settings window (the macOS convention) |
| cmd+alt+, | open config file |
| cmd+h / cmd+alt+h | hide meltty / hide the other apps |
| cmd+q | quit |

Every item of the macOS menu bar (ADR 0008) shows the keys bound to its
action, but AppKit offers a key to the menu bar before the window sees
it, so the menu bar declines every key while a terminal window has the
keyboard: the keybinding table (and the overlays before it) runs it,
once. The exceptions are Settings…, Hide, Hide Others and Quit: without
inherited defaults a combo the table does not mention at all (cmd+,,
cmd+h, cmd+alt+h, cmd+q) stays the menu's, which answers it itself; one
the table binds differently or unbinds is the table's.

The user asked for "cmd+left/right = home/end". At a shell prompt the
line editor (readline, zle, fish) takes `^A` and `^E` for that, as
iTerm2's Natural Text Editing sends them. On the alternate screen
(vim, less, htop, tmux) those bytes mean other things: vim's insert
mode inserts the text typed last on `^A`, less scrolls on `^E`, and
`^A` is a common tmux prefix. So cmd+left and cmd+right are actions
of their own, `line_start` and `line_end`, that send `^A` / `^E` on
the primary screen and the Home / End key on the alternate screen, as
the program's keyboard mode encodes it (`ESC O H` with application
cursor keys, the kitty protocol's press and release); while input is
broadcast each pane gets its own. `{ send_text = "\u0001" }` still
sends `^A` everywhere for whoever wants that. The other text editing
keys send the same on both screens: no word key is common to
full-screen programs (Emacs takes `ESC b` for it, vim's insert mode
leaves on the `ESC`), and cmd+backspace's
`^U` is delete to the start of the line in vim's insert mode as well.

`macos.option_as_alt` defaults to `"none"` so Option keeps producing
characters (important for layouts such as Polish Pro that type letters with
Option); the arrow/backspace and `cmd+alt+…` bindings above work regardless,
because keybindings are matched on the modifiers held (Option included).
Option composes nothing with named keys or with Cmd or Ctrl held, so the
program gets Alt there too; only the keys Option types a character with
lose it.
