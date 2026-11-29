//! Hardware independent DPS-150 logic: parsing of the stock settings/calibration page
//! and the conversions between ADC/PWM values and physical units.
#![no_std]

pub mod calib;
pub mod config;
pub mod input;
pub mod limits;
pub mod meas;
pub mod melody;
pub mod protect;
pub mod scpi;
pub mod setpoint;
pub mod stock;
