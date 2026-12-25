use harbor_widget::{fiber::FiberId, signal::Signal};

fn subscribe(signal: &Signal<u32>, fiber: FiberId) {
    signal.subscribe(fiber); //~ ERROR[E0624] method `subscribe` is private
    signal.unsubscribe(fiber); //~ ERROR[E0624] method `unsubscribe` is private
}

fn main() {}
