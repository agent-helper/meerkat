use gpui_kit::{
    AnyWindowHandle, App, DEFAULT_WINDOW_SIZE, Entity, Pixels, Render, Size, TestAppContext,
    Window, base::Root,
};

pub(crate) fn open_window<V: Render>(
    cx: &mut TestAppContext,
    size: Option<Size<Pixels>>,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
) -> (AnyWindowHandle, Entity<V>) {
    let size = size.unwrap_or_else(|| {
        cx.read(|cx| {
            cx.primary_display()
                .map_or(DEFAULT_WINDOW_SIZE, |display| display.default_bounds().size)
        })
    });
    let mut content = None;
    let window = cx.open_window(size, |window, cx| {
        let view = build(window, cx);
        content = Some(view.clone());
        Root::new(view, window, cx)
    });
    (window.into(), content.expect("the window ran its builder"))
}
