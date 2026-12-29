//! Tầng hiển thị: cửa sổ nổi bo góc 4 px, kính mờ Translucent (`HostBackdropBrush`),
//! lò xo GPU, menu chuột phải và tooltip.

pub mod bar;
pub mod glass;
pub mod painter;
pub mod popup;
pub mod spring;
pub mod start;
pub mod text;

pub use bar::{BarEvent, BarView, BarWindow, Placement, run};
pub use start::{StartStyle, StartWindow};
