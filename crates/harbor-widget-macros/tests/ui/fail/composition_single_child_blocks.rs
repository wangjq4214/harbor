use harbor_widget::{ActionHandler, ActionOutcome, Focus, ShortcutMap, TextLabel, view};
fn main() {
    let _ = view! { Focus::new() => { TextLabel::new("a"); TextLabel::new("b"); } }; //~ ERROR[E0277] SingleChild: AcceptsChildCount<2>
    let _ = view! { ShortcutMap::<u8>::new() => { TextLabel::new("a"); TextLabel::new("b"); } }; //~ ERROR[E0277] SingleChild: AcceptsChildCount<2>
    let _ = view! { ActionHandler::new(|_: u8| ActionOutcome::Consumed) => { TextLabel::new("a"); TextLabel::new("b"); } }; //~ ERROR[E0277] SingleChild: AcceptsChildCount<2>
}
