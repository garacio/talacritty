//! Compact tab strip with shared drawing and hit testing geometry.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;

use crossfont::{Rasterize, Rasterizer, Size as FontSize};
use log::warn;
use unicode_width::UnicodeWidthStr;
use winit::dpi::PhysicalSize;

use alacritty_terminal::index::{Column, Point};
use alacritty_terminal::vte::ansi::NamedColor;

use crate::config::font::Font;
use crate::display::color::Rgb;
use crate::display::window::display_title;
use crate::gl;
use crate::renderer::rects::RenderRect;
use crate::renderer::{GlyphCache, Renderer};
use crate::string::{ShortenDirection, StrShortener};
use crate::workspace::{PaneRect, SplitDivider, SplitId};

use super::{Display, SizeInfo};

const TAB_BAR_HEIGHT: f32 = 26.;
const PREFERRED_TAB_WIDTH: f32 = 224.;
const TAB_FONT_POINTS: f32 = 10.5;

pub struct TabLabel<'a> {
    pub title: &'a str,
    pub activity: bool,
}

pub struct TabBarLayout {
    pub height: u32,
    tabs_width: u32,
    count: usize,
}

impl TabBarLayout {
    pub fn new(window: PhysicalSize<u32>, scale: f32, count: usize) -> Self {
        let height = if count > 1 { (TAB_BAR_HEIGHT * scale).round() as u32 } else { 0 };
        let preferred = (PREFERRED_TAB_WIDTH * scale).round() as u32;
        Self {
            height: height.min(window.height.saturating_sub(1)),
            tabs_width: (u64::from(preferred) * count as u64).min(u64::from(window.width)) as u32,
            count,
        }
    }

    fn tab(&self, index: usize) -> Range<u32> {
        let edge = |index| (u64::from(self.tabs_width) * index as u64 / self.count as u64) as u32;
        edge(index)..edge(index + 1)
    }

    pub fn close_rect(&self, index: usize, scale: f32) -> Option<PaneRect> {
        let tab = self.tab(index);
        chrome_close_rect(
            PaneRect { x: tab.start, y: 0, width: tab.len() as u32, height: self.height },
            scale,
        )
    }

    pub fn tab_at(&self, x: f64, y: f64) -> Option<usize> {
        if !(0. ..f64::from(self.height)).contains(&y)
            || !(0. ..f64::from(self.tabs_width)).contains(&x)
        {
            return None;
        }
        (0..self.count).find(|&index| self.tab(index).contains(&(x as u32)))
    }
}

pub fn chrome_close_rect(rect: PaneRect, scale: f32) -> Option<PaneRect> {
    let width = (24. * scale).round().max(1.) as u32;
    (rect.width >= 3 * width && rect.height >= (14. * scale).round() as u32).then(|| PaneRect {
        x: rect.x + rect.width - width,
        width,
        ..rect
    })
}

