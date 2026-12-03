//! A notification on the desktop (the freedesktop.org Desktop
//! Notifications Specification, version 1.2, "D-BUS Protocol"), for the one
//! message a person must see though no window opens: that the browser does
//! not run under X11 (DEC-7604 item 2). Every common desktop serves it; the
//! desktop portal's own notification interface takes notifications only
//! from an application it can identify, which a program started outside a
//! sandboxed package is not.

use crate::{Connection, Error, Message, Type, Value};

/// The notification service's bus name, object and interface ("D-BUS
/// Protocol").
const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";
/// The method that shows a notification.
const NOTIFY: &str = "Notify";
/// `Notify`'s `replaces_id`: zero replaces no notification.
const REPLACES_NONE: u32 = 0;
/// The `urgency` hint ("Urgency Levels"): 2 is critical, which a server
/// does not expire by itself.
const URGENCY_CRITICAL: u8 = 2;
/// `Notify`'s `expire_timeout`: -1 leaves the time to the server.
const EXPIRY_BY_SERVER: i32 = -1;
/// `Notify`'s signature, as the specification gives its arguments.
pub const NOTIFY_SIGNATURE: &str = "susssasa{sv}i";

/// The call that shows `body` under `heading` as a critical notification
/// of `application`, whose menu entry (and so its icon) is `desktop_entry`
/// (`app_icon` and the `desktop-entry` hint), with nothing to press in it.
#[must_use]
pub fn critical_notification(application: &str, desktop_entry: &str, heading: &str, body: &str) -> Message {
    let arguments = vec![
        Value::String(application.to_owned()),
        Value::Uint32(REPLACES_NONE),
        Value::String(desktop_entry.to_owned()),
        Value::String(heading.to_owned()),
        Value::String(body.to_owned()),
        // No actions.
        Value::Array(Type::String, Vec::new()),
        Value::variant_dict(vec![("urgency", Value::Byte(URGENCY_CRITICAL)), ("desktop-entry", Value::String(desktop_entry.to_owned()))]),
        Value::Int32(EXPIRY_BY_SERVER),
    ];
    Message::method_call(NOTIFICATIONS, NOTIFICATIONS_PATH, NOTIFICATIONS, NOTIFY, arguments)
}

/// Shows [`critical_notification`] on the session bus's notification
/// service. The reply is waited for, at most [`crate::CALL_TIMEOUT`], so
/// the notification is with the server before the caller ends.
///
/// # Errors
///
/// No session bus, no notification service, or the service's refusal.
pub fn notify_critical(application: &str, desktop_entry: &str, heading: &str, body: &str) -> Result<(), Error> {
    let mut bus = Connection::session()?;
    bus.call(critical_notification(application, desktop_entry, heading, body)).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The call carries the words whole, in the form `Notify` takes, and is
    /// one the client sends.
    #[test]
    fn a_critical_notification_is_a_call_notify_takes() {
        let call = critical_notification("NeoTeletext", "neoteletext", "Heading", "The words.");
        let mut signature = String::new();
        call.body.iter().for_each(|argument| argument.kind().write_signature(&mut signature));
        assert_eq!(signature, NOTIFY_SIGNATURE);
        assert_eq!(call.body.get(3), Some(&Value::String("Heading".to_owned())));
        assert_eq!(call.body.get(4), Some(&Value::String("The words.".to_owned())));
        assert_eq!(call.member.as_deref(), Some(NOTIFY));
        // The connection numbers a call as it sends it; any number but zero here.
        assert!(Message { serial: 1, ..call }.encode().is_ok());
    }
}
