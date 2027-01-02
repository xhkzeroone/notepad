# Notepad (w11notepad)

Windows 11 style Notepad for Linux (KDE Plasma first), built on `w11ui` + egui.

- **Huge files, no waiting**: a 100 MB log with a million lines opens in about 0.3 s, and a key
  typed in it takes 2–3 ms: only the lines on screen are laid out, and typing never waits for
  the rest of the file. See [Large files](#large-files).
- **Minimap** (View › Minimap), syntax colors for the common languages, **Compare** two tabs, a
  tab with its saved file or with the clipboard (like a git diff), **highlight** the word under
  the cursor and mark words in five colors.
- Never asks "Save changes?": the session keeps everything, also unsaved text.

| Tabs, unsaved dot, status bar | Find and replace (Ctrl+H) |
|---|---|
| ![Notepad with three tabs](docs/screenshots/tabs.png) | ![Find and replace](docs/screenshots/find.png) |

```sh
git clone --recursive https://github.com/xhkzeroone/notepad.git   # w11ui is a submodule
cd notepad
cargo run --release -- file.txt other.log   # open files
./install.sh                                # install for this user + default app for text files
```

In an existing clone, `git submodule update --init` fetches `w11ui/`.

## Session: never asks "Save changes?"
Works like Notepad++'s *session snapshot and periodic backup*:

- Every window has its own folder `~/.local/share/w11notepad/session/<window id>/`, locked
  with `flock` while it runs, holding `session.json` and one backup per unsaved tab, named
  `name.ext@yyyy-mm-dd_hhmmss` (Untitled tabs: `Untitled@…`). Files are written to a temp file
  and renamed.
- Backups are written on a background thread every 7 s when something changed
  (`backup_interval` in `~/.config/w11notepad/settings.json`), when a tab is closed and when the
  window closes. Closing a tab or the window never asks anything; Ctrl+S writes the real file.
- Starting Notepad takes over every session folder no running window holds (closed or crashed
  windows), so all their tabs come back: text, file, cursor, scroll position, the unsaved dot.
  "New window" starts empty and leaves other sessions alone.
- If a file was changed by another program after its unsaved copy was kept, the restored tab
  shows a bar: *Reload from disk* / *Keep my version*.
- File › Reopen closed tab (Ctrl+Shift+T) brings closed tabs back (last 25, also after restart).

## Live tile

On the [wdock](https://github.com/xhkzeroone/wdock) Start screen: the first lines of the last
three tabs (the active tab of the window used last first), unsaved text included, read from the
session folders; the badge counts the tabs not saved. `w11notepad --tile` writes it; the dock runs
it every half hour (`X-W11-Tile`), a window writes it after saving its session (at most every 30 s).

## Input methods
Uses `w11ui::textinput` (text-input-v3 with surrounding text, `delete_surrounding_text` and
v2 `preedit_hint`), so fcitx5/ibus in surrounding-text mode can fix already typed text, and
preedit is drawn the way the input method asks (no hint = plain text, no underline).

## Large files
Logs and dumps of hundreds of MB open in a fraction of a second and stay smooth to scroll and
type in. Typing always comes first:

- **Only what is on screen is laid out.** Files over 64 KB are edited through a window of about
  800 lines around the view; room is left for the rest, so the scroll bar and the minimap still
  cover the whole file, and the window moves as you scroll (only the text between the old and the
  new place is walked, never the whole file).
- **Typing never waits for the rest of the file.** In a file over 8 MB, what you type stays in the
  window and goes into the document once typing pauses for a second, or at once before anything
  else could read it (a shortcut, the mouse, a menu, another tab, saving, closing).
- **Fast counting.** A UTF-8 file becomes the text without a copy; lines are counted with `memchr`
  and characters 8 bytes at a time, so the status bar, Go to line and the minimap stay instant.
- Notepad's own undo history (the editor's would be lost each time the window moves), and backups
  of a large tab at most every 30 s.

Measured here:

| File | Open (first frame) | One key typed |
|---|---|---|
| 100 MB log, 1 million lines | ~0.3 s | 2–3 ms |
| 50 MB Rust source (syntax colors) | | 5–10 ms |
| 5 MB log | instant | 3–5 ms |

## License
Copyright (C) 2026 hong.kim

This program is free software: you can redistribute it and/or modify it under the terms of the
GNU General Public License as published by the Free Software Foundation, either version 3 of the
License, or (at your option) any later version. See [LICENSE](LICENSE).