impl Display {
    pub fn draw_pane_chrome(
        &mut self,
        headers: &[(PaneRect, &str, bool)],
        dividers: &[SplitDivider],
        font: &Font,
        hovered_close: Option<PaneRect>,
        hovered_divider: Option<SplitId>,
    ) {
        if headers.is_empty() && dividers.is_empty() {
            return;
        }

        let size = self.size_info;
        let scale = self.window.scale_factor as f32;
        let glyph_cache =
            chrome_glyph_cache(&mut self.tab_glyph_cache, &mut self.glyph_cache, font, scale);
        let bg = self.colors[NamedColor::Background];
        let fg = self.colors[NamedColor::Foreground];
        let muted = bg.mix(fg, 0.70);
        let active = bg.mix(fg, 0.13);
        let inactive = bg.mix(fg, 0.05);
        let divider = bg.mix(fg, 0.24);
        let accent = fg.mix(self.colors[NamedColor::Blue], 0.55);
        let close_bg = bg.mix(fg, 0.24);
        let mut rects: Vec<_> = dividers
            .iter()
            .map(|split| {
                let color = if hovered_divider == Some(split.id) { accent } else { divider };
                chrome_fill(split.rect, color)
            })
            .collect();
        for &(rect, _, focused) in headers {
            let rule = scale.round().max(1.) as u32;
            rects.push(chrome_fill(rect, if focused { active } else { inactive }));
            rects.push(chrome_fill(
                PaneRect { y: rect.y + rect.height - rule, height: rule, ..rect },
                divider,
            ));
            if focused && rect.width >= 12 && rect.height >= 10 {
                let w = (2. * scale).round().max(1.) as u32;
                let h = rect.height / 2;
                let x = rect.x + (5. * scale).round() as u32;
                let y = rect.y + (rect.height - h) / 2;
                rects.push(chrome_fill(PaneRect { x, y, width: w, height: h }, accent));
            }
            if let Some(button) =
                chrome_close_rect(rect, scale).filter(|button| Some(*button) == hovered_close)
            {
                rects.push(close_highlight(button, scale, close_bg));
            }
        }

        unsafe { gl::Disable(gl::SCISSOR_TEST) };
        self.renderer.draw_rects(&size, &glyph_cache.font_metrics(), rects);

        let titles: Vec<_> = headers.iter().map(|(_, title, _)| clean_title(title)).collect();
        let mut counts = HashMap::new();
        for title in &titles {
            *counts.entry(title.as_ref()).or_insert(0) += 1;
        }
        let inset = (12. * scale).round() as u32;
        let rule = scale.round().max(1.) as u32;
        for (index, (&(rect, _, focused), title)) in headers.iter().zip(&titles).enumerate() {
            let colors = if focused { (fg, active) } else { (muted, inactive) };
            let right =
                chrome_close_rect(rect, scale).map_or(rect.x + rect.width, |button| button.x);
            let label = PaneRect {
                x: rect.x + inset,
                width: (right - rect.x).saturating_sub(inset + (6. * scale).round() as u32),
                height: rect.height.saturating_sub(rule),
                ..rect
            };
            let title = if counts[title.as_ref()] > 1 {
                Cow::Owned(format!("{}  {title}", index + 1))
            } else {
                Cow::Borrowed(title.as_ref())
            };
            draw_chrome_text(
                &mut self.renderer,
                glyph_cache,
                size.height(),
                label,
                &title,
                colors,
                false,
            );
            if let Some(button) = chrome_close_rect(rect, scale) {
                let colors =
                    if Some(button) == hovered_close { (fg, close_bg) } else { (muted, colors.1) };
                let button = PaneRect { height: button.height.saturating_sub(rule), ..button };
                draw_chrome_text(
                    &mut self.renderer,
                    glyph_cache,
                    size.height(),
                    button,
                    "×",
                    colors,
                    true,
                );
            }
        }
        unsafe { gl::Disable(gl::SCISSOR_TEST) };
    }

