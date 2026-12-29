//! Bytes and descriptors over a Unix socket.

use std::io;
use std::mem::{size_of, zeroed};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};

const MAX_FDS: usize = 4;
const CONTROL: usize = 64;

/// Room for the descriptors of one message, aligned for `cmsghdr`.
#[repr(align(8))]
struct Control([u8; CONTROL]);

/// Sends all of `bytes`; the descriptors go with the first of them.
pub fn send(socket: BorrowedFd, bytes: &[u8], fds: &[BorrowedFd]) -> io::Result<()> {
    assert!(fds.len() <= MAX_FDS && !bytes.is_empty());
    let raw: Vec<RawFd> = fds.iter().map(|f| f.as_raw_fd()).collect();
    let mut sent = 0;
    while sent < bytes.len() {
        let mut iov = libc::iovec { iov_base: bytes[sent..].as_ptr() as *mut _, iov_len: bytes.len() - sent };
        let mut control = Control([0; CONTROL]);
        // SAFETY: the message points at locals that outlive the call, and the
        // control buffer holds MAX_FDS descriptors.
        let n = unsafe {
            let mut message: libc::msghdr = zeroed();
            message.msg_iov = &mut iov;
            message.msg_iovlen = 1;
            if sent == 0 && !raw.is_empty() {
                let size = size_of::<RawFd>() * raw.len();
                message.msg_control = control.0.as_mut_ptr().cast();
                message.msg_controllen = libc::CMSG_SPACE(size as u32) as _;
                let head = libc::CMSG_FIRSTHDR(&message);
                (*head).cmsg_level = libc::SOL_SOCKET;
                (*head).cmsg_type = libc::SCM_RIGHTS;
                (*head).cmsg_len = libc::CMSG_LEN(size as u32) as _;
                std::ptr::copy_nonoverlapping(raw.as_ptr().cast(), libc::CMSG_DATA(head), size);
            }
            libc::sendmsg(socket.as_raw_fd(), &message, libc::MSG_NOSIGNAL)
        };
        match n {
            n if n >= 0 => sent += n as usize,
            _ => match io::Error::last_os_error() {
                e if e.kind() == io::ErrorKind::Interrupted => {}
                e => return Err(e),
            },
        }
    }
    Ok(())
}

/// Reads what is there, 0 at the end. Descriptors that came along join `fds`.
pub fn recv(socket: BorrowedFd, buf: &mut [u8], fds: &mut Vec<OwnedFd>) -> io::Result<usize> {
    loop {
        let mut iov = libc::iovec { iov_base: buf.as_mut_ptr().cast(), iov_len: buf.len() };
        let mut control = Control([0; CONTROL]);
        // SAFETY: as in `send`; every descriptor received is owned from here on.
        unsafe {
            let mut message: libc::msghdr = zeroed();
            message.msg_iov = &mut iov;
            message.msg_iovlen = 1;
            message.msg_control = control.0.as_mut_ptr().cast();
            message.msg_controllen = CONTROL as _;
            let n = libc::recvmsg(socket.as_raw_fd(), &mut message, libc::MSG_CMSG_CLOEXEC);
            if n < 0 {
                match io::Error::last_os_error() {
                    e if e.kind() == io::ErrorKind::Interrupted => continue,
                    e => return Err(e),
                }
            }
            let mut head = libc::CMSG_FIRSTHDR(&message);
            while !head.is_null() {
                if (*head).cmsg_level == libc::SOL_SOCKET && (*head).cmsg_type == libc::SCM_RIGHTS {
                    let count = ((*head).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / size_of::<RawFd>();
                    let data = libc::CMSG_DATA(head).cast::<RawFd>();
                    fds.extend((0..count).map(|i| OwnedFd::from_raw_fd(data.add(i).read_unaligned())));
                }
                head = libc::CMSG_NXTHDR(&message, head);
            }
            return Ok(n as usize);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::fd::AsFd;
    use std::os::unix::net::UnixStream;

    #[test]
    fn descriptors_arrive_with_their_message() {
        let (a, b) = UnixStream::pair().unwrap();
        let (mut mine, theirs) = UnixStream::pair().unwrap();
        send(a.as_fd(), b"take this", &[theirs.as_fd()]).unwrap();
        drop(theirs);
        let (mut buf, mut fds) = ([0; 64], Vec::new());
        assert_eq!(recv(b.as_fd(), &mut buf, &mut fds).unwrap(), 9);
        assert_eq!(fds.len(), 1);
        UnixStream::from(fds.pop().unwrap()).write_all(b"hi").unwrap();
        let mut got = String::new();
        // Ends because the only other copy is closed.
        mine.read_to_string(&mut got).unwrap();
        assert_eq!(got, "hi");
        drop(a);
        assert_eq!(recv(b.as_fd(), &mut buf, &mut fds).unwrap(), 0);
    }
}
