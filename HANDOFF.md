# HANDOFF.md

Session handoff notes — written so a fresh session (human or AI) can pick
this up without re-deriving context. If you're compacting/starting a new
conversation, read this file first, then `README.md`, then `ROADMAP.md`,
then `GOTCHAS.md` before writing any code.

## Where things stand right now

- **Branch**: `terminal-basics` (active development branch since
  2026-12-14; it starts from `main`). Branch names follow the task, never
  `claude/...`. Nothing goes to `main` without the owner's OK. The old
  `claude/upbeat-sagan-bfhhua` branch is left as it is.
- **Latest work** (2026-12-14, `terminal-basics`): text re-wraps on
  resize (both windows; the TUI now handles `Event::Resize`), viewable
  scrollback (Shift+PageUp/PageDown, wheel), mouse (focus, select by
  drag/double/triple click, drag pane borders, SGR/X10 reporting to
  programs that ask), copy/paste (Ctrl+Shift+C/V, Ctrl+C copies only
  with a selection, paste sanitized and confirmed when risky, OSC 52
  set-only and off by default), and tabs. Also fixed: the desktop window
  never sent Ctrl+C/Ctrl+X to the shell (egui turns them into
  Copy/Cut events), rows wrapped one character early in the desktop
  window, and uppercase letters weren't tracked by the confirmation gate
  in the TUI.
- **Earlier work** (2026-11-16):
  a security/quality audit of the whole
  repo, followed by four fix commits:
  1. `41c05a2` — confirmation-gate bypasses closed (Ctrl+M/Ctrl+J now
     gated; cancel sends Ctrl+U so the shell line is really erased;
     shell-side edits → `ConfirmingUnknown` instead of analyzing a stale
     line; confirm sends only the Enter keystroke; pane
     `confirmation_threshold` wired) + the TUI fresh-split deadlock fixed
     (panes set non-blocking at both spawn sites).
  2. `5ad8c0d` — ut-safety wrapper recursion (`sh -c`/`eval`/`sudo -u`/
     `env`/`nohup`/`xargs`), new destructive-program rules (tee/cp/mv to
     `/dev/`, truncate, mke2fs/mkswap, docker prune, find -execdir, shred
     of files, non-recursive chmod on system paths), kill -1 false
     positive fixed, lone-CR paste bypass closed (lexer separator +
     paste control-char finding; CRLF stays benign).
  3. `32cf5fd` — `.github/workflows/test.yml`: CI now runs
     `cargo test --workspace` and `clippy -D warnings` (they were never
     run in CI before); newer-clippy warnings swept.
  4. `f00d395` — README updated to match.
- 27 crates, **344+ tests**, all passing, `cargo clippy --workspace
  --all-targets` clean — and now enforced by CI, not just local runs.
- **No PR has been opened.** All work has been pushed directly to the
  branch; the user hasn't asked for a PR yet.

### Audit findings still open (the next fixes, roughly by stakes)

- **TOCTOU in plugin loading** (`ut-plugin-loader`): bytes verified at
  T1, `.so` dlopen'd from the same path at T2.
- **Daemon socket has no auth/permissions design**; `ut-daemon`'s 23
  `lock().unwrap()` calls cascade-fail on a poisoned mutex.
- **Plugin `Permissions.network`/`filesystem_roots`/`elevate_privileges`
  documented but never enforced** in `PluginContext`; plugin keyring has
  no persistence/key-management; plugin panics abort the host (no
  `catch_unwind` across FFI).
- **SSH**: host-key verification opt-in (`Option<&KnownHosts>`) with no
  `~/.ssh/known_hosts` plumbing or TOFU; `SshConfig` derives Debug with
  plaintext passwords/keys; ProxyJump is parse+toast only.
- **Five orphan service crates** (`ut-daemon`, `ut-profile`,
  `ut-history`, `ut-notify`, `ut-search`) have zero dependents: no
  config-file location, no desktop notifications, no search keybinding,
  no history persistence/redaction.
- **Front-end must-haves still open**: dead panes never reaped or
  offered respawn; no search in scrollback. (Mouse, clipboard, scrollback
  view, resize, TUI cursor and tabs were done on `terminal-basics`.)
- `ut-cli` quoting: `rest.join(" ")` destroys quoted args; no --json.

## Git identity note (important, don't lose this)

Partway through this work, the user asked to commit under their own name
instead of Claude's attribution. Current config in this checkout:

```
user.name = Zohaib
user.email = zohaibbaig144@gmail.com
```

This is set via `git config` in the working directory (not global), so it
persists for this checkout but **won't automatically carry over to a
fresh clone/container**. If you're starting a new session against this
repo, check `git config user.name`/`user.email` and, if unset, ask the
user whether they still want commits attributed to them rather than
defaulting to Claude attribution lines.

## How this session worked (so you can match the pattern)

The user has been saying some variant of "keep going, pick the next one"
repeatedly. Each round followed the same shape:

1. Pick the highest-leverage remaining item from `ROADMAP.md` (or propose
   one if the roadmap needs re-prioritizing).
2. Build it for real — no stubs, no "TODO: implement later". If a feature
   needs live infrastructure to prove it works (a shell, a server, a
   display), **set that infrastructure up in this sandbox** (apt-get
   install, spin up a local sshd, install Xvfb) rather than settling for
   "trust me, the code looks right." See `GOTCHAS.md` for the exact
   recipes and the traps hit doing this.
3. Write tests that exercise the real thing, run them, fix what's broken
   (several rounds caught genuine bugs this way — a deadlock, a sort
   tie-break, a verification flag that silently no-opped).
4. Run `cargo test --workspace` and `cargo clippy --workspace --all-targets`
   clean before committing.