    pub fn draw_tab_bar(
        &mut self,
        labels: &[TabLabel<'_>],
        active: usize,
        layout: TabBarLayout,
        font: &Font,
        hovered_close: Option<PaneRect>,
    ) {
        if layout.height == 0 {
            return;
        }

        let size = self.size_info;
        let height = layout.height as f32;
        let scale = self.window.scale_factor as f32;
        let glyph_cache =
            chrome_glyph_cache(&mut self.tab_glyph_cache, &mut self.glyph_cache, font, scale);
        let metrics = glyph_cache.font_metrics();
        let rule = scale.round().max(1.).min(height);
        let background = self.colors[NamedColor::Background];
        let foreground = self.colors[NamedColor::Foreground];
        let strip = background.mix(foreground, 0.05);
        let selected = background.mix(foreground, 0.12);
        let divider = background.mix(foreground, 0.17);
        let muted = background.mix(foreground, 0.72);
        let close_bg = background.mix(foreground, 0.24);
        let accent = foreground.mix(self.colors[NamedColor::Blue], 0.45);

        let mut rects = vec![RenderRect::new(0., 0., size.width(), height, strip, 1.)];
        let selected_tab = layout.tab(active);
        if !selected_tab.is_empty() {
            rects.push(RenderRect::new(
                selected_tab.start as f32,
                0.,
                selected_tab.len() as f32,
                height,
                selected,
                1.,
            ));
        }
        rects.push(RenderRect::new(0., height - rule, size.width(), rule, divider, 1.));
        if !selected_tab.is_empty() {
            let inset = (6. * scale).round().min(selected_tab.len().saturating_sub(1) as f32 / 2.);
            rects.push(RenderRect::new(
                selected_tab.start as f32 + inset,
                height - rule,
                selected_tab.len() as f32 - 2. * inset,
                rule,
                accent,
                1.,
            ));
        }

        let dot = (4. * scale).round().max(1.);
        let inset = (8. * scale).round();
        for (index, label) in labels.iter().enumerate() {
            let tab = layout.tab(index);
            let width = tab.len() as f32;
            if let Some(button) =
                layout.close_rect(index, scale).filter(|button| Some(*button) == hovered_close)
            {
                rects.push(close_highlight(button, scale, close_bg));
            }
            if width > rule && index != active && index.checked_sub(1) != Some(active) && index > 0
            {
                let gap = (height * 0.26).floor();
                rects.push(RenderRect::new(
                    tab.start as f32,
                    gap,
                    rule,
                    height - 2. * gap,
                    divider,
                    1.,
                ));
            }
            let right = layout.close_rect(index, scale).map_or(tab.end, |rect| rect.x) as f32;
            if label.activity
                && index != active
                && right - tab.start as f32 >= 2. * inset + dot
                && height > dot
            {
                let x = right - inset - dot;
                let y = ((height - dot) / 2.).floor();
                let corner = (dot / 3.).floor();
                rects.push(RenderRect::new(x + corner, y, dot - 2. * corner, dot, accent, 1.));
                rects.push(RenderRect::new(x, y + corner, dot, dot - 2. * corner, accent, 1.));
            }
        }

        // The previous draw pass may still have a pane's scissor enabled.
        unsafe { gl::Disable(gl::SCISSOR_TEST) };
        self.renderer.draw_rects(&size, &metrics, rects);

        let titles: Vec<_> = labels.iter().map(|label| clean_title(label.title)).collect();
        let mut counts = HashMap::new();
        for title in &titles {
            *counts.entry(title.as_ref()).or_insert(0) += 1;
        }

        for (index, (label, title)) in labels.iter().zip(&titles).enumerate() {
            let tab = layout.tab(index);
            let active = index == active;
            let colors =
                (if active { foreground } else { muted }, if active { selected } else { strip });
            let close = layout.close_rect(index, scale);
            let right = close.map_or(tab.end, |rect| rect.x);
            let status_space = if label.activity && !active { (dot + inset) as u32 } else { 0 };
            let inset = inset as u32;
            let title = if counts[title.as_ref()] > 1 {
                Cow::Owned(format!("{}  {title}", index + 1))
            } else {
                Cow::Borrowed(title.as_ref())
            };
            let text_rect = PaneRect {
                x: tab.start + inset,
                y: 0,
                width: (right - tab.start).saturating_sub(2 * inset + status_space),
                height: layout.height.saturating_sub(rule as u32),
            };
            draw_chrome_text(
                &mut self.renderer,
                glyph_cache,
                size.height(),
                text_rect,
                &title,
                colors,
                true,
            );
            if let Some(rect) = close {
                let close_colors = if Some(rect) == hovered_close {
                    (foreground, close_bg)
                } else {
                    (muted, colors.1)
                };
                draw_chrome_text(
                    &mut self.renderer,
                    glyph_cache,
                    size.height(),
                    rect,
                    "×",
                    close_colors,
                    true,
                );
            }
        }
        unsafe { gl::Disable(gl::SCISSOR_TEST) };
    }
}

fn chrome_fill(rect: PaneRect, color: Rgb) -> RenderRect {
    RenderRect::new(rect.x as f32, rect.y as f32, rect.width as f32, rect.height as f32, color, 1.)
}

fn close_highlight(button: PaneRect, scale: f32, color: Rgb) -> RenderRect {
    let inset = (2. * scale).round().max(1.) as u32;
    chrome_fill(
        PaneRect {
            x: button.x + inset,
            y: button.y + inset,
            width: button.width.saturating_sub(2 * inset),
            height: button.height.saturating_sub(2 * inset),
        },
        color,
    )
}

fn draw_chrome_text(
    renderer: &mut Renderer,
    glyph_cache: &mut GlyphCache,
    framebuffer_height: f32,
    rect: PaneRect,
    text: &str,
    (fg, bg): (Rgb, Rgb),
    centered: bool,
) {
    let metrics = glyph_cache.font_metrics();
    let cell_width = (metrics.average_advance as f32).floor().max(1.);
    let cell_height = (metrics.line_height as f32).floor().max(1.);
    let columns = (rect.width as f32 / cell_width).floor() as usize;
    if columns == 0 || rect.height == 0 {
        return;
    }
    let text_width = text.width().min(columns) as f32 * cell_width;
    let inset = if centered { ((rect.width as f32 - text_width) / 2.).floor() } else { 0. };
    let size = SizeInfo::new(
        rect.width as f32 - inset,
        rect.height as f32,
        cell_width,
        cell_height,
        0.,
        ((rect.height as f32 - cell_height) / 2.).floor().max(0.),
        false,
    )
    .with_origin(rect.x as f32 + inset, rect.y as f32, framebuffer_height);
    renderer.resize(&size);
    unsafe {
        gl::Enable(gl::SCISSOR_TEST);
        gl::Scissor(rect.x as i32, size.viewport_y() as i32, rect.width as i32, rect.height as i32);
    }
    renderer.draw_string(
        Point::new(0, Column(0)),
        fg,
        bg,
        StrShortener::new(text, columns, ShortenDirection::Right, Some('…')),
        &size,
        glyph_cache,
    );
}

fn chrome_glyph_cache<'a>(
    chrome_cache: &'a mut Option<Result<GlyphCache, crossfont::Error>>,
    terminal_cache: &'a mut GlyphCache,
    font: &Font,
    scale: f32,
) -> &'a mut GlyphCache {
    let cache = chrome_cache.get_or_insert_with(|| {
        let mut font = font.clone().with_size(FontSize::new(TAB_FONT_POINTS).scale(scale));
        font.offset = Default::default();
        font.glyph_offset = Default::default();
        font.builtin_box_drawing = false;
        let cache = Rasterizer::new().and_then(|rasterizer| GlyphCache::new(rasterizer, &font));
        if let Err(err) = &cache {
            warn!(
                "operation=load_tab_font family={:?} scale={scale} error={err:?}",
                font.normal().family
            );
        }
        cache
    });
    match cache {
        Ok(cache) => cache,
        Err(_) => terminal_cache,
    }
}

fn clean_title(title: &str) -> Cow<'_, str> {
    let title = display_title(title.trim());
    if title.is_empty() || title.chars().all(char::is_control) {
        "Terminal".into()
    } else if title.chars().any(char::is_control) {
        title.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
    } else {
        title
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_tabs_ignore_unused_strip_space_and_preserve_narrow_window_hit_targets() {
        let compact = TabBarLayout::new(PhysicalSize::new(1000, 700), 1., 2);
        assert_eq!(compact.tab_at(223.9, 12.), Some(0));
        assert_eq!(compact.tab_at(224., 12.), Some(1));
        assert_eq!(compact.tab_at(448., 12.), None);
        let scaled = TabBarLayout::new(PhysicalSize::new(1000, 700), 1.5, 2);
        assert_eq!(scaled.height, 39);
        assert_eq!(scaled.tab_at(336., 12.), Some(1));
        let narrow = TabBarLayout::new(PhysicalSize::new(155, 700), 1., 3);
        for index in 0..3 {
            for x in narrow.tab(index) {
                assert_eq!(narrow.tab_at(f64::from(x), 12.), Some(index));
            }
        }
        assert_eq!(narrow.tab_at(0., f64::from(narrow.height)), None);
    }
}
