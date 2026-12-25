//! What other programs may ask the viewer for: to show a study, a series or the studies of a
//! patient. There is no way to delete, send, export, fetch or change anything.
//!
//! They ask in two ways, both off until the user switches them on:
//!
//! * [`address`]: a link such as `dicom-viewer://?methodName=DisplayStudy&…`. Anybody can have
//!   made it, also a web page, so the user is asked before anything is shown.
//! * [`Server`]: XML-RPC, as Horos has it, on this computer alone, and only with a token that
//!   the user has given to the other program.
//!
//! Whatever comes in can have values of a patient, so none of it is in an error or in `Debug`.

pub mod links;
mod order;
mod rpc;
mod server;
#[cfg(test)]
mod tests;

pub use order::{Order, SCHEMES, Wrong, address};
pub use rpc::{Answer, NotDone};
pub use server::{Asked, Server, new_token};
