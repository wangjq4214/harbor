use harbor_widget::scene::primitive::Color;
use harbor_widget::widgets::stack::Stack;
use harbor_widget::{Align, Alignment2D, Axis, Flex, Padding, SizedBox};

fn main() {
    SizedBox::width(1.0).unwrap().background = Some(Color::RED); //~ ERROR[E0616] field `background` of struct `SizedBox` is private
    Align::new(Alignment2D::CENTER).background = Some(Color::RED); //~ ERROR[E0616] field `background` of struct `Align` is private
    Padding::all(0.0).unwrap().background = Some(Color::RED); //~ ERROR[E0616] field `background` of struct `Padding` is private
    Flex::new(Axis::Horizontal).background = Some(Color::RED); //~ ERROR[E0616] field `background` of struct `harbor_widget::Flex` is private
    Stack::new().background = Some(Color::RED); //~ ERROR[E0616] field `background` of struct `Stack` is private
}
