//! 一條連線的 socket：主機的 port (TCP)，或同一個程序內接到子程序的一對 (Unix)。

use std::io::{Read, Result, Write};
use std::net::{Shutdown, TcpStream};
use std::os::unix::net::UnixStream;
use std::time::Duration;

#[derive(Debug)]
pub enum Sock {
    Tcp(TcpStream),
    Unix(UnixStream),
}

impl From<TcpStream> for Sock {
    fn from(s: TcpStream) -> Self {
        Sock::Tcp(s)
    }
}

impl From<UnixStream> for Sock {
    fn from(s: UnixStream) -> Self {
        Sock::Unix(s)
    }
}

impl Sock {
    pub fn try_clone(&self) -> Result<Self> {
        Ok(match self {
            Sock::Tcp(s) => Sock::Tcp(s.try_clone()?),
            Sock::Unix(s) => Sock::Unix(s.try_clone()?),
        })
    }

    pub fn shutdown(&self, how: Shutdown) -> Result<()> {
        match self {
            Sock::Tcp(s) => s.shutdown(how),
            Sock::Unix(s) => s.shutdown(how),
        }
    }

    /// 讀取最多等多久；`None` 為一直等
    pub fn set_read_timeout(&self, wait: Option<Duration>) -> Result<()> {
        match self {
            Sock::Tcp(s) => s.set_read_timeout(wait),
            Sock::Unix(s) => s.set_read_timeout(wait),
        }
    }

    /// 小段資料立即送出，不等上一段的確認 (否則每個請求可能多約 40 ms)
    pub fn send_at_once(&self) {
        if let Sock::Tcp(s) = self {
            let _ = s.set_nodelay(true);
        }
    }
}

fn read_from<'a, S>(mut s: &'a S, buf: &mut [u8]) -> Result<usize>
where
    &'a S: Read,
{
    s.read(buf)
}

fn write_to<'a, S>(mut s: &'a S, buf: &[u8]) -> Result<usize>
where
    &'a S: Write,
{
    s.write(buf)
}

impl Read for &Sock {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        match self {
            Sock::Tcp(s) => read_from(s, buf),
            Sock::Unix(s) => read_from(s, buf),
        }
    }
}

impl Write for &Sock {
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        match self {
            Sock::Tcp(s) => write_to(s, buf),
            Sock::Unix(s) => write_to(s, buf),
        }
    }

    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}
