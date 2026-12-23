//! Feral GameMode: whether some game has it on, started from Heronite or not.

use zbus::blocking::{Connection, MessageIterator};
use zbus::message::Type;

const NAME: &str = "com.feralinteractive.GameMode";
const PATH: &str = "/com/feralinteractive/GameMode";
const DBUS: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// Tells `changed` whether GameMode is on: now, then each time that changes.
/// Blocks until `changed` returns `false` or the session bus is gone. The
/// Flatpak may not ask GameMode: there it is always off.
pub fn watch(mut changed: impl FnMut(bool) -> bool) -> zbus::Result<()> {
    let conn = Connection::session()?;
    // Listening before asking: no change is missed in between.
    let messages = MessageIterator::from(&conn);
    for rule in [
        format!("type='signal',interface='{PROPERTIES}',member='PropertiesChanged',path='{PATH}'"),
        format!("type='signal',sender='{DBUS}',interface='{DBUS}',member='NameOwnerChanged',arg0='{NAME}'"),
    ] {
        conn.call_method(Some(DBUS), DBUS_PATH, Some(DBUS), "AddMatch", &(rule))?;
    }
    let mut on = is_on(&conn);
    if !changed(on) {
        return Ok(());
    }
    for message in messages {
        let message = message?;
        let header = message.header();
        let ours = header.member().is_some_and(|m| matches!(m.as_str(), "PropertiesChanged" | "NameOwnerChanged"));
        if message.message_type() != Type::Signal || !ours {
            continue;
        }
        let now = is_on(&conn);
        if std::mem::replace(&mut on, now) != now && !changed(now) {
            break;
        }
    }
    Ok(())
}

/// Never starts its daemon, which a call to a name nobody owns would.
fn is_on(conn: &Connection) -> bool {
    let runs = conn
        .call_method(Some(DBUS), DBUS_PATH, Some(DBUS), "NameHasOwner", &(NAME))
        .and_then(|reply| reply.body().deserialize::<bool>())
        .unwrap_or(false);
    runs && games(conn).inspect_err(|e| log::debug!("GameMode: {e}")).is_ok_and(|n| n > 0)
}

fn games(conn: &Connection) -> zbus::Result<i32> {
    let reply = conn.call_method(Some(NAME), PATH, Some(PROPERTIES), "Get", &(NAME, "ClientCount"))?;
    let body = reply.body();
    let count: zbus::zvariant::Value<'_> = body.deserialize()?;
    Ok(i32::try_from(count)?)
}
