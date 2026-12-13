//! Tab and split integration with the upstream window, input and rendering paths.

use std::mem;

use log::error;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Event as WinitEvent, MouseButton, WindowEvent};
#[cfg(target_os = "macos")]
use winit::event_loop::ActiveEventLoop;
use winit::event_loop::EventLoopProxy;

use alacritty_terminal::event::Event as TerminalEvent;
use alacritty_terminal::term::{MIN_COLUMNS, MIN_SCREEN_LINES};
#[cfg(not(windows))]
use alacritty_terminal::tty::foreground_process_path;
use winit::window::CursorIcon;

use crate::cli::WindowOptions;
use crate::clipboard::Clipboard;
use crate::display::SizeInfo;
use crate::display::tab_bar::{TabBarLayout, TabLabel, chrome_close_rect};
use crate::event::{ActionContext, Event, EventType};
use crate::input;
use crate::scheduler::Scheduler;
use crate::session::{SessionId, TerminalSession};
use crate::workspace::{Axis, PaneLayout, PaneRect, SplitId, SplitSizing, WorkspaceAction};

use super::WindowContext;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum ChromeHover {
    #[default]
    None,
    Surface,
    Close(PaneRect),
    Divider(SplitId, Axis),
}

#[derive(Clone, Copy)]
pub(super) struct SplitDrag {
    id: SplitId,
    axis: Axis,
    offset: f64,
}

impl WindowContext {
    /// Draw every visible pane with the window's shared renderer.
    pub fn draw(&mut self, scheduler: &mut Scheduler) {
        self.display.window.requested_redraw = false;
        if self.occluded || self.sessions.is_empty() {
            return;
        }
        self.dirty = false;
        self.display.begin_frame(&self.config);
        let tab = &self.workspace.tabs[self.workspace.active_tab];
        let geometry = self.active_geometry();
        for (id, rect) in &geometry.panes {
            if rect.width == 0 || rect.height == 0 {
                continue;
            }
            let active = *id == tab.active;
            let session = self.sessions.get_mut(id).expect("pane has no session");
            session.view.swap(&mut self.display);
            self.dirty |= !self.display.visual_bell.completed();
            self.display.draw(
                session.terminal.lock(),
                &self.message_buffer,
                &self.config,
                &mut session.search_state,
                !active,
            );
            session.view.swap(&mut self.display);
        }
        let sessions = &self.sessions;
        let headers: Vec<_> = geometry
            .panes
            .iter()
            .filter_map(|(id, rect)| {
                let header = self.pane_header(*rect, tab.is_split())?;
                Some((header, sessions[id].title.as_str(), *id == tab.active))
            })
            .collect();
        let hovered_close = match self.chrome_hover {
            ChromeHover::Close(rect) => Some(rect),
            _ => None,
        };
        let hovered_divider = match self.chrome_hover {
            ChromeHover::Divider(id, _) => Some(id),
            _ => None,
        };
        self.display.draw_pane_chrome(
            &headers,
            &geometry.dividers,
            &self.config.font,
            hovered_close,
            hovered_divider,
        );
        let tab_bar = self.tab_bar_layout();
        if tab_bar.height > 0 {
            let labels: Vec<_> = self
                .workspace
                .tabs
                .iter()
                .map(|tab| TabLabel {
                    title: &self.sessions[&tab.active].title,
                    activity: tab.sessions().iter().any(|id| self.sessions[id].activity),
                })
                .collect();
            self.display.draw_tab_bar(
                &labels,
                self.workspace.active_tab,
                tab_bar,
                &self.config.font,
                hovered_close,
            );
        }
        self.display.present(scheduler);
        if self.dirty && self.display.window.has_frame {
            self.display.window.request_redraw();
        }
    }

    fn tab_bar_layout(&self) -> TabBarLayout {
        TabBarLayout::new(
            self.window_size,
            self.display.window.scale_factor as f32,
            self.workspace.tabs.len(),
        )
    }

    fn content_rect(&self) -> PaneRect {
        let y = self.tab_bar_layout().height;
        PaneRect { x: 0, y, width: self.window_size.width, height: self.window_size.height - y }
    }

