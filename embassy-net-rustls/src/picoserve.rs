// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! A [`TlsSocket`] as a picoserve `Socket`.

use ::picoserve::io::{Socket, Write};
use ::picoserve::{EmbassyRuntime, Timeouts, Timer};

use crate::{Error, TlsReader, TlsSocket, TlsWriter};

impl Write for TlsWriter<'_, '_, '_> {
    async fn write_with<F: FnOnce(::picoserve::mem::BorrowedCursor<'_>) -> R, R>(&mut self, f: F) -> Result<R, Error> {
        let capacity = self.capacity();
        if *self.out_len == capacity {
            self.seal_out().await?;
        }
        let mut buffer = ::picoserve::mem::BorrowedBuffer::new(&mut self.out[*self.out_len..capacity]);
        let output = f(buffer.unfilled());
        *self.out_len += buffer.len();
        Ok(output)
    }
}

impl<'d, 'b> Socket<EmbassyRuntime> for TlsSocket<'_, 'd, 'b> {
    type Error = Error;
    type ReadHalf<'a>
        = TlsReader<'a, 'd, 'b>
    where
        Self: 'a;
    type WriteHalf<'a>
        = TlsWriter<'a, 'd, 'b>
    where
        Self: 'a;

    fn split(&mut self) -> (Self::ReadHalf<'_>, Self::WriteHalf<'_>) {
        TlsSocket::split(self)
    }

    async fn abort<T: Timer<EmbassyRuntime>>(self, timeouts: &Timeouts, timer: &T) -> Result<(), ::picoserve::Error<Error>> {
        timer.run_with_timeout(timeouts.write, TlsSocket::abort(self)).await.map_err(::picoserve::Error::WriteTimeout)?.map_err(::picoserve::Error::Write)
    }

    async fn shutdown<T: Timer<EmbassyRuntime>>(mut self, timeouts: &Timeouts, timer: &T) -> Result<(), ::picoserve::Error<Error>> {
        // `TlsSocket::close`, each step with a write timeout of its own.
        timer.run_with_timeout(timeouts.write, self.finish()).await.map_err(::picoserve::Error::WriteTimeout)?.map_err(::picoserve::Error::Write)?;
        timer.run_with_timeout(timeouts.write, self.close_notify()).await.map_err(::picoserve::Error::WriteTimeout)?.map_err(::picoserve::Error::Write)
    }
}
