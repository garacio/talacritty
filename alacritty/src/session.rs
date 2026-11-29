//! Terminal sessions, independent of the window used to display them.

use std::error::Error;
#[cfg(not(windows))]
use std::os::unix::io::{AsRawFd, RawFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use log::info;
use winit::event_loop::EventLoopProxy;
use winit::window::WindowId;

use alacritty_terminal::event::Event as TerminalEvent;
use alacritty_terminal::event_loop::{EventLoop as PtyEventLoop, Msg, Notifier};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::Term;
use alacritty_terminal::tty;

use crate::cli::WindowOptions;
use crate::config::UiConfig;
use crate::display::{PaneState, SizeInfo};
use crate::event::{Event, EventProxy, InlineSearchState, Mouse, SearchState, TouchPurpose};

/// Stable process-local identity; never reused after a session is closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SessionId(usize);

impl SessionId {
    pub fn allocate() -> Self {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        #[allow(deprecated, reason = "AtomicUsize::try_update is unavailable on Rust 1.85")]
        let id = NEXT_ID
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .expect("terminal session ID space exhausted");
        Self(id)
    }
}

/// A terminal and its PTY, including interaction state that follows the session.
pub struct TerminalSession {
    pub view: PaneState,
    pub title: String,
    pub hold: bool,
    pub activity: bool,
    pub id: SessionId,
    pub terminal: Arc<FairMutex<Term<EventProxy>>>,
    pub notifier: Notifier,
    pub cursor_blink_timed_out: bool,
    pub prev_bell_cmd: Option<Instant>,
    pub inline_search_state: InlineSearchState,
    pub search_state: SearchState,
    pub vi_ime_inhibited: bool,
    pub mouse: Mouse,
    pub touch: TouchPurpose,
    pub preserve_title: bool,
    #[cfg(not(windows))]
    pub master_fd: RawFd,
    #[cfg(not(windows))]
    pub shell_pid: u32,
}

impl TerminalSession {
    pub fn new(
        config: &UiConfig,
        options: &WindowOptions,
        size: SizeInfo,
        window_id: WindowId,
        proxy: EventLoopProxy<Event>,
    ) -> Result<Self, Box<dyn Error>> {
        let mut pty_config = config.pty_config();
        options.terminal_options.override_pty_config(&mut pty_config);

        let id = SessionId::allocate();
        let event_proxy = EventProxy::new(proxy, window_id, id);
        let terminal = Term::new(config.term_options(), &size, event_proxy.clone());
        let terminal = Arc::new(FairMutex::new(terminal));

        info!("Session {id:?}: PTY dimensions: {} x {}", size.screen_lines(), size.columns());
        let pty = tty::new(&pty_config, size.into(), window_id.into())?;

        #[cfg(not(windows))]
        let master_fd = pty.file().as_raw_fd();
        #[cfg(not(windows))]
        let shell_pid = pty.child().id();

        let event_loop = PtyEventLoop::new(
            Arc::clone(&terminal),
            event_proxy.clone(),
            pty,
            pty_config.drain_on_exit,
            config.debug.ref_test,
        )?;
        let notifier = Notifier(event_loop.channel());
        let _io_thread = event_loop.spawn();

        if config.cursor.style().blinking {
            event_proxy.send_event(TerminalEvent::CursorBlinkingChange.into());
        }

        Ok(Self {
            view: PaneState::new(size, config),
            title: options
                .window_identity
                .title
                .clone()
                .unwrap_or_else(|| config.window.identity.title.clone()),
            hold: options.terminal_options.hold,
            activity: false,
            id,
            terminal,
            notifier,
            preserve_title: options.window_identity.title.is_some(),
            cursor_blink_timed_out: Default::default(),
            prev_bell_cmd: Default::default(),
            inline_search_state: Default::default(),
            search_state: Default::default(),
            vi_ime_inhibited: false,
            mouse: Default::default(),
            touch: Default::default(),
            #[cfg(not(windows))]
            master_fd,
            #[cfg(not(windows))]
            shell_pid,
        })
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        // Only this session owns the PTY lifetime; dropping a view must not stop it.
        let _ = self.notifier.0.send(Msg::Shutdown);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_ids_are_unique_across_threads() {
        let threads: Vec<_> = (0..4)
            .map(|_| {
                std::thread::spawn(|| (0..128).map(|_| SessionId::allocate()).collect::<Vec<_>>())
            })
            .collect();
        let ids: std::collections::HashSet<_> =
            threads.into_iter().flat_map(|thread| thread.join().unwrap()).collect();
        assert_eq!(ids.len(), 512);
    }
}
