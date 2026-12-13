//! Real keymap precedence: the focused Input must not swallow history navigation.
use super::{WorkspaceCommand, workspace_keybindings};
use gpui_kit::{
    KeyBinding, KeyContext, Keymap, Keystroke,
    base::input::{Enter, MoveDown, MoveUp},
};

fn keymap() -> Keymap {
    let mut map = Keymap::new(vec![
        KeyBinding::new("up", MoveUp, Some("Input")),
        KeyBinding::new("down", MoveDown, Some("Input")),
        KeyBinding::new(
            "enter",
            Enter {
                secondary: false,
                shift: false,
            },
            Some("Input"),
        ),
    ]);
    map.add_bindings(workspace_keybindings());
    map
}

#[test]
fn focused_search_inputs_prioritize_candidate_navigation_and_confirmation() {
    for (context, expected) in [
        (
            "MeerkatHistory",
            [
                WorkspaceCommand::HistoryStep(-1),
                WorkspaceCommand::HistoryStep(1),
                WorkspaceCommand::HistoryOpen,
            ],
        ),
        (
            "MeerkatTabSearch",
            [
                WorkspaceCommand::TabSearchStep(-1),
                WorkspaceCommand::TabSearchStep(1),
                WorkspaceCommand::TabSearchOpen,
            ],
        ),
        (
            "MeerkatSearch",
            [
                WorkspaceCommand::SearchStep(-1),
                WorkspaceCommand::SearchStep(1),
                WorkspaceCommand::SearchOpen,
            ],
        ),
    ] {
        let contexts = [
            KeyContext::parse(context).unwrap(),
            KeyContext::parse("Input").unwrap(),
        ];
        for (key, expected) in ["up", "down", "enter"].into_iter().zip(expected) {
            let (bindings, _) =
                keymap().bindings_for_input(&[Keystroke::parse(key).unwrap()], &contexts);
            assert!(
                bindings[0]
                    .action()
                    .as_any()
                    .downcast_ref::<WorkspaceCommand>()
                    == Some(&expected),
                "{context}: {key} must reach the candidate list before Input"
            );
        }
    }
}

#[test]
fn unrelated_inputs_keep_their_normal_arrow_and_enter_bindings() {
    let contexts = [
        KeyContext::parse("MeerkatWorkspace").unwrap(),
        KeyContext::parse("Input").unwrap(),
    ];
    for key in ["up", "down", "enter"] {
        let (bindings, _) =
            keymap().bindings_for_input(&[Keystroke::parse(key).unwrap()], &contexts);
        assert!(
            bindings[0]
                .action()
                .as_any()
                .downcast_ref::<WorkspaceCommand>()
                .is_none()
        );
    }
}
