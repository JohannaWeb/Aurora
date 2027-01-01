//! CSS animations and transitions: the time they run on and their events.

use std::time::Instant;

use blitz_dom::AnimationEventKind;
use blitz_traits::time::Timestamp;
use style::selector_parser::PseudoElement;

use super::BlitzDocument;
use crate::dom::NodePtr;

/// An event of an animation or transition, to fire at `target`.
pub(crate) struct AnimationEvent {
    pub(crate) kind: AnimationEventKind,
    pub(crate) target: NodePtr,
    /// `::before`, `::after`, or empty for the target itself.
    pub(crate) pseudo: &'static str,
    /// The animation's name or the transition's property.
    pub(crate) name: String,
    pub(crate) elapsed: f64,
}

impl BlitzDocument {
    /// Starts a frame at `now`: running animations and transitions move on to
    /// it when styles are next computed. Returns whether there are any.
    pub(crate) fn begin_frame(&mut self, now: Instant) -> bool {
        let time = Timestamp::from_duration(now.saturating_duration_since(self.created));
        if time > self.inner().frame_time() {
            self.inner_mut().set_frame_time(time);
        }
        let animating = self.is_animating();
        if animating {
            self.inner_mut().tick_animations();
            self.needs_resolve = true;
        }
        animating
    }

    pub(crate) fn is_animating(&self) -> bool {
        self.inner().is_animating() || self.inner().has_animation_events()
    }

    pub(crate) fn take_animation_events(&mut self) -> Vec<AnimationEvent> {
        let events = self.inner_mut().take_animation_events();
        events
            .into_iter()
            .filter_map(|event| {
                Some(AnimationEvent {
                    kind: event.kind,
                    target: self.dom_node_for_blitz_id(event.node_id)?,
                    pseudo: match event.pseudo {
                        Some(PseudoElement::Before) => "::before",
                        Some(PseudoElement::After) => "::after",
                        _ => "",
                    },
                    name: event.name,
                    elapsed: event.elapsed_time,
                })
            })
            .collect()
    }
}
