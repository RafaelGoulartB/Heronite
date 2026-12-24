//! Feral GameMode: whether some game has it on, started from Heronite or not.

use zbus::message::Type;
use zbus::{Connection, Message, MessageStream};

const NAME: &str = "com.feralinteractive.GameMode";
const PATH: &str = "/com/feralinteractive/GameMode";
const DBUS: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// Start listening before checking the initial state. Dropping the stream
/// disconnects from the bus even if no more signals ever arrive.
pub async fn subscribe() -> zbus::Result<(bool, MessageStream)> {
    let conn = Connection::session().await?;
    let messages = MessageStream::from(&conn);
    for rule in [
        format!("type='signal',interface='{PROPERTIES}',member='PropertiesChanged',path='{PATH}'"),
        format!("type='signal',sender='{DBUS}',interface='{DBUS}',member='NameOwnerChanged',arg0='{NAME}'"),
    ] {
        conn.call_method(Some(DBUS), DBUS_PATH, Some(DBUS), "AddMatch", &(rule)).await?;
    }
    Ok((is_on(&conn).await, messages))
}

/// Ignore replies to our own queries and unrelated messages.
pub async fn update(messages: &MessageStream, message: Message) -> Option<bool> {
    let header = message.header();
    let ours = header.member().is_some_and(|m| matches!(m.as_str(), "PropertiesChanged" | "NameOwnerChanged"));
    if message.message_type() != Type::Signal || !ours {
        return None;
    }
    Some(is_on(&Connection::from(messages)).await)
}

/// Never starts its daemon, which a call to a name nobody owns would.
async fn is_on(conn: &Connection) -> bool {
    let runs = conn
        .call_method(Some(DBUS), DBUS_PATH, Some(DBUS), "NameHasOwner", &(NAME))
        .await
        .and_then(|reply| reply.body().deserialize::<bool>())
        .unwrap_or(false);
    runs && games(conn).await.inspect_err(|e| log::debug!("GameMode: {e}")).is_ok_and(|n| n > 0)
}

async fn games(conn: &Connection) -> zbus::Result<i32> {
    let reply = conn.call_method(Some(NAME), PATH, Some(PROPERTIES), "Get", &(NAME, "ClientCount")).await?;
    let body = reply.body();
    let count: zbus::zvariant::Value<'_> = body.deserialize()?;
    Ok(i32::try_from(count)?)
}
