// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! TLS server connections over embassy-net's TCP sockets with rustls's
//! unbuffered API (spike quality).
//!
//! [`accept`] runs the handshake on an accepted [`TcpSocket`]; the
//! [`TlsSocket`] it returns splits into a reader and a writer that share the
//! rustls state through a `RefCell`, borrowed only in synchronous code, never
//! across an await (picoserve reads and writes at once only on upgraded
//! connections, and may drop a read on a timeout, so a read that's dropped
//! mid-way loses nothing).
//!
//! Buffers, all the caller's:
//! - `rx`: TLS records from the peer, at least one whole record (up to
//!   16,384 + 256 bytes: a peer may send full-size records);
//! - `plain`: decrypted data not yet read, at least one record's payload;
//! - `tx`: records on their way out, at least `OVERHEAD` more than a
//!   record's plaintext;
//! - `out`: plaintext gathered into the next record: writes collect here
//!   and go out as one record when it fills or on a flush (picoserve
//!   flushes after each response), so a response's small writes (status
//!   line, each header) don't each become a record and a TCP segment.
//!
//! Records the reader must send (a key update's answer, an alert) wait in a
//! small buffer for the writer's next write or flush: the reader has no
//! writer. The server sends no TLS 1.3 session tickets ([`server_config`]
//! turns them off), which would otherwise come out after the handshake.
//!
//! The halves are embedded-io-async's `Read` and `Write`. Feature `picoserve`
//! makes a [`TlsSocket`] a picoserve `Socket` too, to serve HTTPS; feature
//! `cortex-m4` adds `cortex_m4::provider`, a fast crypto provider for that
//! core. It needs a global allocator.

#![no_std]

extern crate alloc;

#[cfg(feature = "cortex-m4")]
pub mod cortex_m4;
#[cfg(feature = "picoserve")]
mod picoserve;

use alloc::sync::Arc;
use core::cell::RefCell;

use embassy_net::tcp::{self, TcpReader, TcpSocket, TcpWriter};
use embedded_io_async::{ErrorType, Read, Write};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, UnixTime};
use rustls::server::{ServerConfig, UnbufferedServerConnection};
use rustls::time_provider::TimeProvider;
use rustls::unbuffered::{ConnectionState, EncodeError, EncryptError, InsufficientSizeError, UnbufferedStatus};

/// Bytes a TLS 1.3 record adds to its payload (header 5, content type 1, tag
/// 16), with room to spare.
pub const OVERHEAD: usize = 64;
const PENDING: usize = 256;

/// No time source: a server that issues no tickets and asks for no client
/// certificate never needs one.
#[derive(Debug)]
struct NoClock;

impl TimeProvider for NoClock {
    fn current_time(&self) -> Option<UnixTime> {
        None
    }
}

/// A server's configuration for [`accept`]: one certificate and its key, no
/// client certificates, no session tickets, and the cipher suites in
/// `provider`'s order whatever the client prefers. (`cortex_m4::provider`
/// has ChaCha20-Poly1305 first, the fastest in software there.)
///
/// It has no clock, which such a server never needs; set the configuration's
/// `time_provider` to give it one.
///
/// # Errors
///
/// rustls's, if the provider can't use the key or lacks what a protocol
/// version needs.
pub fn server_config(provider: CryptoProvider, cert: CertificateDer<'static>, key: PrivateKeyDer<'static>) -> Result<ServerConfig, rustls::Error> {
    let mut config = ServerConfig::builder_with_details(Arc::new(provider), Arc::new(NoClock))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(alloc::vec![cert], key)?;
    config.send_tls13_tickets = 0;
    config.ignore_client_order = true;
    Ok(config)
}

/// Why a connection failed.
#[derive(Debug)]
pub enum Error {
    Tcp(tcp::Error),
    Tls(rustls::Error),
    /// The peer closed the TCP connection mid-handshake or mid-record.
    Eof,
    /// A buffer couldn't hold what it had to: a record bigger than `rx`, or
    /// more decrypted data than `plain` holds while writing.
    BufferFull,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Tcp(e) => write!(f, "TCP: {e:?}"),
            Self::Tls(e) => write!(f, "TLS: {e}"),
            Self::Eof => f.write_str("the peer closed the connection"),
            Self::BufferFull => f.write_str("a TLS buffer is too small"),
        }
    }
}

impl core::error::Error for Error {}

impl embedded_io_async::Error for Error {
    fn kind(&self) -> embedded_io_async::ErrorKind {
        embedded_io_async::ErrorKind::Other
    }
}

impl From<tcp::Error> for Error {
    fn from(e: tcp::Error) -> Self {
        Self::Tcp(e)
    }
}

impl From<rustls::Error> for Error {
    fn from(e: rustls::Error) -> Self {
        Self::Tls(e)
    }
}