    fn split_sizing(&self) -> SplitSizing {
        let scale = self.display.window.scale_factor as f32;
        let size = self.display.size_info;
        let padding = self.config.window.padding(scale);
        let inset = (5. * scale).round();
        SplitSizing {
            gap: scale.round().max(1.) as u32,
            min_width: (size.cell_width() * MIN_COLUMNS as f32 + 2. * padding.0.max(inset))
                .max(72. * scale)
                .ceil() as u32,
            min_height: self.pane_header_height()
                + (size.cell_height() * MIN_SCREEN_LINES.max(2) as f32 + 2. * padding.1.max(inset))
                    .ceil() as u32,
        }
    }

    fn active_geometry(&self) -> PaneLayout {
        self.workspace.tabs[self.workspace.active_tab]
            .geometry(self.content_rect(), self.split_sizing())
    }

    fn pane_header_height(&self) -> u32 {
        (22. * self.display.window.scale_factor).round() as u32
    }

    fn pane_header(&self, rect: PaneRect, split: bool) -> Option<PaneRect> {
        let height = self.pane_header_height();
        let body_min = (2. * self.display.size_info.cell_height()).ceil() as u32;
        (split && rect.width > 0 && height > 0 && rect.height >= height + body_min)
            .then_some(PaneRect { height, ..rect })
    }

    fn pointer_over_tab_bar(&self) -> bool {
        self.pointer.is_some_and(|position| {
            (0. ..f64::from(self.tab_bar_layout().height)).contains(&position.y)
                && (0. ..f64::from(self.window_size.width)).contains(&position.x)
        })
    }

    fn chrome_at_pointer(&self) -> ChromeHover {
        if let Some(drag) = self.split_drag {
            return ChromeHover::Divider(drag.id, drag.axis);
        }
        let Some(position) = self.pointer else { return ChromeHover::None };
        let (x, y) = (position.x, position.y);
        let scale = self.display.window.scale_factor;
        if self.pointer_over_tab_bar() {
            let layout = self.tab_bar_layout();
            return layout
                .tab_at(x, y)
                .and_then(|index| layout.close_rect(index, scale as f32))
                .filter(|rect| rect.contains(x, y))
                .map_or(ChromeHover::Surface, ChromeHover::Close);
        }
        let tab = &self.workspace.tabs[self.workspace.active_tab];
        if !tab.is_split() {
            return ChromeHover::None;
        }
        let geometry = self.active_geometry();
        let header = geometry
            .panes
            .iter()
            .filter_map(|(_, rect)| self.pane_header(*rect, true))
            .find(|rect| rect.contains(x, y));
        if let Some(close) = header
            .and_then(|rect| chrome_close_rect(rect, scale as f32))
            .filter(|rect| rect.contains(x, y))
        {
            return ChromeHover::Close(close);
        }
        let divider = geometry
            .dividers
            .iter()
            .filter_map(|divider| Some((divider, divider.distance(x, y, (4. * scale).round())?)))
            .min_by(|(_, a), (_, b)| a.total_cmp(b))
            .map(|(divider, _)| divider);
        if let Some(divider) = divider {
            ChromeHover::Divider(divider.id, divider.axis)
        } else if header.is_some()
            || geometry.dividers.iter().any(|divider| divider.rect.contains(x, y))
        {
            ChromeHover::Surface
        } else {
            ChromeHover::None
        }
    }

    fn update_chrome_hover(&mut self) {
        let hover = self.chrome_at_pointer();
        if self.chrome_hover != hover {
            self.chrome_hover = hover;
            self.dirty = true;
        }
        let cursor = match hover {
            ChromeHover::None => None,
            ChromeHover::Divider(_, Axis::Horizontal) => Some(CursorIcon::EwResize),
            ChromeHover::Divider(_, Axis::Vertical) => Some(CursorIcon::NsResize),
            _ => Some(CursorIcon::Default),
        };
        self.display.window.set_chrome_cursor(cursor);
    }

    fn drag_split(&mut self, drag: SplitDrag, position: PhysicalPosition<f64>) {
        let geometry = self.active_geometry();
        let Some(divider) = geometry.dividers.iter().find(|divider| divider.id == drag.id) else {
            self.split_drag = None;
            return;
        };
        if let Some(fraction) =
            divider.fraction_at(drag.axis.coordinate(position.x, position.y) - drag.offset)
        {
            let tab = &mut self.workspace.tabs[self.workspace.active_tab];
            self.layout_dirty |= tab.resize_split(drag.id, fraction);
        }
    }

