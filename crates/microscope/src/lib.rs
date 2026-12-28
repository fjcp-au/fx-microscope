//! fx-microscope (MICS): the terminal UI for the MICA agent core --- a client
//! of its JSONL protocol (docs/protocol.md), as Macroscope is --- a text one,
//! for one agent. It spawns the core binary (`fx-microharness`, no mode
//! flags) as its child, hands each of the core's lines to `route`: an
//! event line it draws, a gate request line it asks the human and answers
//! with a reply line. The separator state machine, the colours, the
//! templates, readline and the human's own `$`/`$$` runs all live here; this
//! crate depends on nothing of the agent's but the protocol, so the wire is
//! the only way in.

pub mod align;
pub mod ask;
pub mod cache;
pub mod child_utils;
pub mod clean;
pub mod data;
pub mod host;
pub mod input;
pub mod limits;
pub mod live;
pub mod logging;
pub mod markdown;
pub mod oneshot;
pub mod osc;
pub mod output;
pub mod render;
pub mod replay;
pub mod route;
mod settings;
pub mod shell;
pub mod style;

pub use settings::{configure, settings, Settings};