/// What the state machine needs next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Decrypted data waits in `plain` (or the peer has closed).
    Plain,
    /// More bytes from the peer.
    Recv,
    /// Send what's been encoded (the output buffer is full or a flight ends).
    Flush,
    /// The handshake is done and nothing waits to be read.
    Ready,
    /// Application data was encrypted into the output.
    Wrote,
    /// Closed both ways.
    Closed,
}

/// Where encoded records go.
enum Out<'o> {
    /// The core's own small buffer (the reader's).
    Pending,
    /// A caller's buffer and how much of it is filled.
    Buf(&'o mut [u8], &'o mut usize),
}

/// The state both halves share.
struct Core<'b> {
    conn: UnbufferedServerConnection,
    rx: &'b mut [u8],
    rx_len: usize,
    plain: &'b mut [u8],
    plain_start: usize,
    plain_end: usize,
    pending: [u8; PENDING],
    pending_len: usize,
    peer_closed: bool,
    closed: bool,
}

impl Core<'_> {
    fn plain_len(&self) -> usize {
        self.plain_end - self.plain_start
    }

    /// Runs the state machine until it needs something: `app` is plaintext
    /// to encrypt (returned: the bytes taken).
    fn poll(&mut self, mut out: Out<'_>, app: Option<&[u8]>) -> Result<(Step, usize), Error> {
        loop {
            if self.plain_start == self.plain_end {
                self.plain_start = 0;
                self.plain_end = 0;
            }
            let UnbufferedStatus { mut discard, state } = self.conn.process_tls_records(&mut self.rx[..self.rx_len]);
            let mut taken = 0;
            let step = match state? {
                ConnectionState::ReadTraffic(mut traffic) => {
                    let mut copied = false;
                    while let Some(len) = traffic.peek_len() {
                        if self.plain.len() - self.plain_end < len.get() {
                            break;
                        }
                        let Some(record) = traffic.next_record() else { break };
                        let record = record?;
                        discard += record.discard;
                        self.plain[self.plain_end..self.plain_end + record.payload.len()].copy_from_slice(record.payload);
                        self.plain_end += record.payload.len();
                        copied = true;
                    }
                    if app.is_some() && copied {
                        None
                    } else if app.is_some() {
                        return Err(Error::BufferFull);
                    } else {
                        Some(Step::Plain)
                    }
                }
                ConnectionState::EncodeTlsData(mut encode) => {
                    let (buf, filled) = match &mut out {
                        Out::Pending => (&mut self.pending[..], &mut self.pending_len),
                        Out::Buf(buf, filled) => (&mut buf[..], &mut **filled),
                    };
                    match encode.encode(&mut buf[*filled..]) {
                        Ok(n) => {
                            *filled += n;
                            None
                        }
                        Err(EncodeError::InsufficientSize(InsufficientSizeError { .. })) => Some(Step::Flush),
                        Err(EncodeError::AlreadyEncoded) => None,
                    }
                }
                ConnectionState::TransmitTlsData(transmit) => {
                    transmit.done();
                    Some(Step::Flush)
                }
                ConnectionState::BlockedHandshake => Some(Step::Recv),
                ConnectionState::WriteTraffic(mut traffic) => match (app, &mut out) {
                    (Some(app), Out::Buf(buf, filled)) => {
                        let room = buf.len().saturating_sub(**filled + OVERHEAD);
                        let n = app.len().min(room).min(16_384);
                        if n == 0 {
                            Some(Step::Flush)
                        } else {
                            match traffic.encrypt(&app[..n], &mut buf[**filled..]) {
                                Ok(len) => {
                                    **filled += len;
                                    taken = n;
                                    Some(Step::Wrote)
                                }
                                Err(EncryptError::InsufficientSize(_)) => Some(Step::Flush),
                                Err(EncryptError::EncryptExhausted) => return Err(Error::Tls(rustls::Error::EncryptError)),
                            }
                        }
                    }
                    _ if self.plain_len() > 0 || self.peer_closed => Some(Step::Plain),
                    _ => Some(Step::Ready),
                },
                ConnectionState::PeerClosed => {
                    self.peer_closed = true;
                    None
                }
                ConnectionState::Closed => {
                    self.peer_closed = true;
                    self.closed = true;
                    Some(Step::Closed)
                }
                // Early data isn't enabled; anything newer is unexpected.
                _ => return Err(Error::Tls(rustls::Error::General(alloc::string::String::from("unexpected TLS state")))),
            };
            if discard > 0 {
                self.rx.copy_within(discard..self.rx_len, 0);
                self.rx_len -= discard;
            }
            if let Some(step) = step {
                return Ok((step, taken));
            }
        }
    }

    /// Appends bytes from the peer; how many fit.
    fn append(&mut self, data: &[u8]) -> usize {
        let n = data.len().min(self.rx.len() - self.rx_len);
        self.rx[self.rx_len..self.rx_len + n].copy_from_slice(&data[..n]);
        self.rx_len += n;
        n
    }

    fn take_plain(&mut self, buf: &mut [u8]) -> usize {
        let n = buf.len().min(self.plain_len());
        buf[..n].copy_from_slice(&self.plain[self.plain_start..self.plain_start + n]);
        self.plain_start += n;
        n
    }
}

