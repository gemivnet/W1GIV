//! Random bytes from the operating system: keys, nonces, tokens, pairing codes and lock ids.

/// Fills `b`. A system that gives none stops the caller: nothing may go on with a guessable secret.
pub(crate) fn fill(b: &mut [u8]) {
    getrandom::fill(b).expect("the system gave no random bytes");
}
