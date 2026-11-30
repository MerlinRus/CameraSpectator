#![forbid(unsafe_code)]
//! Parking camera capture, calibrated detection and annotation.
pub mod camera;
pub mod draw;
pub mod geometry;
mod resize;
pub mod vision;
pub mod web;
