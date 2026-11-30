//! Rubber-band (selector box) drag selection for Strider's Icon and List views.
//!
//! Pressing and dragging on empty space draws a translucent selection rectangle
//! clipped to the view area and selects intersecting items live against the
//! selection snapshot captured at the start of the gesture:
//! - Plain drag replaces the selection (and a click below the threshold clears it).
//! - Shift+drag adds to the starting selection.
//! - Ctrl+drag toggles items relative to the starting selection.
//! - Escape cancels the drag and restores the starting selection.
//! - Dragging near or past the top/bottom edge auto-scrolls the view.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{self, Tree, Widget};
use iced::advanced::{Clipboard, Shell, overlay};
use iced::{Background, Border, Color, Element, Event, Length, Point, Rectangle, Shadow, Size, Vector, mouse};

use crate::prefs::ViewKind;
use crate::{style, view};

/// Pointer travel in pixels before an empty-space press becomes a selector box.
pub const DRAG_THRESHOLD: f32 = 6.0;
/// Distance from the top/bottom viewport edge where auto-scrolling engages.
pub const EDGE_ZONE: f32 = 36.0;
/// Base scroll speed at the viewport boundary (pixels per ~16 ms tick).
const EDGE_SPEED: f32 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Replace,
    Add,
    Toggle,
}

impl Mode {
    pub fn from_modifiers(ctrl: bool, shift: bool) -> Self {
        if ctrl {
            Mode::Toggle
        } else if shift {
            Mode::Add
        } else {
            Mode::Replace
        }
    }
}

#[derive(Debug, Clone)]
pub struct Marquee {
    /// Scrollable view area's bounds in window coordinates.
    pub viewport: Rectangle,
    /// Anchor point in content coordinates (x relative to viewport left, y relative to content top).
    pub anchor_content: Point,
    /// Initial pointer position in window coordinates (for threshold check).
    pub start_window: Point,
    /// Latest pointer position in window coordinates.
    pub current_window: Point,
    /// Becomes true once pointer travel exceeds `DRAG_THRESHOLD`.
    pub active: bool,
    /// Selection snapshot when the gesture started.
    pub base_selected: Vec<bool>,
    /// Keyboard anchor snapshot when the gesture started.
    pub base_anchor: Option<usize>,
    /// Modifier mode captured when the gesture started.
    pub mode: Mode,
}

/// Geometry inputs for hit-testing and auto-scrolling in either view.
#[derive(Debug, Clone, Copy)]
pub struct LayoutInfo {
    pub view: ViewKind,
    pub zoom: usize,
    pub columns: usize,
    pub count: usize,
    pub viewport_w: f32,
    pub viewport_h: f32,
}

impl LayoutInfo {
    /// Total scrollable content height in pixels.
    pub fn content_height(&self) -> f32 {
        match self.view {
            ViewKind::Icons => {
                let rows = self.count.div_ceil(self.columns.max(1));
                let step = view::cell_height(self.zoom) + view::GRID_GAP;
                view::GRID_PAD * 2.0 + rows as f32 * step + view::BOTTOM_PAD
            }
            ViewKind::List => {
                let h = view::list_row_height(self.zoom);
                self.count as f32 * h + view::BOTTOM_PAD
            }
        }
    }

    /// Maximum valid vertical scroll offset.
    pub fn max_scroll_y(&self) -> f32 {
        (self.content_height() - self.viewport_h).max(0.0)
    }

    /// Bounding box of item `i` in content coordinates.
    pub fn item_rect(&self, i: usize) -> Rectangle {
        match self.view {
            ViewKind::Icons => {
                let cols = self.columns.max(1);
                let w = view::cell_width(self.zoom);
                let h = view::cell_height(self.zoom);
                let step = h + view::GRID_GAP;
                let r = i / cols;
                let c = i % cols;
                Rectangle {
                    x: view::GRID_PAD + c as f32 * w,
                    y: view::GRID_PAD + r as f32 * step,
                    width: w,
                    height: h,
                }
            }
            ViewKind::List => {
                let h = view::list_row_height(self.zoom);
                Rectangle {
                    x: 0.0,
                    y: i as f32 * h,
                    width: self.viewport_w.max(1.0),
                    height: h,
                }
            }
        }
    }
}

