// SPDX-License-Identifier: MIT OR Apache-2.0
//! UART bridges: a TCP listener per UART. Bytes from the client go to the UART's RX queue;
//! bytes the firmware transmits go to the client. For a tty, run e.g.
//! `socat pty,link=/tmp/h3-cable,raw,echo=0 tcp:127.0.0.1:7001`.

use crate::board::Uart;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};

pub struct TcpBridge {
    listener: TcpListener,
    client: Option<TcpStream>,
    sent: usize,
    pub name: String,
}

impl TcpBridge {
    pub fn bind(addr: &str, name: &str) -> std::io::Result<Self> {
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        eprintln!("[{name}] listening on {}", listener.local_addr()?);
        Ok(TcpBridge { listener, client: None, sent: 0, name: name.into() })
    }

    pub fn poll(&mut self, u: &mut Uart) {
        if self.client.is_none() {
            if let Ok((s, peer)) = self.listener.accept() {
                let _ = s.set_nonblocking(true);
                let _ = s.set_nodelay(true);
                crate::diag!("[{}] client {peer}", self.name);
                self.client = Some(s);
                self.sent = u.tx.len(); // don't replay history
            }
        }
        let Some(s) = self.client.as_mut() else { return };
        let mut buf = [0u8; 4096];
        let mut drop = false;
        match s.read(&mut buf) {
            Ok(0) => drop = true,
            Ok(n) => u.rx.extend(&buf[..n]),
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            Err(_) => drop = true,
        }
        if !drop && self.sent < u.tx.len() {
            match s.write(&u.tx[self.sent..]) {
                Ok(n) => self.sent += n,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(_) => drop = true,
            }
        }
        if drop {
            crate::diag!("[{}] client gone", self.name);
            self.client = None;
        }
    }
}
