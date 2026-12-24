//! Interfaces du noyau. Tout le code `unsafe` du démon se trouve dans ce module.

pub mod hidp;
pub mod notify;
pub mod recovery;
pub mod rfkill;
pub mod socket;
pub mod uhid;
pub mod uinput;

use std::{
    io,
    os::fd::{AsRawFd, OwnedFd},
};
use tokio::io::{Interest, unix::AsyncFd};

/// Confie un descripteur au moteur asynchrone.
fn watch<T: AsRawFd + Into<OwnedFd>>(inner: T, interest: Interest) -> io::Result<AsyncFd<T>> {
    // SAFETY: un type convertible en `OwnedFd` possède son descripteur : il reste ouvert et ne change pas tant que
    // la valeur existe, et `AsyncFd` en devient le seul propriétaire.
    Ok(unsafe { AsyncFd::register_with_interest(inner, interest) }?)
}

/// Convertit le retour d'un appel système en résultat.
fn check(ret: libc::c_int) -> io::Result<libc::c_int> {
    if ret < 0 { Err(io::Error::last_os_error()) } else { Ok(ret) }
}

/// Remplit un tampon d'octets imprévisibles.
pub fn random(buffer: &mut [u8]) {
    // SAFETY: `buffer` est valide en écriture sur toute sa longueur. Sous 256 octets, l'appel ne peut ni échouer
    // ni rendre moins que demandé.
    let len = unsafe { libc::getrandom(buffer.as_mut_ptr().cast(), buffer.len(), 0) };
    assert_eq!(usize::try_from(len), Ok(buffer.len()), "générateur aléatoire du noyau indisponible");
}

/// Copie une chaîne dans un champ C de taille fixe, toujours terminé par un zéro.
fn fill(field: &mut [u8], text: &str) {
    let mut len = text.len().min(field.len() - 1);
    while !text.is_char_boundary(len) {
        len -= 1;
    }
    field.fill(0);
    field[..len].copy_from_slice(&text.as_bytes()[..len]);
}

/// Vue en octets d'une structure du noyau.
///
/// # Safety
///
/// `T` ne doit contenir aucun octet de remplissage non initialisé.
unsafe fn as_bytes<T: Copy>(value: &T) -> &[u8] {
    // SAFETY: la référence couvre exactement `size_of::<T>()` octets, initialisés d'après le contrat.
    unsafe { std::slice::from_raw_parts(std::ptr::from_ref(value).cast(), size_of::<T>()) }
}
