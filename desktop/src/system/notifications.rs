use block2::{DynBlock, RcBlock};
use meerkat_presentation::language::Locale;
use meerkat_protocol::view::{AttentionNotice, HostId};
use objc2::{
    ClassType, define_class, msg_send,
    rc::Retained,
    runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_foundation::{NSError, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationSound,
    UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};
use std::cell::OnceCell;

define_class!(
    // SAFETY: The delegate adds no state and its callback may run on any thread.
    #[unsafe(super(NSObject))]
    struct NotificationDelegate;

    unsafe impl NSObjectProtocol for NotificationDelegate {}

    unsafe impl UNUserNotificationCenterDelegate for NotificationDelegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            notification: &UNNotification,
            completion: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            let mut options =
                UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List;
            if notification.request().content().sound().is_some() {
                options |= UNNotificationPresentationOptions::Sound;
            }
            completion.call((options,));
        }
    }
);

thread_local! {
    // The notification center holds its delegate weakly. Desktop State runs on the UI thread.
    static DELEGATE: OnceCell<Retained<NotificationDelegate>> = const { OnceCell::new() };
}

pub fn notify_attention(host: &HostId, notices: &[&AttentionNotice], locale: Locale, sound: bool) {
    if notices.is_empty() || super::platform::app_bundle().is_none() {
        return;
    }
    let center = UNUserNotificationCenter::currentNotificationCenter();
    DELEGATE.with(|delegate| {
        delegate.get_or_init(|| {
            // SAFETY: This subclass inherits NSObject's initializer and has no ivars.
            let delegate: Retained<NotificationDelegate> =
                unsafe { msg_send![NotificationDelegate::class(), new] };
            center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            delegate
        });
    });
    let messages: Vec<_> = notices
        .iter()
        .filter_map(|notice| {
            let (title, audible) = super::notice_presentation(notice.kind, locale, sound)?;
            Some((
                format!("{}:{}", host.as_str(), notice.id),
                title,
                notice.summary.clone(),
                audible,
            ))
        })
        .collect();
    center.requestAuthorizationWithOptions_completionHandler(
        UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
        &RcBlock::new(move |granted: Bool, error: *mut NSError| {
            if log_error(error, "authorize") || !granted.as_bool() {
                return;
            }
            let center = UNUserNotificationCenter::currentNotificationCenter();
            let on_delivery = RcBlock::new(|error: *mut NSError| {
                if !log_error(error, "schedule") {
                    log::debug!("Scheduled macOS attention notification");
                }
            });
            for (id, title, body, sound) in &messages {
                let content = UNMutableNotificationContent::new();
                content.setTitle(&NSString::from_str(title));
                content.setBody(&NSString::from_str(body));
                if *sound {
                    content.setSound(Some(&UNNotificationSound::defaultSound()));
                }
                let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
                    &NSString::from_str(id),
                    &content,
                    None,
                );
                center.addNotificationRequest_withCompletionHandler(&request, Some(&on_delivery));
            }
        }),
    );
}

fn log_error(error: *mut NSError, operation: &str) -> bool {
    // SAFETY: UserNotifications supplies a nullable NSError valid for the callback.
    if let Some(error) = unsafe { error.as_ref() } {
        log::warn!(
            "Cannot {operation} macOS notification: {}",
            error.localizedDescription()
        );
        true
    } else {
        false
    }
}
