//! Code shared by `island.exe` (the overlay) and `islandctl.exe` (the command-line helper).

pub mod client;
pub mod paths;

/// Local port the overlay listens on (127.0.0.1 only).
pub const PORT: u16 = 47823;