/// An established TLS connection.
pub struct TlsSocket<'s, 'd, 'b> {
    socket: TcpSocket<'s, 'd>,
    core: RefCell<Core<'b>>,
    tx: &'b mut [u8],
    out: &'b mut [u8],
    out_len: usize,
}

/// Runs the server handshake on `socket` (already accepted).
///
/// # Errors
/// The handshake's failure, or the TCP connection's.
pub async fn accept<'s, 'd, 'b>(mut socket: TcpSocket<'s, 'd>, config: Arc<ServerConfig>, rx: &'b mut [u8], plain: &'b mut [u8], tx: &'b mut [u8], out: &'b mut [u8]) -> Result<TlsSocket<'s, 'd, 'b>, Error> {
    let mut core = Core {
        conn: UnbufferedServerConnection::new(config)?,
        rx,
        rx_len: 0,
        plain,
        plain_start: 0,
        plain_end: 0,
        pending: [0; PENDING],
        pending_len: 0,
        peer_closed: false,
        closed: false,
    };
    let mut filled = 0;
    loop {
        let (step, _) = core.poll(Out::Buf(tx, &mut filled), None)?;
        match step {
            Step::Flush => {
                socket.write_all(&tx[..filled]).await?;
                filled = 0;
                socket.flush().await?;
            }
            Step::Recv => {
                if core.rx_len == core.rx.len() {
                    return Err(Error::BufferFull);
                }
                let n = socket.read(&mut core.rx[core.rx_len..]).await?;
                if n == 0 {
                    return Err(Error::Eof);
                }
                core.rx_len += n;
            }
            Step::Ready | Step::Plain => {
                if filled > 0 {
                    socket.write_all(&tx[..filled]).await?;
                    socket.flush().await?;
                }
                return Ok(TlsSocket {
                    socket,
                    core: RefCell::new(core),
                    tx,
                    out,
                    out_len: 0,
                });
            }
            Step::Closed => return Err(Error::Eof),
            Step::Wrote => {}
        }
    }
}

impl ErrorType for TlsSocket<'_, '_, '_> {
    type Error = Error;
}

/// The reading half.
pub struct TlsReader<'a, 'd, 'b> {
    reader: TcpReader<'a, 'd>,
    core: &'a RefCell<Core<'b>>,
}

/// The writing half.
pub struct TlsWriter<'a, 'd, 'b> {
    writer: TcpWriter<'a, 'd>,
    core: &'a RefCell<Core<'b>>,
    tx: &'a mut [u8],
    /// Plaintext gathered into the next record, up to one record's worth.
    out: &'a mut [u8],
    out_len: &'a mut usize,
}

impl ErrorType for TlsReader<'_, '_, '_> {
    type Error = Error;
}

impl ErrorType for TlsWriter<'_, '_, '_> {
    type Error = Error;
}

impl Read for TlsReader<'_, '_, '_> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            let step = {
                let mut core = self.core.borrow_mut();
                if core.plain_len() > 0 {
                    return Ok(core.take_plain(buf));
                }
                if core.peer_closed {
                    return Ok(0);
                }
                let pending = core.pending_len;
                let (step, _) = core.poll(Out::Pending, None)?;
                if step == Step::Flush && core.pending_len == pending && core.pending_len == PENDING {
                    return Err(Error::BufferFull);
                }
                step
            };
            match step {
                Step::Plain | Step::Flush | Step::Wrote => {}
                Step::Closed => return Ok(0),
                Step::Recv | Step::Ready => {
                    let core = self.core;
                    let mut ended = false;
                    self.reader
                        .read_with(|data| {
                            ended = data.is_empty();
                            core.borrow_mut().append(data)
                        })
                        .await?;
                    if ended {
                        // The TCP stream ended without a close_notify.
                        return Ok(0);
                    }
                    if self.core.borrow().rx_len == self.core.borrow().rx.len() {
                        // A full buffer with no whole record in it.
                        let (step, _) = self.core.borrow_mut().poll(Out::Pending, None)?;
                        if matches!(step, Step::Recv | Step::Ready) {
                            return Err(Error::BufferFull);
                        }
                    }
                }
            }
        }
    }
}

