use harbor_widget::{
    KeyChord,
    input::event::{Key, Modifiers},
};

fn main() {
    let _ = KeyChord {
        key: Key::Character('A'), //~ ERROR[E0451] fields `key` and `modifiers` of struct `KeyChord` are private
        modifiers: Modifiers::default(),
    };
}
