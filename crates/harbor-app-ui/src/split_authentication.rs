//! Presentation for the unpublished split-authentication modal.

use harbor_app::{
    command::{AppCommand, AppCommandRequest},
    terminal_view::terminal_widget,
    workspace::{SplitAuthentication, WorkspaceUiController},
};
use harbor_widget::{
    Focus, FocusScope, SizedBox,
    view::{BuildCx, View},
};

pub(crate) fn render(
    _cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    auth: &SplitAuthentication,
    generation: u64,
) -> View {
    let dispatcher = ui.dispatcher();
    let target = auth.target;
    let allocation = auth.allocation.clone();
    let observe = harbor_widget::LayoutObserver::new(move |rect| {
        *allocation.lock().expect("authentication allocation") = Some(rect);
    });
    harbor_widget::view! { FocusScope::new().modal(true) => { harbor_widget::Column::new() => {
        harbor_widget::Row::new() => {
            harbor_widget::TextLabel::new("Starting split — authenticate in this reserved session");
            harbor_widget::Button::text("Cancel").on_click(move |_| {
                dispatcher.dispatch(AppCommandRequest::popup(AppCommand::CancelSplit(target), generation));
            });
        }
        SizedBox::height(240.0).expect("valid authentication height") => {
            observe => { Focus::new().focus_handle(auth.focus) => { terminal_widget(auth.bridge.clone()); } }
        }
    } } }
}
