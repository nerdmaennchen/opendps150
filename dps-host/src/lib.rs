//! Host side tool for FNIRSI DPS-150 power supplies running the open firmware:
//! command line, TUI, web UI and MCP server, for any number of connected devices.

pub mod backend;
pub mod calibrate;
pub mod device;
pub mod firmware;
pub mod mcp;
pub mod tui;
pub mod web;
