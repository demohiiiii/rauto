use nix::sys::memfd::{MFdFlags, memfd_create};
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::path::PathBuf;

pub(crate) struct MemoryKey(File);

impl MemoryKey {
    pub fn new(key: &str) -> io::Result<Self> {
        let mut file = File::from(memfd_create("rauto-terminal", MFdFlags::MFD_CLOEXEC)?);
        file.write_all(key.as_bytes())?;
        Ok(Self(file))
    }

    pub fn path(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.0.as_raw_fd()))
    }
}
