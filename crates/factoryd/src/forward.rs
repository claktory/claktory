//! Localhost forwarding through the private tunnel (`claktory-forward/1`):
//! a paired device on another machine reaches what listens on this
//! machine's localhost, so a sign-in whose browser runs on the device can
//! come back to the program waiting for it here (a model provider's sign-in
//! in factoryd, or a command line tool an agent runs, many of which have no
//! way to paste a code instead).
//!
//! Each bidirectional stream on such a connection is one TCP connection.
//! The device sends `port <N>\n`; Claktory answers `ok\n` and then passes
//! the bytes both ways untouched, half-closes included, or `no <sentence>\n`
//! and ends the stream. Only a paired device that was allowed may forward,
//! or on a Claktory in an organization a device its pass let in whose
//! person may `use` it (each checked again for every stream, so unpairing
//! or a grant taken back stops it; a device of the organization's is
//! checked again while its streams are open too, whenever the grants or
//! people in force change and every minute, and its open streams end once
//! it may no longer), never to
//! Claktory's own port, and only to 127.0.0.1 or [::1]. Each forward is
//! logged with its device, port and size, never what it carried; a device
//! of the organization's also leaves a row in Device activity, with the
//! port.

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Weak;
use std::time::Duration;

use factory_protocol::v1;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::factory::Factory;

/// How long connecting to the port may take.
const CONNECT: Duration = Duration::from_secs(3);
/// How long a device may take to say which port.
const HEADER: Duration = Duration::from_secs(10);
/// The longest header: "port 65535\n".
const HEADER_MAX: usize = 16;
/// How often a device of the organization's is checked again while it
/// forwards, beside every change to the grants or people in force: its
/// pass running out changes neither.
const RECHECK: Duration = Duration::from_secs(60);

/// Serves a device's forwarding connection until it ends.
pub(crate) async fn serve(connection: Connection, factory: Weak<Factory>, endpoint_id: String) {
    while let Ok((send, receive)) = connection.accept_bi().await {
        let factory = factory.clone();
        let endpoint_id = endpoint_id.clone();
        tokio::spawn(async move { forward(factory, &endpoint_id, send, receive).await });
    }
}

/// Why a forward was turned down, as the device is told; else the device,
/// the port, and whether it's a device of the organization's. One of the
/// organization's is checked again, and what it reached, or was refused,
/// goes in its Device activity.
fn refusal(factory: &Factory, endpoint_id: &str, port: Option<u16>) -> Result<(String, u16, bool), String> {
    let Some(holder) = factory.device_by_key(endpoint_id) else {
        return Err("This device isn't paired with this computer.".to_owned());
    };
    let checked = checked(factory, port);
    if let crate::remote::KeyHolder::Member { device, pass } = &holder {
        let member = crate::org::members::check(factory, endpoint_id, pass);
        let may = member.as_ref().is_ok_and(|member| may_use(factory, &member.person));
        if let Ok(member) = &member {
            let outcome = match (may, &checked) {
                (false, _) => v1::ActivityOutcome::NotAllowed,
                (true, Ok(_)) => v1::ActivityOutcome::Done,
                (true, Err(_)) => v1::ActivityOutcome::Failed,
            };
            note(factory, device, member, port, outcome);
        }
        if !may {
            return Err("You don't have access to this Claktory, so this sign-in can't finish here.".to_owned());
        }
    }
    let member = matches!(holder, crate::remote::KeyHolder::Member { .. });
    checked.map(|port| (holder.device().to_owned(), port, member))
}

/// Whether the device of the organization's at `endpoint_id` may still
/// forward: still connected with a pass that checks out, and its person
/// may still `use` this Claktory. When it's its person who may not, that
/// goes in its Device activity.
fn still_may(factory: &Factory, endpoint_id: &str, port: u16) -> bool {
    let Some(crate::remote::KeyHolder::Member { device, pass }) = factory.device_by_key(endpoint_id) else { return false };
    let Ok(member) = crate::org::members::check(factory, endpoint_id, &pass) else { return false };
    let may = may_use(factory, &member.person);
    if !may {
        note(factory, &device, &member, Some(port), v1::ActivityOutcome::NotAllowed);
    }
    may
}

/// Ends once the device of the organization's at `endpoint_id` may no
/// longer forward (or Claktory is going away): checked again whenever the
/// grants or people in force change, and every `RECHECK`.
async fn taken_away(factory: &Weak<Factory>, endpoint_id: &str, port: u16) {
    let Some(mut changed) = factory.upgrade().map(|factory| crate::grants::watch(&factory)) else { return };
    loop {
        // Once before waiting too, for a change since it was let in.
        match factory.upgrade() {
            Some(factory) if still_may(&factory, endpoint_id, port) => {}
            _ => return,
        }
        tokio::select! {
            changed = changed.changed() => {
                if changed.is_err() {
                    return;
                }
            }
            () = tokio::time::sleep(RECHECK) => {}
        }
    }
}

