//! Exercise the production keymap, State transitions and focus policy without
//! starting a tray or Host worker in a headless window.
use super::{WorkspaceCommand, focus_pane, fork, workspace_keybindings};
use crate::{
    state::{Selection, State, fixtures},
    tray::Action,
};
use gpui_kit::{
    AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, Styled, TestAppContext, Window,
    component::input::{Textarea, TextareaState},
    div,
    prelude::FluentBuilder,
    test::TestWindowExt,
};
use std::collections::HashMap;

struct Workspace {
    state: State,
    inputs: HashMap<Selection, Entity<TextareaState>>,
    focus: FocusHandle,
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let key = self.state.chat.selection.as_ref().unwrap();
        div()
            .size_full()
            .track_focus(&self.focus)
            .key_context("MeerkatWorkspace")
            .on_action(cx.listener(|this, action: &WorkspaceCommand, window, cx| {
                if let WorkspaceCommand::StepTab(step) = action {
                    this.state.apply(Action::StepTab(*step));
                    let key = this.state.chat.selection.as_ref().unwrap();
                    focus_pane(&this.state, key, &this.inputs[key], &this.focus, window, cx);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .when(!fork::readonly(&self.state, key), |root| {
                root.child(Textarea::new(&self.inputs[key]))
            })
    }
}

#[gpui_kit::test]
fn repeated_ctrl_tab_crosses_readonly_panes_without_a_mouse_click(cx: &mut TestAppContext) {
    let (mut state, _directory) = fixtures::listing(
        vec![
            fixtures::held_summary(&fixtures::address("a"), "Read only A"),
            fixtures::held_summary(&fixtures::address("b"), "Read only B"),
            fixtures::summary(&fixtures::address("c"), "Writable"),
        ],
        vec![],
    );
    for id in ["a", "b", "c"] {
        state.apply(Action::Select(Selection::session(
            &fixtures::host(),
            &fixtures::address(id),
        )));
        state.apply(Action::PinTab);
    }
    let order = state.tab_order();
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.bind_keys(workspace_keybindings());
    });
    let (handle, view) = crate::gpui_test::open_window(cx, None, |window, cx| {
        cx.new(|cx| {
            let inputs = order
                .iter()
                .map(|key| (key.clone(), cx.new(|cx| TextareaState::new(window, cx))))
                .collect();
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            Workspace {
                state,
                inputs,
                focus,
            }
        })
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        for index in [0, 1, 2, 0, 1, 2] {
            window.press("ctrl-tab", cx);
            let workspace = view.read(cx);
            let key = &order[index];
            assert_eq!(workspace.state.chat.selection.as_ref(), Some(key));
            let expected_focus = if fork::readonly(&workspace.state, key) {
                workspace.focus.clone()
            } else {
                workspace.inputs[key].read(cx).focus_handle(cx)
            };
            assert!(expected_focus.is_focused(window));
        }
        window.press("ctrl-shift-tab", cx);
        assert_eq!(view.read(cx).state.chat.selection.as_ref(), Some(&order[1]));
    })
    .unwrap();
}

#[test]
fn appended_tab_scrolls_to_the_end_after_navigation_controls_take_space() {
    use super::tab_reveal_offset;
    use gpui_kit::{Bounds, point, px, size};

    let rect = |x, width| Bounds::new(point(px(x), px(0.)), size(px(width), px(30.)));
    let tab = rect(220., 90.);
    // Content ends at 350, including trailing space.
    assert_eq!(
        tab_reveal_offset(rect(0., 300.), tab, px(0.), px(50.), true),
        px(-50.)
    );
    assert_eq!(
        tab_reveal_offset(rect(0., 250.), tab, px(-50.), px(100.), true),
        px(-100.)
    );
    // In a narrow strip, keep the tab visible ahead of the trailing space.
    assert_eq!(
        tab_reveal_offset(rect(0., 100.), tab, px(0.), px(250.), true),
        px(-210.)
    );
    assert_eq!(
        tab_reveal_offset(rect(0., 400.), tab, px(0.), px(0.), true),
        px(0.)
    );
}

#[test]
fn restored_last_tab_scrolls_into_view_on_first_layout() {
    use super::TabReveal;
    use gpui_kit::{Bounds, point, px, size};

    let rect = |x, width| Bounds::new(point(px(x), px(0.)), size(px(width), px(30.)));
    let tab = rect(820., 120.);
    let mut reveal = TabReveal::default();
    // The restored selection is already active before the strip is first drawn.
    assert_eq!(
        reveal.offset(rect(0., 480.), tab, px(0.), px(500.), true),
        Some(px(-500.))
    );
    // Navigation controls reduce the viewport after overflow is measured.
    assert_eq!(
        reveal.offset(rect(0., 420.), tab, px(-500.), px(560.), true),
        Some(px(-560.))
    );
    // A manual scroll alone must not bring the strip back to the end.
    assert_eq!(
        reveal.offset(rect(0., 420.), tab, px(-100.), px(560.), true),
        None
    );
}

#[gpui_kit::test]
fn new_tab_button_follows_content_until_the_row_is_full(cx: &mut TestAppContext) {
    use gpui_kit::{ScrollHandle, StatefulInteractiveElement, px};

    struct Strip {
        width: f32,
        scroll: ScrollHandle,
        button: ScrollHandle,
        controls: bool,
    }
    impl Render for Strip {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let strip = div()
                .id("strip")
                .w_full()
                .min_w_0()
                .flex()
                .overflow_x_scroll()
                .track_scroll(&self.scroll)
                .child(div().flex_none().w(px(self.width)).h(px(24.)));
            div()
                .flex()
                .w(px(300.))
                .child(
                    super::tab_content_row()
                        .flex()
                        .child(super::tab_content_row().child(strip))
                        .when(self.controls, |row| row.child(div().flex_none().w(px(40.)))),
                )
                .child(
                    div()
                        .id("new-tab")
                        .flex_none()
                        .w(px(30.))
                        .track_scroll(&self.button),
                )
        }
    }

    cx.update(gpui_kit::init);
    let (handle, view) = crate::gpui_test::open_window(cx, None, |_, cx| {
        cx.new(|_| Strip {
            width: 100.,
            scroll: ScrollHandle::new(),
            button: ScrollHandle::new(),
            controls: false,
        })
    });
    cx.update_window(handle, |_, window, cx| {
        for (content, controls, viewport) in [
            (100., false, 100.),
            (270., false, 270.),
            (271., false, 270.),
            (600., true, 230.),
            (120., false, 120.),
        ] {
            view.update(cx, |strip, cx| {
                strip.width = content;
                strip.controls = controls;
                cx.notify();
            });
            window.render_frame(cx);
            let scroll = &view.read(cx).scroll;
            assert_eq!(
                scroll.bounds().size.width,
                px(viewport),
                "content width {content}"
            );
            let button_left = view.read(cx).button.bounds().left() - scroll.bounds().left();
            assert_eq!(button_left, px(content.min(270.)));
            assert_eq!(scroll.max_offset().x, px(content - viewport));
        }
    })
    .unwrap();
}
