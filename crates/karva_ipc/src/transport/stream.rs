//! Connected local stream operations shared by controller and worker.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::time::Duration;

use anyhow::{Context, Result};
#[cfg(unix)]
use rustix::net::sockopt;

use super::ControllerEndpoint;

/// Socket room for frames sent while the controller's reader is not running.
///
/// The controller drops whatever a worker leaves unread 50 ms after it exits, so
/// this must stay small enough to decode well within that window.
// Receipt: a test sends about 200 bytes. On the 253,352-test README benchmark
// with 14 workers, 64 KiB and 256 KiB both cut CPU time from 28.5 s to 25 s.
#[cfg(unix)]
const BURST_BYTES: usize = 64 * 1024;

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

    /// Makes room for a burst of small frames, returning whether it is available.
    ///
    /// macOS gives Unix sockets 8 KiB, about 40 tests, so a worker would block
    /// whenever the controller's reader waited for a busy processor. Larger
    /// system defaults are kept. TCP connections keep their own buffering.
    pub fn reserve_burst(&self) -> bool {
        match self {
            Self::Tcp(_) => false,
            #[cfg(unix)]
            Self::Unix(stream) => reserve_unix_burst(stream).is_ok(),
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

/// Grows whichever socket buffers are smaller than one burst.
#[cfg(unix)]
fn reserve_unix_burst(stream: &UnixStream) -> rustix::io::Result<()> {
    if sockopt::socket_send_buffer_size(stream)? < BURST_BYTES {
        sockopt::set_socket_send_buffer_size(stream, BURST_BYTES)?;
    }
    if sockopt::socket_recv_buffer_size(stream)? < BURST_BYTES {
        sockopt::set_socket_recv_buffer_size(stream, BURST_BYTES)?;
    }
    Ok(())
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
