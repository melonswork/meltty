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
| ctrl+shift+c / ctrl+shift+v | copy / paste |
| ctrl+shift+f | find |
| ctrl+shift+arrows | resize pane |
| ctrl+shift+n / ctrl+shift+p, ctrl+tab / ctrl+shift+tab | next / previous pane |
| ctrl+pagedown / ctrl+pageup | next / previous tab |
| ctrl+shift+pagedown / ctrl+shift+pageup | move tab right / left |
| ctrl+plus / ctrl+minus / ctrl+0 | font size up / down / reset |
| shift+pageup / shift+pagedown | scroll a page |
| ctrl+shift+g | reset and clear |
| f11 | fullscreen |

## Linux only

Terminator's pane focus, plus keys for what macOS binds to Command:
tabs by number as in GNOME Terminal and Konsole, the rest on
ctrl+shift letters Terminator leaves free (prompt jumps go to
alt+shift+up/down, as ctrl+shift+up/down resize panes). Quit has no
key: closing the last window quits, and ctrl+shift+q closes a window as
in Terminator. Find next/previous are Enter/Shift+Enter in the search
bar.

| Keys | Action |
| --- | --- |
| alt+arrows | focus pane in that direction (Terminator) |
| ctrl+shift+space | copy mode (vi-style keyboard selection) |
| ctrl+shift+h | paste history |
| alt+1 … alt+9 | go to tab n |
| alt+shift+up / alt+shift+down | jump to previous / next prompt |
| ctrl+shift+a | select and copy the output of the last command |
| ctrl+shift+k | clear scrollback |
| ctrl+shift+b | toggle broadcast input to all panes in tab |
| ctrl+shift+, | open config file |

## macOS only: natural text editing + iTerm2 conventions

On macOS alt+arrows belong to text navigation, so pane focus moves to
cmd+alt+arrows (iTerm2).

| Keys | Action |
| --- | --- |
| cmd+left / cmd+right | send `^A` / `^E` (line start / end) |
| alt+left / alt+right | send `ESC b` / `ESC f` (word back / forward) |
| alt+backspace | send `ESC DEL` (delete word back) |
| cmd+backspace | send `^U` (delete to line start) |
| alt+delete | send `ESC d` (delete word forward) |
| cmd+c / cmd+v | copy / paste |
| cmd+t / cmd+n | new tab / new window |
| cmd+w | close pane |
| cmd+d / cmd+shift+d | split right / split down |
| cmd+alt+arrows | focus pane in that direction |
| cmd+[ / cmd+] | previous / next pane |
| cmd+shift+[ / cmd+shift+] | previous / next tab |
| cmd+1 … cmd+9 | go to tab n |
| cmd+shift+enter | toggle zoom |
| cmd+ctrl+arrows | resize pane |
| cmd+f, cmd+g, cmd+shift+g | find, next, previous |
| cmd+k | clear scrollback |
| cmd+plus / cmd+minus / cmd+0 | font size |
| cmd+shift+up / cmd+shift+down | jump to previous / next prompt |
| cmd+shift+a | select and copy the output of the last command (iTerm2) |
| cmd+shift+c | copy mode (vi-style keyboard selection, iTerm2) |
| cmd+shift+h | paste history (iTerm2) |
| cmd+alt+i | toggle broadcast input to all panes in tab |
| cmd+ctrl+f | fullscreen |
| cmd+, | open config file |
| cmd+q | quit |

`macos.option_as_alt` defaults to `"none"` so Option keeps producing
characters (important for layouts such as Polish Pro that type letters with
Option); the arrow/backspace bindings above work regardless.
