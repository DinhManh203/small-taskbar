//! Tầng hiển thị: cửa sổ nổi bo góc 4 px, kính mờ Translucent (`HostBackdropBrush`),
//! lò xo GPU, menu chuột phải và tooltip.

pub mod bar;
pub mod control;
pub mod glass;
mod glyph;
pub mod icons;
pub mod motion;
pub mod painter;
pub mod popup;
pub mod preview;
pub mod spring;
pub mod start;
pub mod text;

pub use bar::{BarEvent, BarView, BarWindow, Placement, run};
pub use control::{ControlAction, ControlStyle, ControlWindow, Panel};
pub use start::{StartStyle, StartWindow};