impl Marquee {
    pub fn start(
        viewport: Rectangle,
        local_pos: Point,
        scroll_y: f32,
        base_selected: Vec<bool>,
        base_anchor: Option<usize>,
        mode: Mode,
    ) -> Self {
        let start_window = Point::new(viewport.x + local_pos.x, viewport.y + local_pos.y);
        let anchor_content = Point::new(local_pos.x, local_pos.y + scroll_y);
        Self {
            viewport,
            anchor_content,
            start_window,
            current_window: start_window,
            active: false,
            base_selected,
            base_anchor,
            mode,
        }
    }

    /// Update the pointer position; returns true once the drag is active.
    pub fn update_cursor(&mut self, window_pos: Point) -> bool {
        self.current_window = window_pos;
        if !self.active
            && (window_pos.x - self.start_window.x).hypot(window_pos.y - self.start_window.y) >= DRAG_THRESHOLD
        {
            self.active = true;
        }
        self.active
    }

    /// Selection rectangle in content coordinates (clamped horizontally to viewport).
    pub fn content_rect(&self, scroll_y: f32, content_height: f32) -> Rectangle {
        let cur_x = (self.current_window.x - self.viewport.x).clamp(0.0, self.viewport.width.max(0.0));
        let cur_y = (self.current_window.y - self.viewport.y + scroll_y).clamp(0.0, content_height.max(self.viewport.height));
        let x0 = self.anchor_content.x.min(cur_x);
        let y0 = self.anchor_content.y.min(cur_y);
        let x1 = self.anchor_content.x.max(cur_x);
        let y1 = self.anchor_content.y.max(cur_y);
        Rectangle { x: x0, y: y0, width: (x1 - x0).max(1.0), height: (y1 - y0).max(1.0) }
    }

    /// Selection rectangle in viewport-local coordinates for rendering.
    pub fn viewport_rect(&self, scroll_y: f32, content_height: f32) -> Option<Rectangle> {
        if !self.active {
            return None;
        }
        let r = self.content_rect(scroll_y, content_height);
        Some(Rectangle {
            x: r.x,
            y: r.y - scroll_y,
            width: r.width,
            height: r.height,
        })
    }

    /// Compute the vertical scroll delta for one edge-scroll tick (~16 ms).
    pub fn edge_scroll_delta(&self) -> f32 {
        if !self.active || self.viewport.height <= 0.0 {
            return 0.0;
        }
        let top_edge = self.viewport.y + EDGE_ZONE;
        let bottom_edge = self.viewport.y + self.viewport.height - EDGE_ZONE;
        let y = self.current_window.y;
        if y < top_edge {
            let depth = (top_edge - y).clamp(0.0, EDGE_ZONE * 2.5);
            -(depth / EDGE_ZONE) * EDGE_SPEED
        } else if y > bottom_edge {
            let depth = (y - bottom_edge).clamp(0.0, EDGE_ZONE * 2.5);
            (depth / EDGE_ZONE) * EDGE_SPEED
        } else {
            0.0
        }
    }

    /// Apply one edge-scroll step, returning the new clamped `scroll_y` if it changed.
    pub fn step_scroll(&self, scroll_y: f32, layout: &LayoutInfo) -> Option<f32> {
        let delta = self.edge_scroll_delta();
        if delta.abs() < 0.01 {
            return None;
        }
        let next = (scroll_y + delta).clamp(0.0, layout.max_scroll_y());
        ((next - scroll_y).abs() > 0.01).then_some(next)
    }

    /// Compute the live selection vector against `base_selected` for `layout` at `scroll_y`.
    pub fn compute_selection(&self, scroll_y: f32, layout: &LayoutInfo) -> Vec<bool> {
        let box_rect = self.content_rect(scroll_y, layout.content_height());
        (0..layout.count)
            .map(|i| {
                let hit = rects_intersect(&layout.item_rect(i), &box_rect);
                let base = self.base_selected.get(i).copied().unwrap_or(false);
                match self.mode {
                    Mode::Replace => hit,
                    Mode::Add => base || hit,
                    Mode::Toggle => base ^ hit,
                }
            })
            .collect()
    }
    /// Cancel the drag (Escape): restore the selection and anchor captured at press.
    pub fn cancel(self, selected: &mut Vec<bool>, anchor: &mut Option<usize>) {
        if self.base_selected.len() == selected.len() {
            *selected = self.base_selected;
        }
        *anchor = self.base_anchor;
    }