    fn relayout(&mut self) {
        let full = self.display.size_info;
        let padding = self.config.window.padding(self.display.window.scale_factor as f32);
        self.display.size_info = SizeInfo::new(
            self.window_size.width as f32,
            self.window_size.height as f32,
            full.cell_width(),
            full.cell_height(),
            padding.0,
            padding.1,
            self.config.window.dynamic_padding,
        );
        let content = self.content_rect();
        let sizing = self.split_sizing();
        for tab in &self.workspace.tabs {
            for (id, mut rect) in tab.geometry(content, sizing).panes {
                if rect.width == 0 || rect.height == 0 {
                    continue;
                }
                if let Some(header) = self.pane_header(rect, tab.is_split()) {
                    rect.y += header.height;
                    rect.height -= header.height;
                }
                let session = self.sessions.get_mut(&id).expect("pane has no session");
                session.view.split = tab.is_split();
                session.view.swap(&mut self.display);
                self.display.size_info = self.display.size_info.with_origin(
                    rect.x as f32,
                    rect.y as f32,
                    self.window_size.height as f32,
                );
                self.display.size_info.set_cell_dimensions(full.cell_width(), full.cell_height());
                self.display
                    .pending_update
                    .set_dimensions(PhysicalSize::new(rect.width, rect.height));
                let mut terminal = session.terminal.lock();
                let searching = session.search_state.history_index.is_some();
                Self::submit_display_update(
                    &mut terminal,
                    &mut self.display,
                    &mut session.notifier,
                    &self.message_buffer,
                    &mut session.search_state,
                    searching,
                    &self.config,
                );
                session.view.swap(&mut self.display);
            }
        }
        self.layout_dirty = false;
        self.dirty = true;
        self.update_chrome_hover();
    }

    fn sync_focus(
        &mut self,
        #[cfg(target_os = "macos")] event_loop: &ActiveEventLoop,
        proxy: &EventLoopProxy<Event>,
        clipboard: &mut Clipboard,
        scheduler: &mut Scheduler,
    ) {
        if self.sessions.is_empty() {
            return;
        }
        let active = self.workspace.active();
        // Report focus-out before focus-in to the affected PTYs.
        let mut ids: Vec<_> = self.sessions.keys().copied().filter(|id| *id != active).collect();
        ids.push(active);
        for id in ids {
            let focused = self.focused && id == active;
            if self.sessions[&id].terminal.lock().is_focused != focused {
                if !focused {
                    scheduler.unschedule(crate::scheduler::TimerId::for_session(
                        crate::scheduler::Topic::SelectionScrolling,
                        self.id(),
                        id,
                    ));
                    self.sessions.get_mut(&id).unwrap().mouse = Default::default();
                }
                let event = WinitEvent::WindowEvent {
                    window_id: self.id(),
                    event: WindowEvent::Focused(focused),
                };
                self.process_session(
                    id,
                    event,
                    #[cfg(target_os = "macos")]
                    event_loop,
                    proxy,
                    clipboard,
                    scheduler,
                );
            }
        }
        for id in self.workspace.tabs[self.workspace.active_tab].sessions() {
            self.sessions.get_mut(&id).unwrap().activity = false;
        }
        self.sync_active_ime();
        self.display.window.set_title(self.sessions[&active].title.clone());
        self.dirty = true;
    }

    fn sync_active_ime(&mut self) {
        let active = &self.sessions[&self.workspace.active()];
        self.display.window.set_active_ime_state(self.focused, active.vi_ime_inhibited);
    }

    fn track_pane_mouse(&mut self, id: SessionId, position: PhysicalPosition<f64>) {
        let session = self.sessions.get_mut(&id).expect("pointer target has no session");
        let size = session.view.size_info;
        let mouse = &mut session.mouse;
        mouse.x = (position.x - f64::from(size.origin_x())).max(0.) as usize;
        mouse.y = (position.y - f64::from(size.origin_y())).max(0.) as usize;
        mouse.inside_text_area = size.contains_point(mouse.x, mouse.y);
    }

