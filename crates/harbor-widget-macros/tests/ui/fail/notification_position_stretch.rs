use harbor_widget::widgets::notification_card::NotificationCardPlacement;
use harbor_widget::{CrossAxisAlignment, NotificationCard, PositionAlignment};
fn main() {
    let _ = NotificationCardPlacement {
        horizontal: CrossAxisAlignment::Stretch, //~ ERROR[E0308] mismatched types
        vertical: PositionAlignment::Start,
        inset: 0.0,
    };
    let _ = NotificationCardPlacement {
        horizontal: PositionAlignment::Start,
        vertical: CrossAxisAlignment::Stretch, //~ ERROR[E0308] mismatched types
        inset: 0.0,
    };
    let _ = NotificationCard::new("", || {}).close_alignment(CrossAxisAlignment::Stretch); //~ ERROR[E0308] mismatched types
    let _ = NotificationCard::new("", || {}).close_alignment(CrossAxisAlignment::Stretch.into()); //~ ERROR[E0277] PositionAlignment: From<CrossAxisAlignment>
    let _ = PositionAlignment::Stretch; //~ ERROR[E0599] no variant, associated function, or constant named `Stretch` found for enum `PositionAlignment`
}
