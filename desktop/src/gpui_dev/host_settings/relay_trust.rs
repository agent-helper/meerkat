use super::*;
use meerkat_connectivity::trust::RelayTrust;
use std::sync::Arc;

#[derive(Default)]
pub(super) enum Import {
    #[default]
    Idle,
    Busy,
    Review {
        bundle: Arc<[u8]>,
        origin: String,
        fingerprint: String,
        replace: bool,
    },
    Message(String),
}

impl AddHostForm {
    pub(super) fn relay_trust_controls(&self, pairing: bool, cx: &mut Context<Self>) -> Div {
        let locale = self.locale;
        let mut controls = div().flex().flex_col().gap_1().items_start().child(
            Button::new("import-relay-trust")
                .small()
                .outline()
                .label(locale.text("Import relay CA…", "导入中继 CA…"))
                .disabled(pairing || matches!(self.trust, Import::Busy))
                .on_click(cx.listener(|form, _, _, cx| form.pick_relay_trust(cx))),
        );
        match &self.trust {
            Import::Review {
                origin,
                fingerprint,
                replace,
                ..
            } => {
                controls = controls
                    .child(div().text_sm().child(origin.clone()))
                    .child(div().text_xs().child(format!("SHA-256  {fingerprint}")))
                    .child(note(
                        locale.text(
                            "Verify the fingerprint with the relay administrator.",
                            "请与中继管理员核对指纹。",
                        ),
                        cx,
                    ));
                let confirm = Button::new("confirm-relay-trust")
                    .small()
                    .disabled(pairing)
                    .on_click(cx.listener(|form, _, _, cx| form.confirm_relay_trust(cx)));
                controls.child(if *replace {
                    confirm
                        .danger()
                        .label(locale.text("Replace trusted CA", "替换已信任的 CA"))
                } else {
                    confirm
                        .outline()
                        .label(locale.text("Trust this CA", "信任此 CA"))
                })
            }
            Import::Message(text) => controls.child(note(text.clone(), cx)),
            Import::Idle | Import::Busy => controls,
        }
    }

    fn pick_relay_trust(&mut self, cx: &mut Context<Self>) {
        self.trust = Import::Busy;
        cx.notify();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            directories: false,
            files: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |form, cx| {
            let next = match picker.await {
                Ok(Ok(Some(paths))) if !paths.is_empty() => {
                    let path = paths.into_iter().next().unwrap();
                    cx.background_executor()
                        .spawn(async move {
                            let bundle = RelayTrust::read_bundle(&path)?;
                            let (origin, fingerprint) = RelayTrust::inspect_bundle(&bundle)?;
                            Ok::<_, std::io::Error>(Import::Review {
                                bundle: bundle.into(),
                                origin,
                                fingerprint,
                                replace: false,
                            })
                        })
                        .await
                        .unwrap_or_else(|error| Import::Message(error.to_string()))
                }
                Ok(Err(error)) => Import::Message(error.to_string()),
                _ => Import::Idle,
            };
            let _ = form.update(cx, |form, cx| {
                form.trust = next;
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_relay_trust(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.owner.upgrade().and_then(|owner| {
            owner
                .read(cx)
                .state
                .config_path
                .parent()
                .map(ToOwned::to_owned)
        }) else {
            return;
        };
        let Import::Review {
            bundle,
            origin,
            fingerprint,
            replace,
        } = std::mem::replace(&mut self.trust, Import::Busy)
        else {
            return;
        };
        cx.notify();
        let locale = self.locale;
        cx.spawn(async move |form, cx| {
            let input = bundle.clone();
            let result = cx
                .background_executor()
                .spawn(async move { RelayTrust::import_bundle(&dir, &input, replace) })
                .await;
            let next = match result {
                Ok(origin) => Import::Message(format!(
                    "{} {origin}",
                    locale.text("Trusted for new connections:", "已保存信任，重连后生效：")
                )),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && !replace => {
                    Import::Review {
                        bundle,
                        origin,
                        fingerprint,
                        replace: true,
                    }
                }
                Err(error) => Import::Message(error.to_string()),
            };
            let _ = form.update(cx, |form, cx| {
                form.trust = next;
                cx.notify();
            });
        })
        .detach();
    }
}
