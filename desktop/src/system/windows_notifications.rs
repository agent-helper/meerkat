use meerkat_presentation::language::Locale;
use meerkat_protocol::view::{AttentionNotice, HostId};
use windows::{
    Data::Xml::Dom::XmlDocument,
    UI::Notifications::{ToastNotification, ToastNotificationManager, ToastNotifier},
    core::{Result, h},
};

fn notifier() -> Result<ToastNotifier> {
    // The NSIS desktop is unpackaged. Register the same identity Windows uses in Settings.
    const APP_ID: &str = "app.meerkat.desktop";
    windows_registry::CURRENT_USER
        .create(format!(r"Software\Classes\AppUserModelId\{APP_ID}"))?
        .set_string("DisplayName", "Meerkat")?;
    ToastNotificationManager::CreateToastNotifierWithId(&APP_ID.into())
}

fn show(notifier: &ToastNotifier, title: &str, body: &str, audible: bool) -> Result<()> {
    let document = XmlDocument::new()?;
    document.LoadXml(h!(r#"<toast><visual><binding template="ToastGeneric"><text/><text/></binding></visual></toast>"#))?;
    let text = document.GetElementsByTagName(h!("text"))?;
    for (index, value) in [title, body].into_iter().enumerate() {
        text.Item(index as u32)?.SetInnerText(&value.into())?;
    }
    if !audible {
        let audio = document.CreateElement(h!("audio"))?;
        audio.SetAttribute(h!("silent"), h!("true"))?;
        document.DocumentElement()?.AppendChild(&audio)?;
    }
    notifier.Show(&ToastNotification::CreateToastNotification(&document)?)
}

pub fn notify_attention(_host: &HostId, notices: &[&AttentionNotice], locale: Locale, sound: bool) {
    let mut messages = notices
        .iter()
        .filter_map(|notice| {
            let (title, audible) = super::notice_presentation(notice.kind, locale, sound)?;
            Some((title, notice.summary.as_str(), audible))
        })
        .peekable();
    if messages.peek().is_none() {
        return;
    }
    let notifier = match notifier() {
        Ok(notifier) => notifier,
        Err(error) => {
            log::warn!("Cannot initialize Windows notifications: {error}");
            return;
        }
    };
    for (title, body, audible) in messages {
        if let Err(error) = show(&notifier, title, body, audible) {
            log::warn!("Cannot show Windows notification: {error}");
        }
    }
}
