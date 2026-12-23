//! How the sections of a game's page move when the view options change their order.

use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::appearance::Block;

use crate::theme;
use crate::ui::flip::{flip, Flip, Places};

#[derive(Clone, Default)]
pub(in crate::collection) struct Arrangement {
    /// Changes with the order and with what is shown: the sections slide to their new places.
    pub epoch: u64,
    /// Where each section is, by [`block_key`].
    pub places: Places,
    /// The section with a frame: the one dragged, or just shown.
    pub lit: Option<SharedString>,
}

/// The name of a section in [`Arrangement`].
pub(in crate::collection) fn block_key(block: &Block) -> SharedString {
    match block {
        Block::Own(s) => s.as_str().into(),
        Block::Ext(id) => id.clone().into(),
    }
}

impl Arrangement {
    pub(super) fn place(&self, block: &Block, section: AnyElement) -> Flip {
        let key = block_key(block);
        let frame = (self.lit.as_ref() == Some(&key)).then(|| {
            let frame = div()
                .absolute()
                .top(px(-10.))
                .bottom(px(-10.))
                .left(px(-10.))
                .right(px(-10.))
                .rounded(px(theme::R_TILE))
                .border_2()
                .border_color(theme::accent());
            if theme::animations() {
                frame.with_animation("section-lit", Animation::new(Duration::from_millis(150)), |el, t| el.opacity(t)).into_any_element()
            } else {
                frame.into_any_element()
            }
        });
        // Only the section with a frame is wrapped: one more column left to
        // stretch has everything in the section measured again on every frame.
        let section = match frame {
            Some(frame) => div().relative().flex().flex_col().min_w_0().child(section).child(frame).into_any_element(),
            None => section,
        };
        flip(key, self.epoch, &self.places, section)
    }
}
