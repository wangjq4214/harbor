use harbor_widget::{
    EditableText, NotificationCard, Separator, Spacer, TextEditingController, TextField, view,
};

fn main() {
    let _ = view! { EditableText::new(TextEditingController::new("")) => {} }; //~ ERROR[E0277] EditableText: WithChildren
    let _ = view! { TextField::new(TextEditingController::new("")) => {} }; //~ ERROR[E0277] TextField: WithChildren
    let _ = view! { NotificationCard::new("message", || {}) => {} }; //~ ERROR[E0277] NotificationCard: WithChildren
    let _ = view! { Separator::horizontal() => {} }; //~ ERROR[E0277] harbor_widget::Separator: WithChildren
    let _ = view! { Spacer::new() => {} }; //~ ERROR[E0277] Spacer: WithChildren
}
