//! Display rendering and screens for the DPS-150 firmware.
//!
//! `no_std` and hardware independent: everything draws through the [`Canvas`] trait,
//! which the firmware implements for the ST7789 and the host simulator implements
//! for a framebuffer.
#![no_std]

pub mod canvas;
pub mod diag;
pub mod meas;
pub mod presets;
pub mod settings;
pub mod style;
pub mod dash;
pub mod font;
pub mod fonts;
pub mod gfx;
pub mod text;

pub use canvas::{Canvas, rgb565};
