//! Connected local stream operations shared by controller and worker.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::time::Duration;

use anyhow::{Context, Result};

use super::ControllerEndpoint;

/// Connected local stream shared by the worker and controller reader.
pub enum ControllerStream {
    /// Loopback TCP stream.
    Tcp(TcpStream),

    /// Unix-domain stream.
    #[cfg(unix)]
    Unix(UnixStream),
}

impl ControllerStream {
    /// Connects to a controller endpoint.
    pub fn connect(endpoint: &ControllerEndpoint) -> Result<Self> {
        match endpoint {
            ControllerEndpoint::Tcp(address) => TcpStream::connect(address)
                .map(Self::Tcp)
                .with_context(|| format!("failed to connect to Karva controller at {address}")),
            #[cfg(unix)]
            ControllerEndpoint::Unix(path) => {
                UnixStream::connect(path).map(Self::Unix).with_context(|| {
                    format!(
                        "failed to connect to Unix controller socket `{}`",
                        path.display()
                    )
                })
            }
        }
    }

    /// Disables Nagle buffering for low-latency crash checkpoints on TCP.
    pub fn set_nodelay(&self, enabled: bool) -> Result<()> {
        match self {
            Self::Tcp(stream) => stream
                .set_nodelay(enabled)
                .context("failed to configure Karva controller connection"),
            #[cfg(unix)]
            Self::Unix(_) => Ok(()),
        }
    }

    /// Clones the stream for independent reader and shutdown handles.
    pub fn try_clone(&self) -> Result<Self> {
        match self {
            Self::Tcp(stream) => stream
                .try_clone()
                .map(Self::Tcp)
                .context("failed to clone Karva controller connection"),
            #[cfg(unix)]
            Self::Unix(stream) => stream
                .try_clone()
                .map(Self::Unix)
                .context("failed to clone Unix controller connection"),
        }
    }

    /// Configures blocking mode for a controller reader.
    pub fn set_nonblocking(&self, nonblocking: bool) -> Result<()> {
        match self {
            Self::Tcp(stream) => stream
                .set_nonblocking(nonblocking)
                .context("failed to configure Karva worker connection"),
            #[cfg(unix)]
            Self::Unix(stream) => stream
                .set_nonblocking(nonblocking)
                .context("failed to configure Unix worker connection"),
        }
    }

    /// Bounds a blocking read so controller-driven cancellation can be observed.
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> Result<()> {
        match self {
            Self::Tcp(stream) => stream
                .set_read_timeout(timeout)
                .context("failed to configure Karva worker connection read timeout"),
            #[cfg(unix)]
            Self::Unix(stream) => {
                let result = stream.set_read_timeout(timeout);
                // Darwin returns EINVAL when the peer reaches EOF between
                // accept and timeout setup. That stream cannot block, so the
                // timeout is no longer needed.
                #[cfg(target_os = "macos")]
                if result
                    .as_ref()
                    .is_err_and(|error| error.kind() == io::ErrorKind::InvalidInput)
                {
                    return Ok(());
                }
                result.context("failed to configure Unix worker connection read timeout")
            }
        }
    }

    /// Stops a blocked write now, and a blocked read now or at its read timeout.
    ///
    /// The caller must have set a read timeout. On macOS, shutting down the
    /// reading side clears that timeout, and a read that starts waiting at the
    /// same moment can miss the wakeup and then block forever. Only the writing
    /// side is shut down there, so the timeout still ends the read.
    pub fn interrupt(&self) -> io::Result<()> {
        let direction = if cfg!(target_os = "macos") {
            Shutdown::Write
        } else {
            Shutdown::Both
        };
        match self {
            Self::Tcp(stream) => stream.shutdown(direction),
            #[cfg(unix)]
            Self::Unix(stream) => stream.shutdown(direction),
        }
    }

    /// Closes both directions of a connection.
    pub fn shutdown(&self) -> io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.shutdown(Shutdown::Both),
            #[cfg(unix)]
            Self::Unix(stream) => stream.shutdown(Shutdown::Both),
        }
    }
}

impl Read for ControllerStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(stream) => stream.read(buffer),
            #[cfg(unix)]
            Self::Unix(stream) => stream.read(buffer),
        }
    }
}

impl Write for ControllerStream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(stream) => stream.write(buffer),
            #[cfg(unix)]
            Self::Unix(stream) => stream.write(buffer),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.flush(),
            #[cfg(unix)]
            Self::Unix(stream) => stream.flush(),
        }
    }
}
