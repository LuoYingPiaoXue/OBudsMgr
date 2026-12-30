//! Synchronous access to the RFCOMM socket handed to us by BlueZ.
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::Errno,
    net::{self, RecvFlags, SendFlags, Shutdown, SocketType, sockopt},
};
use std::{
    io::{self, Read, Write},
    os::fd::OwnedFd,
    time::{Duration, Instant},
};

pub(super) struct Stream {
    fd: OwnedFd,
}

impl Stream {
    pub(super) fn new(fd: OwnedFd) -> io::Result<Self> {
        if sockopt::socket_type(&fd)? != SocketType::STREAM {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "BlueZ 返回的连接不是 RFCOMM 字节流",
            ));
        }
        Ok(Self { fd })
    }

    // RequestDisconnection can interrupt a worker without taking its I/O lock.
    pub(super) fn shutdown(&self) {
        let _ = net::shutdown(&self.fd, Shutdown::Both);
    }

    // The descriptor can share file status flags with BlueZ. Use per-call
    // DONTWAIT and keep one deadline across spurious readiness notifications.
    fn transfer(
        &self,
        interest: PollFlags,
        timeout: Duration,
        mut operation: impl FnMut() -> rustix::io::Result<usize>,
    ) -> io::Result<usize> {
        let end = Instant::now() + timeout;
        let mut fds = [PollFd::new(&self.fd, interest)];
        loop {
            let remaining = end
                .checked_duration_since(Instant::now())
                .ok_or(io::ErrorKind::TimedOut)?;
            let limit = Timespec::try_from(remaining).expect("timeout is at most two seconds");
            if poll(&mut fds, Some(&limit))? == 0 {
                return Err(io::ErrorKind::TimedOut.into());
            }
            // Let recv drain any bytes queued before a hangup and report EOF.
            match operation() {
                Err(Errno::AGAIN)
                    if fds[0].revents().intersects(PollFlags::HUP | PollFlags::ERR) =>
                {
                    return Err(io::ErrorKind::ConnectionReset.into());
                }
                Err(Errno::AGAIN) => continue,
                result => return Ok(result?),
            }
        }
    }
}

impl Read for &Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        self.transfer(PollFlags::IN, Duration::from_millis(200), || {
            net::recv(&self.fd, &mut *buf, RecvFlags::DONTWAIT).map(|(n, _)| n)
        })
    }
}

impl Write for &Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        self.transfer(PollFlags::OUT, Duration::from_secs(2), || {
            net::send(&self.fd, buf, SendFlags::DONTWAIT | SendFlags::NOSIGNAL)
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::{UnixDatagram, UnixStream};

    #[test]
    fn idle_timeout_preserves_stream_and_pending_bytes_precede_eof() -> io::Result<()> {
        let (socket, mut peer) = UnixStream::pair()?;
        socket.set_nonblocking(true)?;
        peer.set_read_timeout(Some(Duration::from_secs(2)))?;
        let stream = Stream::new(socket.into())?;
        let mut link = &stream;
        let mut byte = [0];
        assert_eq!(link.read(&mut [])?, 0);
        assert_eq!(
            link.read(&mut byte).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        link.write_all(&[0xaa])?;
        peer.read_exact(&mut byte)?;
        assert_eq!(byte, [0xaa]);
        peer.write_all(&[0x07])?;
        drop(peer);
        link.read_exact(&mut byte)?;
        assert_eq!(byte, [0x07]);
        assert_eq!(link.read(&mut byte)?, 0);
        assert_eq!(
            link.write(&byte).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        Ok(())
    }

    #[test]
    fn shutdown_ends_reader_while_peer_stays_open() -> io::Result<()> {
        let (socket, _peer) = UnixStream::pair()?;
        let stream = Stream::new(socket.into())?;
        let n = std::thread::scope(|scope| {
            let reader = scope.spawn(|| (&stream).read(&mut [0]));
            stream.shutdown();
            reader.join().unwrap()
        })?;
        assert_eq!(n, 0);
        Ok(())
    }

    #[test]
    fn rejects_non_stream_descriptor() -> io::Result<()> {
        let socket = UnixDatagram::unbound()?;
        assert!(matches!(
            Stream::new(socket.into()),
            Err(e) if e.kind() == io::ErrorKind::InvalidData
        ));
        Ok(())
    }
}