    /// Finish the gesture on button release: a sub-threshold plain click clears
    /// selection; an active drag keeps the live selection and updates `anchor`.
    pub fn finish(self, selected: &mut [bool], anchor: &mut Option<usize>) {
        if !self.active {
            if self.mode == Mode::Replace {
                selected.fill(false);
                *anchor = None;
            }
        } else {
            *anchor = selected.iter().position(|s| *s);
        }
    }
}

fn rects_intersect(a: &Rectangle, b: &Rectangle) -> bool {
    a.x < b.x + b.width && a.x + a.width > b.x && a.y < b.y + b.height && a.y + a.height > b.y
}

/// Wraps the scrollable view area: catches uncaptured left/right clicks on
/// empty space and draws the active rubber-band rectangle clipped to the view.
pub struct MarqueeArea<'a, Message> {
    content: Element<'a, Message>,
    rect: Option<Rectangle>,
    on_press: Box<dyn Fn(Rectangle, Point) -> Message + 'a>,
    on_right_press: Message,
}

impl<'a, Message: Clone + 'a> MarqueeArea<'a, Message> {
    pub fn new(
        content: impl Into<Element<'a, Message>>,
        rect: Option<Rectangle>,
        on_press: impl Fn(Rectangle, Point) -> Message + 'a,
        on_right_press: Message,
    ) -> Self {
        Self {
            content: content.into(),
            rect,
            on_press: Box::new(on_press),
            on_right_press,
        }
    }
}

impl<'a, Message: Clone + 'a> Widget<Message, iced::Theme, iced::Renderer> for MarqueeArea<'a, Message> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        self.content.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        self.content.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content
            .as_widget_mut()
            .update(&mut tree.children[0], event, layout, cursor, renderer, clipboard, shell, viewport);
        if shell.is_event_captured() {
            return;
        }
        let bounds = layout.bounds();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(local) = cursor.position_in(bounds) {
                    shell.publish((self.on_press)(bounds, local));
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) if cursor.is_over(bounds) => {
                shell.publish(self.on_right_press.clone());
                shell.capture_event();
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_widget()
            .mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style_ctx: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content
            .as_widget()
            .draw(&tree.children[0], renderer, theme, style_ctx, layout, cursor, viewport);
        if let Some(r) = self.rect {
            let bounds = layout.bounds();
            let accent = style::c(style::colours().accent);
            let fill = Color { a: 0.20, ..accent };
            let stroke = Color { a: 0.85, ..accent };
            let quad_bounds = Rectangle {
                x: bounds.x + r.x,
                y: bounds.y + r.y,
                width: r.width,
                height: r.height,
            };
            use iced::advanced::Renderer as _;
            renderer.with_layer(bounds, |renderer| {
                renderer.fill_quad(
                    Quad {
                        bounds: quad_bounds,
                        border: Border { color: stroke, width: 1.5, radius: 3.0.into() },
                        shadow: Shadow::default(),
                        snap: true,
                    },
                    Background::Color(fill),
                );
            });
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }
}

