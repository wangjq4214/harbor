use harbor_widget::scene::primitive::Color;
use harbor_widget::{
    Icon, LucideIcon, TextEditingController, TextField, Theme, ThemeProvider, view,
};

fn main() {
    let _ = view! { Icon::new(LucideIcon::X).size(20.0).foreground(Color::RED); }; //~ ERROR[E0599] no method named `foreground` found for enum `Result<T, E>`
    let _ = ThemeProvider::new(Theme::default()).child(Icon::new(LucideIcon::X)); //~ ERROR[E0599] no method named `child` found for enum `Result<T, E>`
    let _ = TextField::new(TextEditingController::new("")).on_vertical_navigation(|_: bool| {}); //~ ERROR[E0631] type mismatch in closure arguments
}
