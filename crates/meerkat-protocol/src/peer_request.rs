//! Predecode guard for the existing request collection paths. This is deliberately
//! not a replacement protobuf decoder: prost remains authoritative for wire/types.
//! Opaque strings and attachment data are never recursively interpreted as messages.
use crate::FrameError;
const MAX_FIELDS: usize = 4096;
#[derive(Clone, Copy)]
enum Shape {
    Client,
    MobileRequest,
    MobileControl,
    MobileOperation,
    MobileConversation,
    MobileRespond,
    MobileAttachment,
    MobileCatalog,
    MobileDetail,
    Request,
    Settings,
    Patch,
    PeerSettings,
    RelayQad,
    Answers,
    Answer,
    Projects,
    Workspace,
    WorkspaceDiff,
    WorkspaceApply,
    WorkspacePatch,
    Import,
    Sessions,
    Create,
    Resume,
    Fork,
    Prompt,
    Subscriptions,
    Subscribe,
    Observe,
    Leaf,
}
fn child(shape: Shape, tag: u64) -> Option<Shape> {
    use Shape::*;
    match (shape, tag) {
        (Client, 7) => Some(Request),
        (Client, 4) => Some(MobileRequest),
        (Client, 5) => Some(Leaf),
        (MobileRequest, 30) => Some(MobileControl),
        (MobileRequest, 20) => Some(MobileCatalog),
        (MobileControl, 20) => Some(MobileRespond),
        (MobileRespond, 9) => Some(Answer),
        (MobileControl, 2) => Some(MobileAttachment),
        (MobileAttachment, 2 | 3) => Some(Leaf),
        (MobileControl, 3) => Some(MobileConversation),
        (MobileConversation, 3) => Some(Leaf),
        (MobileControl, 1 | 4..=6 | 10..=19 | 21..=23) => Some(MobileOperation),
        (MobileCatalog, 4) => Some(MobileDetail),
        (MobileDetail, 6) => Some(Leaf),
        (Request, 11) => Some(Settings),
        (Settings, 2) => Some(Patch),
        (Patch, 5) => Some(PeerSettings),
        (PeerSettings, 5) => Some(RelayQad),
        (Request, 23) => Some(Answers),
        (Answers, 3) => Some(Answer),
        (Request, 41) => Some(Projects),
        (Projects, 4) => Some(Import),
        (Projects, 6) => Some(Workspace),
        (Workspace, 12..=14) => Some(Leaf),
        (Workspace, 8) => Some(WorkspaceDiff),
        (Workspace, 9) => Some(WorkspaceApply),
        (WorkspaceApply, 2) => Some(WorkspacePatch),
        (Request, 46) => Some(Sessions),
        (Sessions, 1) => Some(Create),
        (Sessions, 2) => Some(Resume),
        (Sessions, 4) => Some(Fork),
        (Create, 4) | (Resume, 2) | (Fork, 3) => Some(Prompt),
        (Request, 49) => Some(Subscriptions),
        (Subscriptions, 1) => Some(Subscribe),
        (Request, 48) => Some(Observe),
        (Observe, 9) => Some(Leaf),
        // Count repeated metadata fields before decoding allocates their vectors.
        (Request, 20) | (Patch, 2) | (PeerSettings, 2) | (RelayQad, 1) | (Subscribe, 2) => {
            Some(Leaf)
        }
        _ => None,
    }
}
pub fn validate(bytes: &[u8]) -> Result<(), FrameError> {
    let mut remaining = MAX_FIELDS;
    let mut workspace_paths = crate::view::MAX_WORKSPACE_FILES;
    scan(bytes, Shape::Client, &mut remaining, &mut workspace_paths)
}
fn scan(
    mut bytes: &[u8],
    shape: Shape,
    remaining: &mut usize,
    workspace_paths: &mut usize,
) -> Result<(), FrameError> {
    while !bytes.is_empty() {
        let key = prost::encoding::decode_varint(&mut bytes)?;
        let tag = key >> 3;
        let budget = if matches!(shape, Shape::WorkspaceDiff) && tag == 2 {
            &mut *workspace_paths
        } else {
            &mut *remaining
        };
        *budget = budget.checked_sub(1).ok_or(FrameError::Malformed)?;
        if tag == 0 {
            return Err(FrameError::Malformed);
        }
        match key & 7 {
            0 => {
                prost::encoding::decode_varint(&mut bytes)?;
            }
            1 => bytes = bytes.get(8..).ok_or(FrameError::Malformed)?,
            5 => bytes = bytes.get(4..).ok_or(FrameError::Malformed)?,
            2 => {
                let n = usize::try_from(prost::encoding::decode_varint(&mut bytes)?)
                    .map_err(|_| FrameError::Malformed)?;
                let data = bytes.get(..n).ok_or(FrameError::Malformed)?;
                bytes = &bytes[n..];
                if matches!(shape, Shape::WorkspacePatch)
                    && tag == 2
                    && n > crate::view::MAX_WORKSPACE_PATCH_BYTES
                {
                    return Err(FrameError::Malformed);
                }
                if matches!(shape, Shape::Workspace)
                    && tag == 8
                    && n > crate::view::MAX_WORKSPACE_PATCH_BYTES + 65536
                {
                    return Err(FrameError::Malformed);
                }
                if matches!(shape, Shape::Request) && tag == 56 && n > 65536 {
                    return Err(FrameError::Malformed);
                }
                if matches!(shape, Shape::Import) && tag == 1 && n > 16 {
                    return Err(FrameError::Malformed);
                }
                if let Some(shape) = child(shape, tag) {
                    scan(data, shape, remaining, workspace_paths)?;
                }
            }
            _ => return Err(FrameError::Malformed),
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::v1 as pb;
    use prost::Message;
    #[test]
    fn repeated_empty_answer_metadata_is_rejected_before_prost_allocates_items() {
        let answer = pb::DesktopRespondAnswers {
            session: None,
            pending_id: "x".into(),
            answers: vec![pb::QuestionAnswer::default(); MAX_FIELDS + 1],
        };
        let message = pb::ClientMessage {
            kind: Some(pb::client_message::Kind::DesktopRequest(
                pb::DesktopRequest {
                    id: "x".into(),
                    epoch: None,
                    operation: Some(pb::desktop_request::Operation::RespondAnswers(answer)),
                },
            )),
        };
        assert!(validate(&message.encode_to_vec()).is_err());
    }
    #[test]
    fn workspace_selection_has_its_own_bounded_predecode_budget() {
        use crate::view::{ClientOperation, ClientRequest, ProjectOperation, WorkspaceOperation};
        let message = |count| {
            let req = ClientRequest {
                id: "git".into(),
                epoch: None,
                operation: ClientOperation::Projects(ProjectOperation::Workspace(
                    WorkspaceOperation::Diff {
                        project_id: "repo".into(),
                        paths: vec!["a".into(); count],
                    },
                )),
            };
            pb::ClientMessage {
                kind: Some(pb::client_message::Kind::DesktopRequest(req.into())),
            }
            .encode_to_vec()
        };
        assert!(validate(&message(crate::view::MAX_WORKSPACE_FILES)).is_ok());
        assert!(validate(&message(crate::view::MAX_WORKSPACE_FILES + 1)).is_err());
    }
    #[test]
    fn repeated_qad_entries_are_bounded_before_prost_allocates_them() {
        let message = pb::ClientMessage {
            kind: Some(pb::client_message::Kind::DesktopRequest(
                pb::DesktopRequest {
                    id: "qad".into(),
                    epoch: None,
                    operation: Some(pb::desktop_request::Operation::UpdateSettings(
                        pb::DesktopUpdateSettings {
                            expected_revision: 1,
                            patch: Some(pb::HostSettingsPatch {
                                peer_connectivity: Some(pb::PeerConnectivitySettings {
                                    relay_qad: Some(pb::RelayQadConfig {
                                        ports: vec![pb::RelayQadPort::default(); MAX_FIELDS + 1],
                                    }),
                                    ..Default::default()
                                }),
                                ..Default::default()
                            }),
                        },
                    )),
                },
            )),
        };
        assert!(validate(&message.encode_to_vec()).is_err());
    }
    #[test]
    fn mobile_repeated_answers_are_rejected_before_prost_allocates_items() {
        let message = pb::ClientMessage {
            kind: Some(pb::client_message::Kind::Request(pb::Request {
                id: "mobile".into(),
                kind: Some(pb::request::Kind::Control(pb::ControlRequest {
                    kind: Some(pb::control_request::Kind::Respond(pb::Respond {
                        answers: vec![pb::QuestionAnswer::default(); MAX_FIELDS + 1],
                        ..Default::default()
                    })),
                })),
            })),
        };
        assert!(validate(&message.encode_to_vec()).is_err());
        let valid = pb::ClientMessage {
            kind: Some(pb::client_message::Kind::Request(pb::Request {
                id: "mobile".into(),
                kind: Some(pb::request::Kind::Control(pb::ControlRequest {
                    kind: Some(pb::control_request::Kind::Create(pb::Create {
                        project: "/plain/path?not=protobuf".into(),
                        text: "ordinary message".into(),
                        ..Default::default()
                    })),
                })),
            })),
        };
        assert!(validate(&valid.encode_to_vec()).is_ok());
    }
}
