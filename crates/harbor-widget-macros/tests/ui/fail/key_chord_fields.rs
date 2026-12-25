use harbor_widget::{
    KeyChord,
    input::event::{Key, Modifiers},
};

fn main() {
    let mut chord = KeyChord::new(Key::Character('A'), Modifiers::default());
    let _ = chord.key; //~ ERROR[E0616] field `key` of struct `KeyChord` is private
    let _ = chord.modifiers; //~ ERROR[E0616] field `modifiers` of struct `KeyChord` is private
    chord.key = Key::Character('B'); //~ ERROR[E0616] field `key` of struct `KeyChord` is private
    chord.modifiers = Modifiers::default(); //~ ERROR[E0616] field `modifiers` of struct `KeyChord` is private
}
