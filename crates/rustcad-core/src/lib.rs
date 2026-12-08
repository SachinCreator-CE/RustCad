//! RustCAD core: a small, fast 2D CAD kernel driven by a terse command language.

pub mod aci;
pub mod cmd;
pub mod doc;
pub mod dxf;
pub mod fillet;
pub mod fmt;
pub mod geom;
pub mod io;
#[cfg(feature = "png")]
pub mod png;
pub mod snap;
pub mod solid;
pub mod svg;

pub use cmd::{run, Out, HELP};
pub use doc::{Doc, Entity, Layer};
pub use geom::{v2, BBox, Shape, V2};