    fn workspace_action(
        &mut self,
        action: WorkspaceAction,
        #[cfg(target_os = "macos")] event_loop: &ActiveEventLoop,
        proxy: &EventLoopProxy<Event>,
        clipboard: &mut Clipboard,
        scheduler: &mut Scheduler,
    ) {
        self.split_drag = None;
        match action {
            WorkspaceAction::CreateSession(split_axis) => {
                let current = &self.sessions[&self.workspace.active()];
                if let Some(axis) = split_axis {
                    let size = current.view.size_info;
                    let enough = match axis {
                        Axis::Horizontal => {
                            size.width() >= 4. * size.cell_width() + 4. * size.padding_x()
                        },
                        Axis::Vertical => {
                            size.height() >= 4. * size.cell_height() + 4. * size.padding_y()
                        },
                    };
                    if !enough {
                        return;
                    }
                }
                #[allow(unused_mut)]
                let mut options = WindowOptions::default();
                #[cfg(not(windows))]
                {
                    match foreground_process_path(current.master_fd, current.shell_pid) {
                        Ok(path) => options.terminal_options.working_directory = Some(path),
                        Err(err) => {
                            error!(
                                "operation=session_working_directory session={:?} error={err:?}",
                                current.id
                            );
                            self.layout_dirty = true;
                            return;
                        },
                    }
                }
                match TerminalSession::new(
                    &self.config,
                    &options,
                    current.view.size_info,
                    self.id(),
                    proxy.clone(),
                ) {
                    Ok(session) => {
                        let id = session.id;
                        self.sessions.insert(id, session);
                        match split_axis {
                            Some(axis) => self.workspace.split(id, axis),
                            None => self.workspace.new_tab(id),
                        }
                    },
                    Err(err) => {
                        error!(
                            "operation=create_session window={:?} action={action:?} error={err:?}",
                            self.id()
                        );
                        self.layout_dirty = true;
                        return;
                    },
                }
            },
            WorkspaceAction::ClosePane => {
                self.close_session(self.workspace.active());
                return;
            },
            #[cfg(not(target_os = "macos"))]
            WorkspaceAction::NextTab => self.workspace.cycle_tab(true),
            #[cfg(not(target_os = "macos"))]
            WorkspaceAction::PreviousTab => self.workspace.cycle_tab(false),
            WorkspaceAction::SelectTab(index) => self.workspace.select(index),
            #[cfg(not(target_os = "macos"))]
            WorkspaceAction::LastTab => self.workspace.select(self.workspace.tabs.len() - 1),
            WorkspaceAction::NextPane => self.workspace.cycle_pane(true),
            WorkspaceAction::PreviousPane => self.workspace.cycle_pane(false),
        }
        self.layout_dirty = true;
        self.sync_focus(
            #[cfg(target_os = "macos")]
            event_loop,
            proxy,
            clipboard,
            scheduler,
        );
    }

    fn close_session(&mut self, id: SessionId) {
        let session = self.sessions.get_mut(&id).expect("close target has no session");
        session.hold = false;
        session.terminal.lock().exit();
    }

