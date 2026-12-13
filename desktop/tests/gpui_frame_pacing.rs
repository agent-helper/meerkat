#![cfg(target_os = "macos")]

use gpui_kit::{
    AppContext, EmptyView, RequestFrameOptions, TestAppContext, VisualTestContext, WindowOptions,
    px, size,
};
use std::{cell::Cell, rc::Rc, time::Duration};

#[gpui_kit::test]
async fn inactive_resize_draws_new_sizes_then_resumes_throttling(cx: &mut TestAppContext) {
    let handle = cx
        .update(|cx| {
            cx.open_window(
                WindowOptions {
                    inactive_frame_interval: Some(Duration::from_secs(3600)),
                    ..Default::default()
                },
                |_, cx| cx.new(|_| EmptyView),
            )
        })
        .await
        .unwrap()
        .into();

    VisualTestContext::from_window(handle, cx).deactivate_window();
    cx.simulate_window_frame_request(
        handle,
        RequestFrameOptions {
            force_render: true,
            require_presentation: true,
            ..Default::default()
        },
    );
    for (width, should_run) in [(500., true), (600., true), (600., false)] {
        let ran = Rc::new(Cell::new(false));
        cx.update_window(handle, |_, window, _| {
            assert!(!window.is_window_active());
            let ran = ran.clone();
            window.on_next_frame(move |_, _| ran.set(true));
        })
        .unwrap();
        cx.simulate_window_resize(handle, size(px(width), px(400.)));
        cx.simulate_window_frame_request(
            handle,
            RequestFrameOptions {
                force_render: true,
                ..Default::default()
            },
        );
        assert_eq!(ran.get(), should_run);
    }
}