5. Update `README.md` (crate tree, a "why" bullet if the feature taught a
   non-obvious lesson, the test count, "what's not here yet").
6. Commit with a detailed message (what was built, how it was verified,
   test counts) under the user's identity, push, confirm local/remote
   `git rev-parse HEAD` match.
7. Report back concisely: what got built, how it was verified (screenshots
   sent via `SendUserFile` for GUI work), what's still missing, and ask
   if they want to keep going.

If the user says "keep going" again, repeat this loop. Don't ask which
item to pick unless the obvious next choice is genuinely ambiguous — the
user has consistently delegated that choice.

## What just happened, in build order (newest first)

1. **SSH dynamic (SOCKS5) forwarding.** `ut-plugin-ssh::forward::
   dynamic_forward` (`ssh -D`) is a local SOCKS5 proxy: each accepted
   connection speaks a minimal SOCKS5 handshake (CONNECT only, no-auth
   only) to say its own destination, then gets tunnelled there via
   `channel_direct_tcpip`, same machinery as `local_forward`. The
   handshake itself runs in blocking mode (bounded by a short timeout)
   rather than through the non-blocking poll loop the rest of forwarding
   uses — documented tradeoff in that module's doc comment (briefly
   stalls other active tunnels during one new connection's handshake;
   fine for a local dev-tool proxy, revisit if ever exposed to untrusted
   connectors). Verified two ways: the SOCKS5 handshake parser has
   direct, no-`sshd`-needed tests (IPv4/domain-name parsing, wrong
   version, unsupported command) that run in the default suite, and the
   full tunnel is verified end-to-end against a real local `sshd` with a
   hand-rolled SOCKS5 client, mirroring the existing `local_forward`/
   `remote_forward` live tests.
2. **Wired `ut-plugin-loader` into `ut-tui::App`.** `App::
   load_plugins_from_dir` scans a directory for `<name>.so` +
   `<name>.manifest.json` pairs, verifies each via `ut-plugin-signing`,
   loads the ones that pass, and actually drives them from then on:
   `notify_plugins_of_command` calls `on_command` right after this app's
   own safety gate forwards a line, and `pump_all` calls `on_output` on
   every raw chunk read from a pane. A plugin still can't execute
   anything — `RunCommand`/`SuggestCommand` are logged to
   `plugin_messages`, never acted on, since dynamic plugins have no
   write-access grant in this version. Verified with a real test: build
   the fixture plugin as a cdylib, sign it, trust the signer, load it
   through `App`, then type a real command and read real shell output
   through `App::handle_key`/`pump_all` and assert the plugin actually
   saw both.
3. **`ut-plugin-loader` + `ut-plugin-loader-fixture`** (earlier round) —
   dynamic plugin loading itself: `load_verified` won't `dlopen` a `.so`
   until its bytes pass `ut-plugin-signing::Keyring::verify`. Deliberately
   *not* a `dyn Plugin` trait object across the dylib boundary (vtable
   layout isn't a stable ABI across toolchains) — instead five
   `extern "C"` functions over an opaque instance pointer and a
   tagged-string wire protocol for `PluginAction`. This was roadmap item
   #1 ("the highest-risk remaining item").
4. **`ut-palette`** — fuzzy command palette (fzf-style scoring), wired
   into `ut-gui` as Ctrl+P. Verified with screenshots showing the overlay
   filtering/ranking results and a `--palette-confirm` flag proving a
   selected action actually dispatches (pane count 1→2).
5. **Workflow export** — `ut-plugin-workflow::export` renders a workflow
   as a Bash/Zsh/Fish/PowerShell script; `text_format` round-trips
   JSON/YAML. Bash/Zsh/Fish generators are verified by actually running
   the generated script through the real interpreter (installed `zsh`
   and `fish` in this sandbox specifically for this).
6. **SFTP + port forwarding** — `ut-plugin-ssh::sftp`/`forward`. Verified
   against a real local `sshd` (upload/download/mkdir/rename/rmdir, and
   both `local_forward`/`remote_forward` tunneling real TCP traffic).
7. **`ut-gui`** — the native windowed GUI (eframe/egui), reusing
   `ut-tui::App` unmodified. Verified with real screenshots under Xvfb
   (Mesa/llvmpipe software rendering, no GPU needed).
8. **Five parallel builds in one round**: `ut-plugin-signing` (ed25519
   manifest signing), `ut-daemon` (the real multiplexer — named sessions
   surviving detach/reattach over a Unix socket), `ut-tui` (the first real
   interactive front end), `ut-plugin-ai`'s `NetworkAssistant`
   (Ollama-backed, network-permission-gated), `ut-plugin-ssh::client`
   (the base SSH client, pre-SFTP/forwarding).
6. Before all of that: the initial architecture restructure into
   `core/services/plugins/app`, and before *that*, the very first
   bootstrap (`ut-ansi`/`ut-grid`/`ut-safety`/`ut-pty` and friends).

Each of these has a detailed commit message with exactly what was built
and how it was verified — `git log` is a legitimate second source of
truth alongside this file and `ROADMAP.md`.

## If you're about to continue this work

- Read `ROADMAP.md`'s "remaining" section and pick the next item, or ask
  the user if they have a preference.
- Follow the pattern above — especially step 2 (real infra, not stubs)
  and step 3 (real tests against the real thing).
- Check `GOTCHAS.md` before writing threading code, PTY code, or anything
  touching `ssh2`/libssh2 — several of those traps are easy to
  reintroduce if you're not aware of them going in.
- Don't re-litigate the architecture (`core → services → plugins → app`,
  one crate per concern) — it's been load-bearing through 25 crates and
  several large features without needing to change.