impl<'a, Message: Clone + 'a> From<MarqueeArea<'a, Message>> for Element<'a, Message> {
    fn from(area: MarqueeArea<'a, Message>) -> Self {
        Element::new(area)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn icon_layout(count: usize, cols: usize) -> LayoutInfo {
        LayoutInfo {
            view: ViewKind::Icons,
            zoom: crate::prefs::NORMAL_ZOOM,
            columns: cols,
            count,
            viewport_w: 800.0,
            viewport_h: 400.0,
        }
    }

    fn list_layout(count: usize) -> LayoutInfo {
        LayoutInfo {
            view: ViewKind::List,
            zoom: crate::prefs::NORMAL_ZOOM,
            columns: 1,
            count,
            viewport_w: 800.0,
            viewport_h: 300.0,
        }
    }

    #[test]
    fn threshold_separates_click_from_drag() {
        let vp = Rectangle { x: 220.0, y: 120.0, width: 800.0, height: 400.0 };
        let mut m = Marquee::start(vp, Point::new(50.0, 50.0), 0.0, vec![true, false], Some(0), Mode::Replace);
        assert!(!m.update_cursor(Point::new(vp.x + 53.0, vp.y + 53.0)));
        assert!(m.viewport_rect(0.0, 600.0).is_none());
        assert!(m.update_cursor(Point::new(vp.x + 58.0, vp.y + 50.0)));
        assert!(m.viewport_rect(0.0, 600.0).is_some());
    }

    #[test]
    fn icon_view_modes_and_drag_back_behavior() {
        let layout = icon_layout(6, 3);
        let vp = Rectangle { x: 200.0, y: 100.0, width: 800.0, height: 400.0 };
        let w = view::cell_width(layout.zoom);
        let h = view::cell_height(layout.zoom);

        // Start in top-left padding, drag across items 0 and 1, then drag back over only item 0.
        let mut m = Marquee::start(vp, Point::new(4.0, 4.0), 0.0, vec![false; 6], None, Mode::Replace);
        m.update_cursor(Point::new(vp.x + view::GRID_PAD + w * 1.5, vp.y + view::GRID_PAD + h * 0.5));
        assert_eq!(m.compute_selection(0.0, &layout), vec![true, true, false, false, false, false]);
        // Dragging back off item 1 unselects item 1 predictably.
        m.update_cursor(Point::new(vp.x + view::GRID_PAD + w * 0.5, vp.y + view::GRID_PAD + h * 0.5));
        assert_eq!(m.compute_selection(0.0, &layout), vec![true, false, false, false, false, false]);

        // Shift (Add): keeps item 4 from base, adds items 0 and 1, dragging back keeps 4 and 0.
        let base = vec![false, false, false, false, true, false];
        let mut add = Marquee::start(vp, Point::new(4.0, 4.0), 0.0, base.clone(), Some(4), Mode::Add);
        add.update_cursor(Point::new(vp.x + view::GRID_PAD + w * 1.5, vp.y + view::GRID_PAD + h * 0.5));
        assert_eq!(add.compute_selection(0.0, &layout), vec![true, true, false, false, true, false]);
        add.update_cursor(Point::new(vp.x + view::GRID_PAD + w * 0.5, vp.y + view::GRID_PAD + h * 0.5));
        assert_eq!(add.compute_selection(0.0, &layout), vec![true, false, false, false, true, false]);

        // Ctrl (Toggle): base has item 0 selected; sweeping 0 and 1 unselects 0 and selects 1;
        // dragging back off 1 leaves 0 unselected and 1 back to false; dragging off both restores base.
        let base_ctrl = vec![true, false, false, false, false, false];
        let mut tog = Marquee::start(vp, Point::new(4.0, 4.0), 0.0, base_ctrl.clone(), Some(0), Mode::Toggle);
        tog.update_cursor(Point::new(vp.x + view::GRID_PAD + w * 1.5, vp.y + view::GRID_PAD + h * 0.5));
        assert_eq!(tog.compute_selection(0.0, &layout), vec![false, true, false, false, false, false]);
        tog.update_cursor(Point::new(vp.x + view::GRID_PAD + w * 0.5, vp.y + view::GRID_PAD + h * 0.5));
        assert_eq!(tog.compute_selection(0.0, &layout), vec![false, false, false, false, false, false]);
        tog.update_cursor(Point::new(vp.x + 10.0, vp.y + 10.0));
        assert_eq!(tog.compute_selection(0.0, &layout), base_ctrl);
    }

    #[test]
    fn list_view_selection_and_edge_scroll_both_views() {
        // List view with 40 items: starts at top gutter, drags to bottom edge -> scrolls down and selects scrolled items.
        let list = list_layout(40);
        let vp = Rectangle { x: 220.0, y: 150.0, width: 800.0, height: 300.0 };
        let mut m = Marquee::start(vp, Point::new(4.0, 4.0), 0.0, vec![false; 40], None, Mode::Replace);
        m.update_cursor(Point::new(vp.x + 120.0, vp.y + vp.height - 4.0));
        assert!(m.edge_scroll_delta() > 0.0);
        let mut scroll_y = 0.0;
        for _ in 0..30 {
            if let Some(next) = m.step_scroll(scroll_y, &list) {
                scroll_y = next;
            }
        }
        assert!(scroll_y > 100.0, "list view should edge-scroll down: {scroll_y}");
        let sel = m.compute_selection(scroll_y, &list);
        assert!(sel[0], "anchor row 0 stays selected after scrolling down");
        assert!(sel[15], "row scrolled into view is selected");
        assert!(!sel[39], "row far below box is not selected");

        // Moving pointer to top edge scrolls back up.
        m.update_cursor(Point::new(vp.x + 120.0, vp.y + 4.0));
        assert!(m.edge_scroll_delta() < 0.0);
        let before = scroll_y;
        scroll_y = m.step_scroll(scroll_y, &list).expect("should scroll upward");
        assert!(scroll_y < before);

        // Pointer in the middle stops edge-scrolling.
        m.update_cursor(Point::new(vp.x + 120.0, vp.y + vp.height * 0.5));
        assert_eq!(m.edge_scroll_delta(), 0.0);
        assert_eq!(m.step_scroll(scroll_y, &list), None);

        // Icon view with 60 items (20 rows of 3): bottom edge scrolls down and selects across rows.
        let icons = icon_layout(60, 3);
        let vp_i = Rectangle { x: 220.0, y: 150.0, width: 800.0, height: 400.0 };
        let mut mi = Marquee::start(vp_i, Point::new(4.0, 4.0), 0.0, vec![false; 60], None, Mode::Replace);
        mi.update_cursor(Point::new(vp_i.x + 400.0, vp_i.y + vp_i.height + 10.0));
        let mut scroll_i = 0.0;
        for _ in 0..30 {
            if let Some(next) = mi.step_scroll(scroll_i, &icons) {
                scroll_i = next;
            }
        }
        assert!(scroll_i > 100.0, "icon view should edge-scroll down: {scroll_i}");
        let sel_i = mi.compute_selection(scroll_i, &icons);
        assert!(sel_i[0] && sel_i[1] && sel_i[2], "top row selected");
        assert!(sel_i.iter().filter(|x| **x).count() > 12, "scrolled rows selected");

        // Clamps cleanly at max_scroll_y and 0.0.
        let mut at_max = icons.max_scroll_y();
        assert_eq!(mi.step_scroll(at_max, &icons), None);
        mi.update_cursor(Point::new(vp_i.x + 400.0, vp_i.y - 10.0));
        while let Some(next) = mi.step_scroll(at_max, &icons) {
            at_max = next;
        }
        assert_eq!(at_max, 0.0);
    }

    #[test]
    fn escape_cancels_and_click_clears_selection() {
        let layout = icon_layout(4, 2);
        let vp = Rectangle { x: 200.0, y: 100.0, width: 800.0, height: 400.0 };

        // Active drag cancelled by Esc restores starting selection and anchor.
        let mut selected = vec![false, true, false, true];
        let mut anchor = Some(1);
        let mut m = Marquee::start(vp, Point::new(4.0, 4.0), 0.0, selected.clone(), anchor, Mode::Replace);
        m.update_cursor(Point::new(vp.x + 80.0, vp.y + 80.0));
        selected = m.compute_selection(0.0, &layout);
        assert_eq!(selected, vec![true, false, false, false]);
        m.cancel(&mut selected, &mut anchor);
        assert_eq!(selected, vec![false, true, false, true]);
        assert_eq!(anchor, Some(1));

        // Sub-threshold plain click clears selection.
        let mut click = Marquee::start(vp, Point::new(4.0, 4.0), 0.0, selected.clone(), anchor, Mode::Replace);
        click.update_cursor(Point::new(vp.x + 6.0, vp.y + 6.0));
        click.finish(&mut selected, &mut anchor);
        assert_eq!(selected, vec![false, false, false, false]);
        assert_eq!(anchor, None);

        // Sub-threshold Shift/Ctrl click on empty space preserves selection.
        let mut selected_mod = vec![true, false, true, false];
        let mut anchor_mod = Some(0);
        let click_ctrl = Marquee::start(vp, Point::new(4.0, 4.0), 0.0, selected_mod.clone(), anchor_mod, Mode::Toggle);
        click_ctrl.finish(&mut selected_mod, &mut anchor_mod);
        assert_eq!(selected_mod, vec![true, false, true, false]);
        assert_eq!(anchor_mod, Some(0));
    }
}
