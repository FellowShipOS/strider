//! Which item or place is at a point in the window. During another program's
//! drag no pointer events come, so the widgets are asked where they are.

use iced::advanced::widget::operation::{Operation, Outcome, Scrollable};
use iced::advanced::widget::{Id, operate};
use iced::{Point, Rectangle, Task, Vector};

/// Asked for by `Files::under`, in the order the candidates were given.
pub fn find(at: Point, candidates: Vec<Id>) -> Task<Option<usize>> {
    operate(Find { at, candidates, found: None, shown: true, moved: Vector::ZERO, next: None })
}

struct Find {
    at: Point,
    candidates: Vec<Id>,
    found: Option<usize>,
    /// Whether the point is in sight in every list around here.
    shown: bool,
    /// How far the lists around here are scrolled.
    moved: Vector,
    /// A list about to be gone into: whether the point is in it, its scroll.
    next: Option<(bool, Vector)>,
}

impl Operation<Option<usize>> for Find {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<Option<usize>>)) {
        let (shown, moved) = (self.shown, self.moved);
        if let Some((inside, scroll)) = self.next.take() {
            self.shown &= inside;
            self.moved += scroll;
        }
        if self.shown {
            operate(self);
        }
        (self.shown, self.moved) = (shown, moved);
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if let Some(i) = id.and_then(|id| self.candidates.iter().position(|c| c == id)) {
            if self.shown && bounds.contains(self.at + self.moved) {
                self.found = Some(i);
            }
        }
    }

    fn scrollable(&mut self, _: Option<&Id>, bounds: Rectangle, _: Rectangle, translation: Vector, _: &mut dyn Scrollable) {
        self.next = Some((bounds.contains(self.at + self.moved), translation));
    }

    fn finish(&self) -> Outcome<Option<usize>> {
        Outcome::Some(self.found)
    }
}
