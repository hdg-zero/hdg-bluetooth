//! Dialogue avec systemd : démarrage terminé et chien de garde.

use std::{
    env,
    os::{
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr, UnixDatagram},
    },
    time::Duration,
};

/// Envoie un état à systemd. Sans effet hors d'un service `Type=notify`.
pub fn send(state: &str) {
    let Some(path) = env::var_os("NOTIFY_SOCKET") else { return };
    let addr = match path.as_encoded_bytes() {
        [b'@', name @ ..] => SocketAddr::from_abstract_name(name),
        _ => SocketAddr::from_pathname(&path),
    };
    let result = addr.and_then(|addr| UnixDatagram::unbound()?.send_to_addr(state.as_bytes(), &addr));
    if let Err(error) = result {
        tracing::warn!(%error, "systemd injoignable");
    }
}

/// Période à laquelle systemd attend un signe de vie, divisée par deux par sécurité.
#[must_use]
pub fn watchdog_period() -> Option<Duration> {
    let micros: u64 = env::var("WATCHDOG_USEC").ok()?.parse().ok()?;
    (micros > 0).then(|| Duration::from_micros(micros / 2))
}
