# Talacritty

Talacritty is an experimental Linux fork of [Alacritty](https://github.com/alacritty/alacritty)
with tabs and split panes. It is not an official Alacritty feature or release.

## Build and run

Use the dependencies documented in the upstream [installation guide](../INSTALL.md):

```sh
cargo build --release -p alacritty
./target/release/talacritty
```

The workspace and Rust package names remain unchanged to reduce upstream merge noise.
The application binary is named `talacritty`.

On Arch Linux and CachyOS, run the following from the checkout root after installing
`base-devel`:

```sh
makepkg --syncdeps --check --install --clean
```

The local recipe builds the current checkout, including uncommitted changes. The package
installs `/usr/bin/talacritty`, a desktop launcher, and shell completions alongside Alacritty.
If you previously installed Talacritty with `cargo install --path alacritty`, run
`cargo uninstall --bin talacritty alacritty` after installing the package to keep your shell
from resolving a stale copy. Remove any manually created user launcher that still points to
that Cargo binary so the desktop can use the packaged launcher.

Talacritty reads the existing Alacritty configuration locations and syntax.
The default window title is `Talacritty`. Titles such as `Alacritty@CachyOS` from a shared
config or shell are displayed as `Talacritty@CachyOS` in the window and tabs.
It does not rewrite those files. To keep configurations separate, supply an explicit file:

```sh
./target/release/talacritty --config-file /absolute/path/to/talacritty.toml
```

IPC uses a separate socket directory, filename prefix and `TALACRITTY_SOCKET` environment
variable so `talacritty msg` does not discover an upstream Alacritty instance. The inherited
`ALACRITTY_WINDOW_ID` variable still identifies a native window, not a pane. Existing IPC
configuration applies to all panes in that window. There is no pane-addressed IPC command yet.

## Linux shortcuts

| Shortcut | Action |
| --- | --- |
| Ctrl+Shift+T | Create a tab in the foreground process's working directory |
| Ctrl+Shift+W | Close the focused pane; close the tab when its last pane exits |
| Ctrl+PageDown / Ctrl+PageUp | Next / previous tab |
| Ctrl+Shift+D | Split into left and right panes |
| Ctrl+Shift+E | Split into top and bottom panes |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous pane in layout order |

On Linux, shortcuts that combine an ASCII letter (A–Z) with Ctrl, Alt or Super
use the physical US QWERTY key position, with or without Shift. This applies to
default shortcuts, custom bindings and hint activation on X11 and Wayland.
No layout list is needed. For example, the same key closes a pane with
Ctrl+Shift+W on US QWERTY, Ctrl+Shift+Ц on Russian, Ctrl+Shift+Z on French
AZERTY and Ctrl+Shift+Σ on Greek.

For the current modifiers and mode, an explicit scancode takes priority, followed
by a binding for the actual non-ASCII character or punctuation, then the US letter.
Only the winning binding key is used. Multiple actions assigned to that same key
still run in configuration order. For example, an explicit Ctrl+Shift+М binding
on Russian takes precedence over Ctrl+Shift+V.

Plain typing, Shift-only bindings and unmodified Vi motions follow the active
layout. Keys passed through to terminal programs retain their original input.

Navigation shortcuts pass through to terminal applications when there is only one tab
or pane to choose from. The wheel scrolls the pane under the pointer.

Click a tab label to switch tabs, or click a pane or its header to focus it. Split panes
have compact headers and shared dividers. The focused pane's header has an accent mark,
and other panes' text is muted. The tab bar appears when more than one tab exists.
The `×` on a tab closes all its panes. The `×` in a pane header closes that pane.
Both close buttons highlight when hovered.
Tab labels follow the active pane's terminal title. Tabs with matching titles show their
position, and a dot indicates output in a hidden tab. Tab text uses a compact size that
scales with the display and stays fixed when the terminal text is zoomed.
The native window close button closes every session in that window. `--hold` remains
session-specific: an exited initial command stays visible until explicitly closed.

New splits divide their current area equally and may be nested. Drag a divider to resize
the panes on either side. Closing a pane collapses its split and expands the remaining sibling.
New sessions use the configured default command,
not an initial `-e` command. Failure to create a PTY or determine the source working
directory produces an error notice and does not insert a partially initialized pane.

Bindings can be overridden using Alacritty's existing `[[keyboard.bindings]]` syntax:

```toml
[[keyboard.bindings]]
key = "1"
mods = "Alt"
action = "SelectTab1"

[[keyboard.bindings]]
key = "2"
mods = "Alt"
action = "SelectTab2"
```

Supported actions include `CreateNewTab`, `SelectNextTab`, `SelectPreviousTab`,
`SelectTab1` through `SelectTab9`, `SelectLastTab`, `ClosePane`, `SplitHorizontal`
(left/right), `SplitVertical` (top/bottom), `SelectNextPane` and `SelectPreviousPane`.

## Implementation boundaries

- Terminal emulation reuses `alacritty_terminal`. The fork carries a Clippy compatibility
  fix in the Unix PTY launcher.
- `session.rs` owns terminal state, PTY lifetime and stable, never-reused `SessionId`s.
- `workspace.rs` owns tab order, focused panes and the split tree; it has no GPU or PTY resources.
- `window_context/workspace.rs` routes native input to the focused session and terminal events to their
  originating session. Queued events for deleted sessions are discarded.
- Terminal interaction timers include a `SessionId`; frame timers remain window-scoped.
- `PaneState` holds pane-local search presentation, hints, IME, bell and damage state.
  It is swapped into the shared `Display` while invoking existing input and drawing code,
  keeping those upstream paths largely intact. GPU resources are never swapped or duplicated.
- `SizeInfo` includes a pane origin. The existing renderer uses a per-pane viewport and
  scissor; IME positions are translated back into native window coordinates.
- A frame renders the visible tab's panes, then the tab bar, and presents once. Hidden
  PTYs continue parsing output and answering terminal requests without drawing their grids.

The compositor currently receives full-window damage for rendered frames. Precise composition
of damage from multiple panes is deferred; throughput, power consumption and latency have not
been benchmarked. Keeping the existing shaders does not establish performance equivalence.

## Verification

```sh
cargo test --locked --workspace
cargo clippy --locked --all-targets
cargo check --locked -p alacritty --no-default-features --features x11
cargo check --locked -p alacritty --no-default-features --features wayland
```

For the real application test, provide Xvfb, xdotool, `setxkbmap` and ImageMagick's `import`.
Use a new output directory for every run:

```sh
cargo build --locked -p alacritty
python3 scripts/test_workspace.py \
  --binary target/debug/talacritty \
  --xvfb /usr/bin/Xvfb \
  --xdotool /usr/bin/xdotool \
  --output /tmp/talacritty-workspace-test
```

The test creates an isolated display and deterministic PTY children without loading shell
startup files. It switches XKB layouts (US, Russian, German, French, Greek and US Dvorak)
and checks text input, AltGr, physical shortcuts and conflicting bindings. It also
checks nested split dimensions, keyboard and mouse routing, search across
tab changes, hidden terminal size-query replies, title isolation, font reload, resize of
hidden PTYs, failed shell creation, background session exit, `--hold`, closing panes and
closing a window with multiple live children. Logs, session
observations and a screenshot remain in the output directory; test processes are stopped.

Successful Xvfb testing establishes X11/software-rendering behavior only. Real Wayland
compositors, hardware drivers, fractional scaling, complex IME input, clipboard interactions
and macOS/Windows remain separate validation work. This is not yet a daily-driver release.

Talacritty completion files are checked against the CLI. To intentionally regenerate them:

```sh
cargo test -p alacritty regenerate_talacritty_completions -- --ignored
```

## Upstream maintenance

Preserve upstream paths, package names, license and attribution. Keep terminal emulation and
shaders unchanged unless a specific fix requires it. Put new window/session/layout behavior
in the dedicated modules rather than copying the terminal core.

Integrate upstream changes in small batches and rerun both Rust tests and the actual GUI
test. Review `event.rs`, `window_context.rs`, `display` and `input` carefully even after a
conflict-free merge: a clean textual merge does not verify event routing or rendering.

Future work includes tab reordering and detaching, pane-aware IPC,
session restoration and broader platform/performance validation.