/// The port asked for, if it's one that may be reached.
fn checked(factory: &Factory, port: Option<u16>) -> Result<u16, String> {
    let Some(port) = port.filter(|port| *port != 0) else {
        return Err("That isn't a port.".to_owned());
    };
    if factory.remote.listener_port() == Some(port) {
        return Err(format!("Port {port} is Claktory's own."));
    }
    Ok(port)
}

/// Whether `person` may `use` this Claktory, which reaches this machine's
/// localhost already (RunCommand): what forwarding needs.
fn may_use(factory: &Factory, person: &claktory_link::Principal) -> bool {
    let Some(here) = crate::link::here(factory) else { return false };
    crate::grants::caller_may(factory, person, crate::grants::Permission::Use, &claktory_link::Place::Claktory(here))
        == crate::grants::Decision::Allowed
}

/// A device of the organization's forwarding to `port`, in its Device
/// activity, so its person's Claktory shows what was reached.
fn note(factory: &Factory, device: &str, member: &crate::org::members::Member, port: Option<u16>, outcome: v1::ActivityOutcome) {
    let what = port.map_or_else(|| "a port".to_owned(), |port| format!("port {port}"));
    let entry = crate::activity::Entry::new(format!("forward:{what}"), format!("Reached {what} on this computer"));
    let actor = crate::activity::Actor { device_id: crate::activity::device_id(device), device_name: member.label(), session_id: 0 };
    crate::activity::record(factory, &actor, &entry, outcome);
}

async fn forward(factory: Weak<Factory>, endpoint_id: &str, mut send: SendStream, mut receive: RecvStream) {
    let port = match tokio::time::timeout(HEADER, header(&mut receive)).await {
        Ok(Some(port)) => Some(port),
        _ => None,
    };
    let Some(strong) = factory.upgrade() else { return };
    let checked = refusal(&strong, endpoint_id, port);
    let machine = crate::remote::machine_name();
    drop(strong);
    let (device, port, member) = match checked {
        Ok(found) => found,
        Err(why) => {
            tracing::info!(endpoint = %endpoint_id, ?port, %why, "refused to forward localhost");
            return no(send, &why).await;
        }
    };
    let Some(socket) = connect(port).await else {
        tracing::info!(%device, port, "forwarding localhost: nothing listens there");
        return no(send, &format!("Nothing is listening on port {port} on {machine}.")).await;
    };
    if send.write_all(b"ok\n").await.is_err() {
        return;
    }
    tracing::info!(%device, port, "forwarding localhost");
    let (mut read, mut write) = socket.into_split();
    let up = async {
        let copied = tokio::io::copy(&mut receive, &mut write).await.unwrap_or(0);
        let _ = write.shutdown().await;
        copied
    };
    let down = async {
        let copied = tokio::io::copy(&mut read, &mut send).await.unwrap_or(0);
        let _ = send.finish();
        copied
    };
    let copied = async { tokio::join!(up, down) };
    // A device of the organization's forwards only while it may.
    let copied = if member {
        tokio::select! {
            copied = copied => Some(copied),
            () = taken_away(&factory, endpoint_id, port) => None,
        }
    } else {
        Some(copied.await)
    };
    match copied {
        Some((up, down)) => tracing::info!(%device, port, bytes_in = up, bytes_out = down, "forward ended"),
        None => {
            let _ = send.reset(0u32.into());
            let _ = receive.stop(0u32.into());
            tracing::info!(%device, port, "forward cut: the device may no longer use this Claktory");
        }
    }
}

/// The port in `port <N>\n`, read a byte at a time so nothing after it is
/// taken.
async fn header(receive: &mut RecvStream) -> Option<u16> {
    let mut line = Vec::new();
    loop {
        let byte = receive.read_u8().await.ok()?;
        if byte == b'\n' {
            break;
        }
        line.push(byte);
        if line.len() > HEADER_MAX {
            return None;
        }
    }
    std::str::from_utf8(&line).ok()?.strip_prefix("port ")?.trim().parse().ok()
}

async fn no(mut send: SendStream, why: &str) {
    let line = format!("no {}\n", why.replace('\n', " "));
    let _ = send.write_all(line.as_bytes()).await;
    let _ = send.finish();
}

/// What listens on `port`, on 127.0.0.1 or else [::1].
async fn connect(port: u16) -> Option<TcpStream> {
    for ip in [Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()] {
        if let Ok(Ok(socket)) = tokio::time::timeout(CONNECT, TcpStream::connect(SocketAddr::new(ip, port))).await {
            let _ = socket.set_nodelay(true);
            return Some(socket);
        }
    }
    None
}
