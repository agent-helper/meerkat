//! Bounded DESKTOP codec. Uses the repository's generated prost contract.
use meerkat_protocol::{connectivity::WEB_FRAME_BYTES, v1 as pb, view::ProtocolRevision};
use prost::Message;
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;
fn invalid() -> JsValue {
    JsValue::from_str("DESKTOP protocol rejected")
}
fn frame(kind: pb::client_message::Kind) -> Vec<u8> {
    pb::Frame {
        compression: 0,
        body: pb::ClientMessage { kind: Some(kind) }.encode_to_vec(),
    }
    .encode_to_vec()
}
#[wasm_bindgen]
pub fn desktop_hello(id: String) -> Result<Vec<u8>, JsValue> {
    if id.is_empty() || id.len() > 128 {
        return Err(invalid());
    }
    Ok(frame(pb::client_message::Kind::ServiceHello(
        pb::ServiceHello {
            request_id: id,
            protocol_revision: ProtocolRevision::CURRENT.0,
            profile: 2,
        },
    )))
}
fn request(operation: &str) -> Result<pb::desktop_request::Operation, &'static str> {
    use pb::desktop_request::Operation as O;
    Ok(match operation {
        "snapshot" => O::ReadSnapshot(pb::DesktopReadSnapshot {
            cursor: None,
            limit: 200,
            source_filter: None,
            history: None,
        }),
        "projects" => O::Projects(pb::DesktopProjectRequest {
            operation: Some(pb::desktop_project_request::Operation::Read(
                pb::DesktopReadProjects {
                    cursor: None,
                    limit: 200,
                },
            )),
        }),
        "models" => O::ReadModelOptions(pb::DesktopReadModelOptions { provider: 2 }),
        "settings" => O::ReadSettings(pb::DesktopReadSettings {}),
        "attachment-capabilities" => O::Attachments(pb::DesktopAttachmentRequest {
            operation: Some(pb::desktop_attachment_request::Operation::ReadCapabilities(
                pb::DesktopReadAttachmentCapabilities {},
            )),
        }),
        _ => return Err("operation"),
    })
}
#[wasm_bindgen]
pub fn desktop_request(id: String, operation: String) -> Result<Vec<u8>, JsValue> {
    if id.is_empty() || id.len() > 128 {
        return Err(invalid());
    }
    let operation = request(&operation).map_err(|_| invalid())?;
    Ok(frame(pb::client_message::Kind::DesktopRequest(
        pb::DesktopRequest {
            id,
            epoch: None,
            operation: Some(operation),
        },
    )))
}
fn resource_request(id: &str, epoch: &str, input: &str) -> Result<Vec<u8>, &'static str> {
    if id.is_empty()
        || id.len() > 128
        || epoch.is_empty()
        || epoch.len() > 256
        || input.len() > 8192
    {
        return Err("request");
    }
    let v: Value = serde_json::from_str(input).map_err(|_| "json")?;
    let text = |key: &str| -> Result<String, &'static str> {
        let s = v[key].as_str().ok_or("text")?;
        if s.is_empty() || s.len() > 1024 {
            return Err("text");
        };
        Ok(s.into())
    };
    let transfer_id = text("transferID")?;
    let operation = if v["cancel"] == true {
        pb::desktop_resource_transfer::Operation::Cancel(pb::DesktopCancelTransfer { transfer_id })
    } else {
        let n = text("totalBytes")?;
        let total = n.parse::<u64>().map_err(|_| "length")?;
        if total == 0 || total > 128 * 1024 * 1024 || total.to_string() != n {
            return Err("length");
        }
        let resource = match v["direction"].as_u64() {
            Some(1) => {
                let hash = text("sha256")?;
                if hash.len() != 64
                    || !hash
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                {
                    return Err("hash");
                }
                pb::desktop_prepare_transfer::Resource::Upload(pb::DesktopTransferUpload {
                    upload_id: text("uploadID")?,
                    media_type: text("mediaType")?,
                    total_bytes: total,
                    sha256: hash
                        .as_bytes()
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap())
                        .collect(),
                })
            }
            Some(2) => pb::desktop_prepare_transfer::Resource::Image(pb::DesktopReadImage {
                session: Some(pb::SessionAddress {
                    provider: v["provider"]
                        .as_i64()
                        .filter(|p| [1, 2].contains(p))
                        .ok_or("provider")? as i32,
                    session_id: text("sessionID")?,
                }),
                image_id: text("imageID")?,
            }),
            _ => return Err("direction"),
        };
        let decimal = |key: &str, default: u64| -> Result<u64, &'static str> {
            match v.get(key) {
                None => Ok(default),
                Some(value) => {
                    let text = value.as_str().ok_or("range")?;
                    let n = text.parse::<u64>().map_err(|_| "range")?;
                    if n.to_string() != text {
                        return Err("range");
                    };
                    Ok(n)
                }
            }
        };
        let offset = decimal("offset", 0)?;
        let length = decimal("length", total)?;
        if length == 0 || offset.checked_add(length).is_none_or(|end| end > total) {
            return Err("range");
        }
        pb::desktop_resource_transfer::Operation::Prepare(pb::DesktopPrepareTransfer {
            transfer_id,
            offset,
            length,
            resource: Some(resource),
        })
    };
    Ok(frame(pb::client_message::Kind::DesktopRequest(
        pb::DesktopRequest {
            id: id.into(),
            epoch: Some(epoch.into()),
            operation: Some(pb::desktop_request::Operation::ResourceTransfer(
                pb::DesktopResourceTransfer {
                    operation: Some(operation),
                },
            )),
        },
    )))
}
#[wasm_bindgen]
pub fn desktop_resource_request(
    id: String,
    epoch: String,
    input: String,
) -> Result<Vec<u8>, JsValue> {
    resource_request(&id, &epoch, &input).map_err(|_| invalid())
}
fn identity(i: Option<&pb::HostIdentity>) -> Result<Value, &'static str> {
    let i = i.ok_or("identity")?;
    if i.host_id.is_empty()
        || i.host_id.len() > 1024
        || i.epoch.is_empty()
        || i.epoch.len() > 256
        || i.protocol_revision != ProtocolRevision::CURRENT.0
    {
        return Err("identity");
    }
    Ok(json!({"hostID":i.host_id,"epoch":i.epoch,"protocolRevision":i.protocol_revision}))
}
fn inner_identity(inner: Option<&pb::HostIdentity>, outer: &Value) -> Result<(), &'static str> {
    if &identity(inner)? != outer {
        return Err("inner identity");
    }
    Ok(())
}
fn decode_event(bytes: &[u8]) -> Result<Value, &'static str> {
    if bytes.len() > WEB_FRAME_BYTES as usize {
        return Err("frame limit");
    }
    let f = pb::Frame::decode(bytes).map_err(|_| "frame")?;
    if f.compression != 0 {
        return Err("compression");
    }
    let h = pb::HostMessage::decode(f.body.as_slice()).map_err(|_| "host message")?;
    match h.kind.ok_or("kind")? {
        pb::host_message::Kind::ServiceWelcome(w) => {
            let caps = w.capabilities.ok_or("capabilities")?;
            Ok(
                json!({"kind":"welcome","id":w.request_id,"identity":identity(w.identity.as_ref())?,"profile":w.profile,"role":w.role,"desktop":caps.desktop}),
            )
        }
        pb::host_message::Kind::DesktopReply(r) => {
            let i = identity(r.identity.as_ref())?;
            let mut event = json!({"kind":"reply","id":r.id,"identity":i});
            use pb::desktop_reply::Result as R;
            let summary = match r.result.ok_or("result")? {
                R::Failure(f) => json!({"result":"failure","code":f.code}),
                R::Snapshot(s) => {
                    inner_identity(s.identity.as_ref(), &i)?;
                    json!({"result":"snapshot","revision":s.revision.to_string(),"projects":s.projects.len(),"sessions":s.sessions.len(),"nextCursor":s.next_cursor})
                }
                R::Projects(s) => {
                    inner_identity(s.identity.as_ref(), &i)?;
                    json!({"result":"projects","revision":s.revision.to_string(),"projects":s.projects.iter().map(|p|json!({"id":p.id,"name":p.name,"path":p.path})).collect::<Vec<_>>(),"nextCursor":s.next_cursor,"failure":s.error.map(|f|f.code)})
                }
                R::Models(s) => {
                    inner_identity(s.identity.as_ref(), &i)?;
                    json!({"result":"models","revision":s.revision.to_string(),"state":s.state,"count":s.items.len(),"failure":s.error.map(|f|f.code)})
                }
                R::Settings(s) => {
                    json!({"result":"settings","revision":s.revision.to_string(),"failure":s.error.map(|f|f.code)})
                }
                R::AttachmentCapabilities(s) => {
                    json!({"result":"attachment-capabilities","maxImageBytes":s.max_image_bytes.to_string(),"chunkBytes":s.chunk_bytes.to_string(),"mediaTypes":s.media_types})
                }
                R::ResourcePrepared(p) => {
                    let g = p.grant.ok_or("grant")?;
                    crate::resource::validate_grant(
                        &g,
                        &r.id,
                        i["epoch"].as_str().ok_or("epoch")?,
                        g.direction,
                    )?;
                    json!({"result":"resource-prepared","grantWire":g.encode_to_vec(),"grant":{"requestID":g.request_id,"epoch":g.epoch,"transferID":g.transfer_id,"resourceID":g.resource_id,"direction":g.direction,"offset":g.offset.to_string(),"length":g.length.to_string(),"totalBytes":g.total_bytes.to_string(),"sha256":g.sha256,"expiresUnixMS":g.expires_unix_ms.to_string()}})
                }
                R::Acknowledged(_) => json!({"result":"acknowledged"}),
                _ => return Err("unsupported result"),
            };
            event
                .as_object_mut()
                .unwrap()
                .extend(summary.as_object().unwrap().clone());
            Ok(event)
        }
        _ => Err("unsupported message"),
    }
}
#[wasm_bindgen]
pub fn desktop_event(bytes: &[u8]) -> Result<String, JsValue> {
    decode_event(bytes)
        .map(|v| v.to_string())
        .map_err(|_| invalid())
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_protocol::v1 as pb;
    use prost::Message;
    #[test]
    fn resource_prepare_codec_pins_epoch_and_returns_scoped_generated_grant() {
        let json = r#"{"transferID":"x","direction":2,"totalBytes":"3","provider":1,"sessionID":"session","imageID":"image"}"#;
        let bytes = resource_request("request", "epoch", json).unwrap();
        let f = pb::Frame::decode(bytes.as_slice()).unwrap();
        let Some(pb::client_message::Kind::DesktopRequest(r)) =
            pb::ClientMessage::decode(f.body.as_slice()).unwrap().kind
        else {
            panic!()
        };
        assert_eq!(r.epoch.as_deref(), Some("epoch"));
        let Some(pb::desktop_request::Operation::ResourceTransfer(t)) = r.operation else {
            panic!()
        };
        assert!(
            matches!(t.operation,Some(pb::desktop_resource_transfer::Operation::Prepare(p)) if p.transfer_id=="x" && p.length==3)
        );
        assert!(
            resource_request(
                "request",
                "epoch",
                &json.replace("\"3\"", "\"18446744073709551616\"")
            )
            .is_err()
        );
    }
    #[test]
    fn exactly_desktop_hello_and_read_only_requests() {
        let frame =
            pb::Frame::decode(desktop_hello("web-hello".into()).unwrap().as_slice()).unwrap();
        let message = pb::ClientMessage::decode(frame.body.as_slice()).unwrap();
        let Some(pb::client_message::Kind::ServiceHello(h)) = message.kind else {
            panic!()
        };
        assert_eq!(
            (h.profile, h.protocol_revision),
            (2, ProtocolRevision::CURRENT.0)
        );
        for name in [
            "snapshot",
            "projects",
            "models",
            "settings",
            "attachment-capabilities",
        ] {
            let frame = pb::Frame::decode(
                desktop_request("req".into(), name.into())
                    .unwrap()
                    .as_slice(),
            )
            .unwrap();
            assert!(matches!(
                pb::ClientMessage::decode(frame.body.as_slice())
                    .unwrap()
                    .kind,
                Some(pb::client_message::Kind::DesktopRequest(_))
            ));
        }
        assert!(request("submitInput").is_err());
    }
    #[test]
    fn codec_rejects_oversize_compression_and_wrong_inner_identity() {
        let identity = pb::HostIdentity {
            host_id: "host".into(),
            epoch: "epoch".into(),
            protocol_revision: ProtocolRevision::CURRENT.0,
            ..Default::default()
        };
        let reply = pb::DesktopReply {
            id: "req".into(),
            identity: Some(identity.clone()),
            result: Some(pb::desktop_reply::Result::Snapshot(pb::DesktopSnapshot {
                identity: Some(identity.clone()),
                ..Default::default()
            })),
            ..Default::default()
        };
        let frame = |r| {
            pb::Frame {
                compression: 0,
                body: pb::HostMessage {
                    kind: Some(pb::host_message::Kind::DesktopReply(r)),
                }
                .encode_to_vec(),
            }
            .encode_to_vec()
        };
        assert!(decode_event(&frame(reply.clone())).is_ok());
        let mut wrong = reply.clone();
        if let Some(pb::desktop_reply::Result::Snapshot(s)) = &mut wrong.result {
            s.identity.as_mut().unwrap().epoch = "other".into();
        }
        assert!(decode_event(&frame(wrong)).is_err());
        assert!(decode_event(&vec![0; 1048577]).is_err());
        assert!(
            decode_event(
                &pb::Frame {
                    compression: 1,
                    body: vec![]
                }
                .encode_to_vec()
            )
            .is_err()
        );
    }
}
