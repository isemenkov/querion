mod block_on;
pub mod convert;
mod glyph_atlas;
mod gpu;
mod image;
mod quad;
mod renderer;
mod resize;
mod scene;
mod shape;
mod surface;
mod text;
mod text_draw;

pub use gpu::{Gpu, GpuError, OffscreenTarget, PresentChoice, choose_present_mode};
pub use image::{Image, ImageId};
pub use renderer::{RenderError, Renderer, Viewport};
pub use resize::resize;
pub use scene::{
    Base, Corner, CornerAt, ImageDraw, Layer, Quad, Rect, Rgba, Scene, Shape, TextRun,
    srgb_to_linear,
};
pub use surface::{DrawError, Drawn, WindowSurface};
pub use text::{
    Advances, Carets, ColorSpan, Face, ICON_FAMILY, ICONS, LineText, MIN_CACHE_LINES, ShapeStats,
    ShapedLine, TextSettings, TextSystem, is_icon,
};
pub use text_draw::TextDrawError;
