# HANDOFF.md

For whoever continues. Read this, then `README.md`, `.roadmap.md`, and
`GOTCHAS.md` before writing code.

## Where things stand (2026-12-30)

- **Branches:** `terminal-complete`, started from `terminal-basics`, is what's
  offered for `main`. `terminal-extras` goes on from it with pictures, the
  drop-down window, the tray icon, fenced-in plugins, and settings and
  history in the text version. None is on `main`. A push to `main` publishes to the alpha channel by itself, so
  it waits for the owner's OK. Branches are named after the task.
- **Done:** the owner asked for the whole roadmap and for Zohara's own window
  buttons. `.roadmap.md` lists what's in and what's left.
- **Checked:** `cargo test --workspace` and clippy without warnings; the SSH
  tests against a local `sshd`, jump hosts included; both front ends opened
  and used on a virtual screen.
- **Not checked:** anything on a real computer (see the roadmap's first item).

## Decisions worth knowing

- **Ctrl+Shift+P opens the palette**, not Ctrl+P: plain Ctrl keys belong to
  the shell.
- **The typed line is tracked, and read off the screen when tracking can't be
  trusted** (history, completion, moving the cursor). If neither works, the
  app asks rather than guesses. Don't add a way to press Enter around
  `App::handle_key` / `App::type_command`.
- **Pages never run changes.** They return a `Do`, and the window types the
  command where the user can see it.
- **The window runs the system's `ssh`**, so the user's own settings, keys and
  agent work. `ut-plugin-ssh`'s client is for features that need a library.
- **Every text in the window is in `ut-gui/src/words.txt`** in three languages;
  a test fails when one is missing. The Urdu and Arabic haven't been read by
  a native reader yet.
- **PTYs are close-on-exec and opened under a lock.** Without that a shell
  inherits another pane's terminal and closing one never ends.

## Working here

- Commits are by `Zohaib Baig <zohaibbaig144@gmail.com>` only, no co-author
  lines. Check `git config user.name` in a fresh clone.
- Build it for real and test it against the real thing: a shell, a server, a
  rendered picture. Look at the pictures.
- Before committing: `cargo test --workspace`, `cargo clippy --workspace
  --all-targets -- -D warnings`, and for the window
  `scripts/screenshots.sh`.
- CI: "Test" runs those three, "Test build" makes an Arch package to download
  from the run.
