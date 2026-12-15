use gpui_kit::*;

/// The frame's border, drawn inside its shadow (gpui-component's `window_border::BORDER_SIZE`).
const FRAME_BORDER: f32 = 1.;

/// Where the views are drawn, in window coordinates.
pub fn content_bounds(window: &Window) -> Bounds<Pixels> {
    // Only `window_border` sets the client inset (every frame, before the views render).
    let decorations = if window.client_inset().is_some() { window.window_decorations() } else { Decorations::Server };
    inset(window.viewport_size(), frame_insets(decorations, gpui_kit::component::window_paddings(window)))
}

/// The size of [`content_bounds`]: what layouts fit in.
pub fn content_size(window: &Window) -> Size<Pixels> {
    content_bounds(window).size
}

/// The window frame on each side: the shadow `paddings` gpui-component's `window_paddings` gives, plus the border on every side that is not tiled.
fn frame_insets(decorations: Decorations, paddings: Edges<Pixels>) -> Edges<Pixels> {
    let Decorations::Client { tiling } = decorations else {
        return Edges::all(px(0.));
    };
    let side = |pad: Pixels, tiled: bool| if tiled { pad } else { pad + px(FRAME_BORDER) };
    Edges {
        top: side(paddings.top, tiling.top),
        right: side(paddings.right, tiling.right),
        bottom: side(paddings.bottom, tiling.bottom),
        left: side(paddings.left, tiling.left),
    }
}

fn inset(viewport: Size<Pixels>, e: Edges<Pixels>) -> Bounds<Pixels> {
    let width = (viewport.width - e.left - e.right).max(px(0.));
    let height = (viewport.height - e.top - e.bottom).max(px(0.));
    Bounds { origin: point(e.left, e.top), size: size(width, height) }
}