/// Sends what the reader left waiting.
async fn send_pending(writer: &mut TcpWriter<'_, '_>, core: &RefCell<Core<'_>>) -> Result<(), Error> {
    let mut pending = [0u8; PENDING];
    let n = {
        let mut core = core.borrow_mut();
        let n = core.pending_len;
        pending[..n].copy_from_slice(&core.pending[..n]);
        core.pending_len = 0;
        n
    };
    if n > 0 {
        writer.write_all(&pending[..n]).await?;
    }
    Ok(())
}

/// Encrypts all of `data` into records (as few as `tx` allows) and sends
/// them.
async fn seal(writer: &mut TcpWriter<'_, '_>, core: &RefCell<Core<'_>>, tx: &mut [u8], mut data: &[u8]) -> Result<(), Error> {
    send_pending(writer, core).await?;
    while !data.is_empty() {
        let mut filled = 0;
        let (step, taken) = core.borrow_mut().poll(Out::Buf(tx, &mut filled), Some(data))?;
        if filled > 0 {
            writer.write_all(&tx[..filled]).await?;
        }
        data = &data[taken..];
        match step {
            Step::Wrote | Step::Flush => {}
            Step::Closed => return Err(Error::Eof),
            Step::Plain | Step::Recv | Step::Ready => return Err(Error::BufferFull),
        }
    }
    Ok(())
}

impl TlsWriter<'_, '_, '_> {
    /// The plaintext one record carries here.
    fn capacity(&self) -> usize {
        self.out.len().min(self.tx.len() - OVERHEAD).min(16_384)
    }

    /// Seals what's gathered into a record and sends it.
    async fn seal_out(&mut self) -> Result<(), Error> {
        let n = core::mem::take(self.out_len);
        seal(&mut self.writer, self.core, self.tx, &self.out[..n]).await
    }
}

impl Write for TlsWriter<'_, '_, '_> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, Error> {
        let capacity = self.capacity();
        if *self.out_len == 0 && buf.len() >= capacity {
            // A whole record's worth: straight out, no copy.
            seal(&mut self.writer, self.core, self.tx, &buf[..capacity]).await?;
            return Ok(capacity);
        }
        if *self.out_len == capacity {
            self.seal_out().await?;
        }
        let n = buf.len().min(capacity - *self.out_len);
        self.out[*self.out_len..*self.out_len + n].copy_from_slice(&buf[..n]);
        *self.out_len += n;
        Ok(n)
    }

    async fn flush(&mut self) -> Result<(), Error> {
        if *self.out_len > 0 {
            self.seal_out().await?;
        }
        send_pending(&mut self.writer, self.core).await?;
        self.writer.flush().await?;
        Ok(())
    }
}

impl<'d, 'b> TlsSocket<'_, 'd, 'b> {
    /// The reading and writing halves.
    pub fn split(&mut self) -> (TlsReader<'_, 'd, 'b>, TlsWriter<'_, 'd, 'b>) {
        let (reader, writer) = self.socket.split();
        (
            TlsReader { reader, core: &self.core },
            TlsWriter {
                writer,
                core: &self.core,
                tx: self.tx,
                out: self.out,
                out_len: &mut self.out_len,
            },
        )
    }

    /// Resets the TCP connection, and waits for the reset to go out.
    ///
    /// # Errors
    ///
    /// The TCP connection's.
    pub async fn abort(mut self) -> Result<(), Error> {
        TcpSocket::abort(&mut self.socket);
        Ok(self.socket.flush().await?)
    }

    /// Seals what's still gathered in `out` into records and sends them.
    ///
    /// # Errors
    ///
    /// The connection's.
    async fn finish(&mut self) -> Result<(), Error> {
        if self.out_len > 0 {
            let n = core::mem::take(&mut self.out_len);
            let (_, mut writer) = self.socket.split();
            seal(&mut writer, &self.core, self.tx, &self.out[..n]).await?;
        }
        Ok(())
    }

    /// Sends a `close_notify`, then closes the TCP side and lets it drain.
    async fn close_notify(mut self) -> Result<(), Error> {
        let mut filled = 0;
        {
            let mut core = self.core.borrow_mut();
            if let Ok(ConnectionState::WriteTraffic(mut traffic)) = core.conn.process_tls_records(&mut []).state
                && let Ok(n) = traffic.queue_close_notify(self.tx)
            {
                filled = n;
            }
        }
        if filled > 0 {
            self.socket.write_all(&self.tx[..filled]).await?;
        }
        self.socket.close();
        Ok(self.socket.flush().await?)
    }

    /// Closes the connection: what's still gathered, a `close_notify`, then
    /// the TCP side.
    ///
    /// # Errors
    ///
    /// The connection's.
    pub async fn close(mut self) -> Result<(), Error> {
        self.finish().await?;
        self.close_notify().await
    }
}
