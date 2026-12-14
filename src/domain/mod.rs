pub mod connection;
pub mod credential;
pub mod device;
pub mod execution;
pub mod orchestration;
pub mod scheduling;
pub mod task;
pub mod template;

pub mod netfact;

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;

    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        write!(&mut hex, "{byte:02x}").expect("writing to a string cannot fail");
    }
    hex
}