    /// Process staged events in order; keyboard input always follows the current focus.
    pub fn handle_event(
        &mut self,
        #[cfg(target_os = "macos")] event_loop: &ActiveEventLoop,
        proxy: &EventLoopProxy<Event>,
        clipboard: &mut Clipboard,
        scheduler: &mut Scheduler,
        event: WinitEvent<Event>,
    ) {
        let redraw =
            matches!(event, WinitEvent::WindowEvent { event: WindowEvent::RedrawRequested, .. });
        if !redraw && !matches!(event, WinitEvent::AboutToWait) {
            self.event_queue.push(event);
            return;
        }
        let events = mem::take(&mut self.event_queue);
        for event in events {
            if self.sessions.is_empty() {
                break;
            }
            match event {
                WinitEvent::UserEvent(Event {
                    payload: EventType::Terminal(TerminalEvent::Exit),
                    session_id,
                    ..
                }) => {
                    let Some(id) = session_id else {
                        continue;
                    };
                    let Some(session) = self.sessions.get(&id) else {
                        continue;
                    };
                    if session.hold {
                        continue;
                    }
                    if self.sessions.len() == 1 && self.config.debug.ref_test {
                        self.write_ref_test_results();
                    }
                    if self.workspace.visible(id) {
                        self.split_drag = None;
                    }
                    scheduler.unschedule_session(id);
                    self.sessions.remove(&id);
                    if !self.workspace.remove(id) {
                        break;
                    }
                    self.layout_dirty = true;
                    self.sync_focus(
                        #[cfg(target_os = "macos")]
                        event_loop,
                        proxy,
                        clipboard,
                        scheduler,
                    );
                },
                WinitEvent::UserEvent(event) => {
                    let ids = match event.session_id {
                        Some(id) => vec![id],
                        None => self.sessions.keys().copied().collect(),
                    };
                    for id in ids {
                        if !self.contains_session(id) {
                            continue;
                        }
                        match &event.payload {
                            EventType::Terminal(TerminalEvent::Title(title)) => {
                                let session = self.sessions.get_mut(&id).unwrap();
                                if !session.preserve_title && self.config.window.dynamic_title {
                                    session.title = title.clone();
                                }
                                if id == self.workspace.active() {
                                    self.display.window.set_title(session.title.clone());
                                }
                                self.dirty = true;
                            },
                            EventType::Terminal(TerminalEvent::ResetTitle) => {
                                let session = self.sessions.get_mut(&id).unwrap();
                                if !session.preserve_title && self.config.window.dynamic_title {
                                    session.title = self.config.window.identity.title.clone();
                                }
                                if id == self.workspace.active() {
                                    self.display.window.set_title(session.title.clone());
                                }
                                self.dirty = true;
                            },
                            EventType::Terminal(TerminalEvent::MouseCursorDirty)
                                if id != self.workspace.active() => {},
                            _ => self.process_session(
                                id,
                                WinitEvent::UserEvent(event.clone()),
                                #[cfg(target_os = "macos")]
                                event_loop,
                                proxy,
                                clipboard,
                                scheduler,
                            ),
                        }
                    }
                },
                WinitEvent::WindowEvent { event, window_id } => {
                    let mut id = self.workspace.active();
                    if let WindowEvent::MouseInput {
                        state: ElementState::Pressed, button, ..
                    } = &event
                    {
                        // A release outside the window may not arrive. A fresh press starts a new
                        // pair.
                        self.chrome_buttons.remove(button);
                    }
                    let event = match event {
                        WindowEvent::CloseRequested => {
                            for session in self.sessions.values_mut() {
                                session.hold = false;
                                session.terminal.lock().exit();
                            }
                            continue;
                        },
                        WindowEvent::Resized(size) => {
                            if size.width > 0 && size.height > 0 {
                                self.window_size = size;
                                self.layout_dirty = true;
                            }
                            continue;
                        },
                        WindowEvent::Occluded(occluded) => {
                            self.occluded = occluded;
                            continue;
                        },
                        WindowEvent::Focused(focused) => {
                            self.focused = focused;
                            if !focused {
                                self.split_drag = None;
                                self.update_chrome_hover();
                            }
                            self.sync_focus(
                                #[cfg(target_os = "macos")]
                                event_loop,
                                proxy,
                                clipboard,
                                scheduler,
                            );
                            continue;
                        },
                        WindowEvent::CursorMoved { position, device_id } => {
                            self.pointer = Some(position);
                            if let Some(drag) = self.split_drag {
                                self.drag_split(drag, position);
                                self.update_chrome_hover();
                                continue;
                            }
                            self.update_chrome_hover();
                            if self.chrome_hover != ChromeHover::None {
                                self.display.window.set_mouse_visible(true);
                            }
                            let size = self.sessions[&id].view.size_info;
                            let mouse = &self.sessions[&id].mouse;
                            let dragging = mouse.left_button_state == ElementState::Pressed
                                || mouse.right_button_state == ElementState::Pressed;
                            let inside = position.x >= f64::from(size.origin_x())
                                && position.x < f64::from(size.origin_x() + size.width())
                                && position.y >= f64::from(size.origin_y())
                                && position.y < f64::from(size.origin_y() + size.height());
                            if !inside && !dragging {
                                WindowEvent::CursorLeft { device_id }
                            } else {
                                WindowEvent::CursorMoved {
                                    device_id,
                                    position: PhysicalPosition::new(
                                        position.x - f64::from(size.origin_x()),
                                        position.y - f64::from(size.origin_y()),
                                    ),
                                }
                            }
                        },
                        event @ WindowEvent::CursorLeft { .. } => {
                            self.pointer = None;
                            self.update_chrome_hover();
                            event
                        },
                        WindowEvent::MouseInput {
                            state: ElementState::Pressed,
                            button: MouseButton::Left,
                            ..
                        } if matches!(self.chrome_hover, ChromeHover::Divider(..)) => {
                            let ChromeHover::Divider(id, axis) = self.chrome_hover else {
                                unreachable!()
                            };
                            if let Some(position) = self.pointer {
                                let geometry = self.active_geometry();
                                if let Some(divider) =
                                    geometry.dividers.iter().find(|divider| divider.id == id)
                                {
                                    let edge = axis
                                        .coordinate(divider.rect.x.into(), divider.rect.y.into());
                                    let offset = axis.coordinate(position.x, position.y) - edge;
                                    self.split_drag = Some(SplitDrag { id, axis, offset });
                                }
                            }
                            self.chrome_buttons.insert(MouseButton::Left);
                            continue;
                        },
                        WindowEvent::MouseInput {
                            state: ElementState::Pressed,
                            button: MouseButton::Left,
                            ..
                        } if self.pointer_over_tab_bar() => {
                            let position =
                                self.pointer.expect("tab bar press requires a pointer position");
                            let layout = self.tab_bar_layout();
                            let scale = self.display.window.scale_factor as f32;
                            if let Some(index) = layout.tab_at(position.x, position.y) {
                                if layout
                                    .close_rect(index, scale)
                                    .is_some_and(|button| button.contains(position.x, position.y))
                                {
                                    for id in self.workspace.tabs[index].sessions() {
                                        self.close_session(id);
                                    }
                                } else {
                                    self.workspace_action(
                                        WorkspaceAction::SelectTab(index),
                                        #[cfg(target_os = "macos")]
                                        event_loop,
                                        proxy,
                                        clipboard,
                                        scheduler,
                                    );
                                }
                            }
                            self.chrome_buttons.insert(MouseButton::Left);
                            continue;
                        },
                        WindowEvent::MouseInput {
                            state: ElementState::Released, button, ..
                        } if self.chrome_buttons.remove(&button) => {
                            if button == MouseButton::Left {
                                self.split_drag = None;
                                if self.layout_dirty {
                                    self.relayout();
                                } else {
                                    self.update_chrome_hover();
                                }
                            }
                            continue;
                        },
                        event @ WindowEvent::MouseWheel { .. } => {
                            if self.chrome_hover != ChromeHover::None {
                                continue;
                            }
                            let Some(position) = self.pointer else {
                                continue;
                            };
                            let geometry = self.active_geometry();
                            let Some(&(target, _)) = geometry
                                .panes
                                .iter()
                                .find(|(_, rect)| rect.contains(position.x, position.y))
                            else {
                                continue;
                            };
                            id = target;
                            self.track_pane_mouse(id, position);
                            event
                        },
                        WindowEvent::MouseInput {
                            state: ElementState::Pressed, button, ..
                        } if self.pointer_over_tab_bar() => {
                            self.chrome_buttons.insert(button);
                            continue;
                        },
                        event @ WindowEvent::MouseInput {
                            state: ElementState::Pressed,
                            button,
                            ..
                        } if self.pointer.is_some() => {
                            let position =
                                self.pointer.expect("mouse press has a pointer position");
                            let tab = &self.workspace.tabs[self.workspace.active_tab];
                            let geometry = self.active_geometry();
                            let Some(&(target, rect)) = geometry
                                .panes
                                .iter()
                                .find(|(_, rect)| rect.contains(position.x, position.y))
                            else {
                                self.chrome_buttons.insert(button);
                                continue;
                            };
                            let header = self
                                .pane_header(rect, tab.is_split())
                                .filter(|header| header.contains(position.x, position.y));
                            if let Some(header) = header {
                                self.chrome_buttons.insert(button);
                                if button != MouseButton::Left {
                                    continue;
                                }
                                let scale = self.display.window.scale_factor as f32;
                                if chrome_close_rect(header, scale)
                                    .is_some_and(|button| button.contains(position.x, position.y))
                                {
                                    self.close_session(target);
                                    continue;
                                }
                            }
                            if target != id {
                                id = target;
                                self.workspace.focus(id);
                                self.sync_focus(
                                    #[cfg(target_os = "macos")]
                                    event_loop,
                                    proxy,
                                    clipboard,
                                    scheduler,
                                );
                            }
                            if header.is_some() {
                                continue;
                            }
                            self.track_pane_mouse(id, position);
                            event
                        },
                        WindowEvent::Touch(mut touch) => {
                            let size = self.sessions[&id].view.size_info;
                            touch.location.x -= f64::from(size.origin_x());
                            touch.location.y -= f64::from(size.origin_y());
                            WindowEvent::Touch(touch)
                        },
                        event => event,
                    };
                    self.process_session(
                        id,
                        WinitEvent::WindowEvent { event, window_id },
                        #[cfg(target_os = "macos")]
                        event_loop,
                        proxy,
                        clipboard,
                        scheduler,
                    );
                },
                event => self.process_session(
                    self.workspace.active(),
                    event,
                    #[cfg(target_os = "macos")]
                    event_loop,
                    proxy,
                    clipboard,
                    scheduler,
                ),
            }
            for action in mem::take(&mut self.pending_actions) {
                self.workspace_action(
                    action,
                    #[cfg(target_os = "macos")]
                    event_loop,
                    proxy,
                    clipboard,
                    scheduler,
                );
            }
            if self.layout_dirty && !self.sessions.is_empty() {
                self.relayout();
            }
        }
        if self.layout_dirty && !self.sessions.is_empty() {
            self.relayout();
        }
        if self.dirty && self.display.window.has_frame && !self.occluded && !redraw {
            self.display.window.request_redraw();
        }
    }

