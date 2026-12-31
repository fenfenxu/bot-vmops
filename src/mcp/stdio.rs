use std::{
    fs::File,
    io::{self, Read, Write},
    os::fd::{AsRawFd, FromRawFd},
    pin::Pin,
    task::{Context, Poll, ready},
};
use tokio::io::{AsyncRead, AsyncWrite, Interest, ReadBuf, unix::AsyncFd};

pub(super) struct Pipe {
    inner: AsyncFd<File>,
    original_flags: i32,
}

impl Pipe {
    fn duplicate(fd: i32, interest: Interest) -> io::Result<Self> {
        // SAFETY: fcntl duplicates a process-owned standard descriptor. File
        // takes ownership of only the new descriptor and closes it on error.
        let duplicate = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
        if duplicate < 0 {
            return Err(io::Error::last_os_error());
        }
        let file = unsafe { File::from_raw_fd(duplicate) };
        // Regular files are not pollable by epoll. Require the pipes or
        // sockets supplied by an MCP host on all supported Unix systems.
        use std::os::unix::fs::FileTypeExt;
        let kind = file.metadata()?.file_type();
        if !kind.is_fifo() && !kind.is_socket() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "MCP stdio requires pipes or sockets",
            ));
        }
        let original_flags = unsafe { libc::fcntl(duplicate, libc::F_GETFL) };
        if original_flags < 0
            || unsafe { libc::fcntl(duplicate, libc::F_SETFL, original_flags | libc::O_NONBLOCK) }
                < 0
        {
            return Err(io::Error::last_os_error());
        }
        // A duplicate shares flags with the original; restore them even if
        // registration fails or the transport is cancelled.
        // SAFETY: File exclusively owns the duplicated descriptor. Its raw
        // descriptor stays open and unchanged until AsyncFd is dropped.
        match unsafe { AsyncFd::register_with_interest(file, interest) } {
            Ok(inner) => Ok(Self {
                inner,
                original_flags,
            }),
            Err(error) => {
                let (file, error) = error.into_parts();
                unsafe {
                    libc::fcntl(file.as_raw_fd(), libc::F_SETFL, original_flags);
                }
                Err(error)
            }
        }
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        unsafe {
            libc::fcntl(self.inner.as_raw_fd(), libc::F_SETFL, self.original_flags);
        }
    }
}

impl AsyncRead for Pipe {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        loop {
            let mut ready = ready!(self.inner.poll_read_ready(cx))?;
            match ready.try_io(|inner| inner.get_ref().read(buf.initialize_unfilled())) {
                Ok(Ok(length)) => {
                    buf.advance(length);
                    return Poll::Ready(Ok(()));
                }
                Ok(Err(error)) => return Poll::Ready(Err(error)),
                Err(_) => continue,
            }
        }
    }
}

impl AsyncWrite for Pipe {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        loop {
            let mut ready = ready!(self.inner.poll_write_ready(cx))?;
            match ready.try_io(|inner| inner.get_ref().write(buf)) {
                Ok(result) => return Poll::Ready(result),
                Err(_) => continue,
            }
        }
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

pub(super) fn pipes() -> io::Result<(Pipe, Pipe)> {
    Ok((
        Pipe::duplicate(0, Interest::READABLE)?,
        Pipe::duplicate(1, Interest::WRITABLE)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{
        Cli,
        mcp::{LocalService, run},
    };
    use clap::Parser;
    use std::future::pending;
    use tokio::{
        net::UnixStream,
        time::{Duration, timeout},
    };

    fn pipe() -> (File, File) {
        let mut fds = [-1; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        // SAFETY: pipe returned two distinct descriptors owned by this test.
        unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) }
    }

    #[tokio::test]
    async fn pipe_shutdown_closes_duplicates_and_restores_original_descriptor_flags() {
        // Repeat over actual pollable descriptors; verify closure directly,
        // rather than relying on a process-wide FD count affected by tests.
        for _ in 0..32 {
            let (input, host_input) = pipe();
            let (host_output, output) = pipe();
            let mut host_output =
                Pipe::duplicate(host_output.as_raw_fd(), Interest::READABLE).unwrap();
            let input_flags = unsafe { libc::fcntl(input.as_raw_fd(), libc::F_GETFL) };
            let output_flags = unsafe { libc::fcntl(output.as_raw_fd(), libc::F_GETFL) };
            let reader = Pipe::duplicate(input.as_raw_fd(), Interest::READABLE).unwrap();
            let writer = Pipe::duplicate(output.as_raw_fd(), Interest::WRITABLE).unwrap();
            let cli =
                Cli::try_parse_from(["bot-vm-ops", "--server", "http://example.com", "health"])
                    .unwrap();
            let service = LocalService::new(&cli);
            drop(host_input);
            timeout(
                Duration::from_secs(1),
                run(reader, writer, service, pending()),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(
                unsafe { libc::fcntl(input.as_raw_fd(), libc::F_GETFL) },
                input_flags
            );
            assert_eq!(
                unsafe { libc::fcntl(output.as_raw_fd(), libc::F_GETFL) },
                output_flags
            );
            drop(input);
            drop(output);
            use tokio::io::AsyncReadExt;
            let mut byte = [0];
            assert_eq!(
                timeout(Duration::from_secs(1), host_output.read(&mut byte))
                    .await
                    .unwrap()
                    .unwrap(),
                0
            );
        }
    }

    #[tokio::test]
    async fn shutdown_drops_a_pipe_read_that_never_receives_input() {
        let (_host_input, input) = UnixStream::pair().unwrap();
        let (_host_output, output) = UnixStream::pair().unwrap();
        let reader = Pipe::duplicate(input.as_raw_fd(), Interest::READABLE).unwrap();
        let writer = Pipe::duplicate(output.as_raw_fd(), Interest::WRITABLE).unwrap();
        let cli = Cli::try_parse_from(["bot-vm-ops", "--server", "http://example.com", "health"])
            .unwrap();
        let service = LocalService::new(&cli);
        timeout(
            Duration::from_secs(1),
            run(reader, writer, service, async {
                tokio::task::yield_now().await;
            }),
        )
        .await
        .unwrap()
        .unwrap();
    }
}
