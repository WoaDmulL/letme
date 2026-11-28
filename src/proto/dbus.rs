//! D-Bus. `letme` writes little-endian and reads both byte orders.

pub(crate) mod address;
mod message;
mod rule;
pub(crate) mod sasl;
mod value;

pub(crate) use message::{Kind, Message, NO_REPLY_EXPECTED, PREAMBLE, message_length, unix_fds};
pub(crate) use rule::Rule;
pub(crate) use value::Value;
