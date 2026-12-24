//! Canonical reactive and editing state facade.
//!
//! Groups pull-based reactive primitives ([`Signal`], [`Store`],
//! [`Dispatcher`]) together with text editing controllers and value types.

pub use crate::signal::Signal;
pub use crate::store::{Dispatcher, Store};
pub use crate::text_editing::{TextEditingController, TextEditingValue, TextSelection};
