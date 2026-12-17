//! Actionable server-disconnect recovery overlay.

use crate::appearance::design_system::{self as design, ControlRole, TextRole};
use harbor_app::{
    command::{AppCommand, AppCommandRequest},
    workspace::WorkspaceUiController,
};
use harbor_widget::{
    Button, Column, ComponentExt as _, CrossAxisAlignment, Icon, LucideIcon, MainAxisAlignment,
    Row, Separator, ThemeProvider,
    view::{BuildCx, View},
};

pub(crate) fn panel(cx: &mut BuildCx, controller: &WorkspaceUiController, reason: &str) -> View {
    let restart_dispatch = controller.dispatcher();
    let exit_dispatch = controller.dispatcher();
    let theme = design::theme(cx.theme());
    let secondary = design::control(cx, ControlRole::Secondary);
    let primary = design::control(cx, ControlRole::Primary);
    let content = harbor_widget::view! {
        Column::new()
            .shrink_wrap(true)
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .gap(12.0) => {
            Row::new()
                .cross_axis_alignment(CrossAxisAlignment::Center)
                .gap(10.0) => {
                Icon::new(LucideIcon::TriangleAlert)
                    .size(20.0)
                    .expect("valid icon size")
                    .foreground(design::WARNING)
                    .expect("valid warning color");
                design::text("Disconnected from Harbor Server", TextRole::Title);
            }
            design::text(
                format!(
                    "The background Harbor server connection was lost ({reason}). You can restart the server or exit."
                ),
                TextRole::Supporting,
            );
            Separator::horizontal().color(design::DIVIDER);
            Row::new()
                .main_axis_alignment(MainAxisAlignment::End)
                .gap(10.0) => {
                Button::text("Exit Harbor")
                    .style(secondary)
                    .unwrap()
                    .on_click(move |_| {
                        exit_dispatch.dispatch(AppCommandRequest::shortcut(
                            AppCommand::ExitHarbor,
                        ));
                    })
                    .keyed("disconnect-exit-harbor");
                Button::text("Restart Server")
                    .style(primary)
                    .unwrap()
                    .focus_handle(controller.disconnect_focus())
                    .on_click(move |_| {
                        restart_dispatch.dispatch(AppCommandRequest::shortcut(
                            AppCommand::RestartServer,
                        ));
                    })
                    .keyed("disconnect-restart-server");
            }
        }
    };
    let dialog =
        crate::appearance::modal_glass_dialog("disconnect-overlay", 480.0, None, 16.0, content);
    harbor_widget::view! {
        ThemeProvider::new(theme).expect("valid application theme") => {
            dialog;
        }
    }
}
