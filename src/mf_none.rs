//! Only Windows brings its own decoders (see mf.rs); elsewhere LiteWA has just the built-in ones.

use anyhow::{Result, bail};
use std::path::Path;
use std::sync::atomic::AtomicBool;

pub struct Info {
    pub secs: f64,
    pub w: usize,
    pub h: usize,
}

const NO: &str = "LiteWA has no codec for this file";

pub fn info(_: &Path) -> Result<Info> {
    bail!(NO)
}
pub fn play(_: &Path, _: f64, _: u32, _: &dyn Fn() -> bool, _: &mut dyn FnMut(f64, &dyn Fn() -> (usize, usize, Vec<u8>)) -> bool) -> Result<()> {
    bail!(NO)
}
pub fn sound(_: &Path, _: f64, _: &dyn Fn() -> bool) -> Result<(Vec<f32>, f64)> {
    bail!(NO)
}
pub fn convert(_: &Path, _: &Path, _: u32, _: &AtomicBool, _: &dyn Fn(f64)) -> Result<()> {
    bail!(NO)
}
pub fn picture(_: &[u8]) -> Result<image::RgbaImage> {
    bail!(NO)
}
