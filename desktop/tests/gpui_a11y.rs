#[path = "../src/gpui_test.rs"]
mod gpui_test;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AppContext, Bounds, Context, IntoElement, ListAlignment, ListOffset, ListState, ParentElement,
    Render, Role, Styled, TestAppContext, VisualTestContext, Window, canvas, div, list, point,
    prelude::*, px, size,
};
use gpui_kit::{
    Entity,
    component::input::{Textarea, TextareaState},
};

fn assert_valid_tree(tree: &serde_json::Value) {
    let nodes = tree["nodes"].as_object().unwrap();
    assert_eq!(
        tree["frame"]["node_count"].as_u64().unwrap() as usize,
        nodes.len()
    );
    let mut visited = std::collections::HashSet::new();
    let mut pending = vec![tree["root"].as_str().unwrap()];
    while let Some(id) = pending.pop() {
        assert!(visited.insert(id), "duplicate child or cycle: {id}");
        let node = nodes.get(id).expect("child refers to a missing node");
        if let Some(children) = node["children"].as_array() {
            pending.extend(children.iter().map(|child| child.as_str().unwrap()));
        }
    }
    assert_eq!(visited.len(), nodes.len(), "orphaned accessibility nodes");
}

struct AutoscrollFixture(ListState);

impl Render for AutoscrollFixture {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        list(self.0.clone(), |ix, _, _| {
            div()
                .id(ix)
                .role(Role::TextInput)
                .w_full()
                .h(px(30.))
                .when(ix == 2, |row| {
                    row.child(
                        canvas(
                            |bounds, window, _| {
                                window.request_autoscroll(Bounds::from_corners(
                                    point(bounds.left(), bounds.top() - px(30.)),
                                    point(bounds.right(), bounds.top() + px(5.)),
                                ));
                            },
                            |_, _, _, _| {},
                        )
                        .size_full(),
                    )
                })
                .into_any_element()
        })
        .size_full()
    }
}

struct ComposerFixture {
    list: ListState,
    input: Entity<TextareaState>,
}

impl Render for ComposerFixture {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let input = self.input.clone();
        list(self.list.clone(), move |ix, _, _| {
            if ix == 0 {
                div().h(px(160.)).into_any_element()
            } else {
                Textarea::new(&input).into_any_element()
            }
        })
        .size_full()
    }
}

#[gpui_kit::test]
fn focused_inline_textarea_autoscroll_keeps_accessibility(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (handle, view) =
        gpui_test::open_window(cx, Some(size(px(320.), px(180.))), |window, cx| {
            let input = cx.new(|cx| TextareaState::new(window, cx));
            cx.new(|_| ComposerFixture {
                list: ListState::new(2, ListAlignment::Top, px(0.)),
                input,
            })
        });
    VisualTestContext::from_window(handle, cx).simulate_accessibility_activation();
    cx.update_window(handle, |_, window, cx| {
        let input = view.read(cx).input.clone();
        input.update(cx, |input, cx| {
            input.set_value("regression composer", window, cx);
            input.focus(window, cx);
        });
        window.render_frame(cx);
        assert!(window.is_a11y_active());
        assert!(view.read(cx).list.logical_scroll_top().offset_in_item > px(0.));
        let tree: serde_json::Value =
            serde_json::from_str(&window.debug_a11y_tree_json().unwrap()).unwrap();
        assert_valid_tree(&tree);
        let focused = tree["gpui_focus"]
            .as_str()
            .expect("input has accessible focus");
        assert_eq!(
            tree["nodes"][focused]["aria"]["value"],
            "regression composer"
        );
    })
    .unwrap();
}

// A reveal request must discard the first prepaint, including its accessibility
// nodes, before registering the same rows at the corrected scroll position.
#[gpui_kit::test]
fn list_autoscroll_retries_accessible_row(cx: &mut TestAppContext) {
    let state = ListState::new(5, ListAlignment::Top, px(0.));
    let handle = cx.open_window(size(px(100.), px(60.)), |_, _| {
        AutoscrollFixture(state.clone())
    });
    VisualTestContext::from_window(handle.into(), cx).simulate_accessibility_activation();
    cx.update_window(handle.into(), |_, window, cx| {
        state.scroll_to(ListOffset {
            item_ix: 2,
            offset_in_item: px(0.),
        });
        window.render_frame(cx);
        assert!(window.is_a11y_active());
        assert_eq!(state.logical_scroll_top().item_ix, 1);
        let tree: serde_json::Value =
            serde_json::from_str(&window.debug_a11y_tree_json().unwrap()).unwrap();
        assert_valid_tree(&tree);
        assert_eq!(tree["nodes"].as_object().unwrap().len(), 3);
    })
    .unwrap();
}

struct NestedFixture(gpui_kit::FocusHandle);

fn prepaint_option(
    label: &'static str,
    active: bool,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> gpui_kit::AnyElement {
    let mut element = div()
        .id(label)
        .role(Role::ListBoxOption)
        .aria_label(label)
        .when(active, |element| element.aria_active_descendant())
        .size(px(20.))
        .into_any_element();
    element.prepaint_as_root(
        point(px(0.), px(0.)),
        size(px(20.).into(), px(20.).into()),
        window,
        cx,
    );
    element
}

impl Render for NestedFixture {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("parent")
            .role(Role::ListBox)
            .aria_label("parent")
            .track_focus(&self.0)
            .child(
                canvas(
                    |_, window, cx| {
                        // An inner commit must still be discarded by an outer rollback.
                        let _ = window.transact(|window| {
                            prepaint_option("discarded-outer", true, window, cx);
                            window
                                .transact(|window| {
                                    prepaint_option("discarded-inner-commit", false, window, cx);
                                    Ok::<_, ()>(())
                                })
                                .unwrap();
                            Err::<(), _>(())
                        });
                        // An inner rollback must preserve the outer ancestor and permit
                        // a new active descendant to be committed exactly once.
                        window
                            .transact(|window| {
                                let _ = window.transact(|window| {
                                    prepaint_option("discarded-inner-rollback", true, window, cx);
                                    Err::<(), _>(())
                                });
                                Ok::<_, ()>(prepaint_option("kept", true, window, cx))
                            })
                            .unwrap()
                    },
                    |_, mut element, window, cx| element.paint(window, cx),
                )
                .size_full(),
            )
            .size_full()
    }
}

#[gpui_kit::test]
fn nested_prepaint_transactions_restore_children_and_active_descendant(cx: &mut TestAppContext) {
    let handle = cx.add_window(|window, cx| {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        NestedFixture(focus)
    });
    VisualTestContext::from_window(handle.into(), cx).simulate_accessibility_activation();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let tree: serde_json::Value =
            serde_json::from_str(&window.debug_a11y_tree_json().unwrap()).unwrap();
        assert_valid_tree(&tree);
        let nodes = tree["nodes"].as_object().unwrap();
        assert_eq!(nodes.len(), 3);
        let focus = tree["gpui_focus"].as_str().unwrap();
        let active = tree["active_descendant_focus"].as_str().unwrap();
        assert_eq!(nodes[focus]["aria"]["label"], "parent");
        assert_eq!(nodes[active]["aria"]["label"], "kept");
    })
    .unwrap();
}
