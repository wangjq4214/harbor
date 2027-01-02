use crate::input::event::{Key, Modifiers};
use crate::scene::primitive::Color;
use crate::view::View;
use crate::widgets::{
    ActionHandler, ActionOutcome, FocusScope, KeyChord, ModalBarrier, Portal, ShortcutMap, Stack,
};
use std::rc::Rc;

#[derive(Clone, Copy)]
struct DismissOverlayAction;

pub(super) fn wrap_escape_dismiss(
    content: View,
    dismiss_on_escape: bool,
    on_dismiss: Option<Rc<dyn Fn()>>,
) -> View {
    let Some(on_dismiss) = on_dismiss.filter(|_| dismiss_on_escape) else {
        return content;
    };
    crate::view! {
        ActionHandler::new(move |_: DismissOverlayAction| {
            on_dismiss();
            ActionOutcome::Consumed
        }) => {
            ShortcutMap::new().bind(
                KeyChord::new(Key::Escape, Modifiers::default()),
                DismissOverlayAction,
            ) => {
                content;
            }
        }
    }
}

pub(super) fn portal_overlay_shell(
    modal: bool,
    barrier: bool,
    barrier_color: Color,
    block_scroll: bool,
    on_dismiss: Option<Rc<dyn Fn()>>,
    content: View,
) -> View {
    let barrier_view = barrier.then(|| {
        let mut b = ModalBarrier::new()
            .color(barrier_color)
            .expect("validated overlay barrier color")
            .block_scroll(block_scroll);
        if let Some(on_dismiss) = on_dismiss {
            b = b.on_dismiss(move || on_dismiss());
        }
        b
    });
    let body = crate::view! {
        Stack::new() => {
            if let Some(barrier) = barrier_view {
                barrier;
            }
            content;
        }
    };
    let body = if modal {
        crate::view! {
            FocusScope::new().modal(true) => {
                body;
            }
        }
    } else {
        body
    };
    crate::view! {
        Portal::new() => {
            body;
        }
    }
}
