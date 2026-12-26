//! Batch cleanup, shared by the command line and the Batch window.
mod clean;
mod options;
mod settings;
pub mod window;
mod worker;

pub use options::Options;
pub use settings::Settings;
pub use worker::{Batch, Event, generated};