    fn process_session(
        &mut self,
        id: SessionId,
        event: WinitEvent<Event>,
        #[cfg(target_os = "macos")] event_loop: &ActiveEventLoop,
        event_proxy: &EventLoopProxy<Event>,
        clipboard: &mut Clipboard,
        scheduler: &mut Scheduler,
    ) {
        let visible = self.workspace.visible(id);
        let old_message = self.message_buffer.message().cloned();
        let session = self.sessions.get_mut(&id).expect("event target has no session");
        let window_update = mem::take(&mut self.display.pending_update);
        session.view.swap(&mut self.display);
        self.display.pending_update.merge(window_update);
        let old_cells = (self.display.size_info.cell_width(), self.display.size_info.cell_height());
        let mut terminal = session.terminal.lock();
        let old_is_searching = session.search_state.history_index.is_some();
        let mut dirty = false;
        let context = ActionContext {
            session_id: id,
            hold: &mut session.hold,
            workspace_actions: &mut self.pending_actions,
            workspace: &self.workspace,
            vi_ime_inhibited: &mut session.vi_ime_inhibited,
            cursor_blink_timed_out: &mut session.cursor_blink_timed_out,
            prev_bell_cmd: &mut session.prev_bell_cmd,
            message_buffer: &mut self.message_buffer,
            inline_search_state: &mut session.inline_search_state,
            search_state: &mut session.search_state,
            modifiers: &mut self.modifiers,
            notifier: &mut session.notifier,
            display: &mut self.display,
            mouse: &mut session.mouse,
            touch: &mut session.touch,
            dirty: &mut dirty,
            occluded: &mut self.occluded,
            terminal: &mut terminal,
            #[cfg(not(windows))]
            master_fd: session.master_fd,
            #[cfg(not(windows))]
            shell_pid: session.shell_pid,
            preserve_title: session.preserve_title,
            config: &self.config,
            event_proxy,
            #[cfg(target_os = "macos")]
            event_loop,
            clipboard,
            scheduler,
        };
        let focus_event =
            matches!(event, WinitEvent::WindowEvent { event: WindowEvent::Focused(_), .. });
        input::Processor::new(context).handle_event(event);
        if self.display.pending_update.dirty {
            Self::submit_display_update(
                &mut terminal,
                &mut self.display,
                &mut session.notifier,
                &self.message_buffer,
                &mut session.search_state,
                old_is_searching,
                &self.config,
            );
            dirty = true;
        }
        if visible && (dirty || session.mouse.hint_highlight_dirty) {
            dirty |= self.display.update_highlighted_hints(
                &terminal,
                &self.config,
                &session.mouse,
                self.modifiers.state(),
            );
            session.mouse.hint_highlight_dirty = false;
        }
        let cells = (self.display.size_info.cell_width(), self.display.size_info.cell_height());
        session.view.swap(&mut self.display);
        if cells != old_cells {
            self.display.size_info.set_cell_dimensions(cells.0, cells.1);
            self.layout_dirty = true;
        }
        self.layout_dirty |= old_message.as_ref() != self.message_buffer.message();
        self.dirty |= visible && dirty;
        drop(terminal);
        if id == self.workspace.active() && !focus_event {
            self.sync_active_ime();
        }
    }

    pub fn wakeup(&mut self, session_id: Option<SessionId>) {
        let Some(id) = session_id else {
            return;
        };
        let visible = self.workspace.visible(id);
        let Some(session) = self.sessions.get_mut(&id) else {
            return;
        };
        if visible || !session.activity {
            self.dirty = true;
        }
        session.activity = !visible;
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }
}
