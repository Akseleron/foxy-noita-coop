use std::marker::PhantomData;

use bitcode::{DecodeOwned, Encode};
use quinn::{RecvStream, SendStream};
use tokio::io::AsyncReadExt;
use tracing::trace;

use super::DirectConnectionError;

pub(crate) struct SendMessageStream<Msg> {
    inner: SendStream,
    _phantom: PhantomData<fn(Msg)>,
}

pub(crate) struct RecvMessageStream<Msg> {
    inner: RecvStream,
    limit: usize,
    prepared: Option<usize>,
    _phantom: PhantomData<fn() -> Msg>,
}

impl<Msg: Encode> SendMessageStream<Msg> {
    pub(crate) fn new(inner: SendStream) -> Self {
        Self {
            inner,
            _phantom: PhantomData,
        }
    }

    pub(crate) async fn send(&mut self, msg: &Msg) -> Result<(), DirectConnectionError> {
        let encoded = bitcode::encode(msg);
        let len =
            u32::try_from(encoded.len()).map_err(|_| DirectConnectionError::MessageIoFailed)?;
        // Offer one complete record to Quinn. Two separate writes can
        // wake the packetizer with only a four-byte length on the wire.
        // Transfer ownership of the body instead of copying its bytes.
        let mut chunks = [len.to_be_bytes().to_vec().into(), encoded.into()];
        self.inner
            .write_all_chunks(&mut chunks)
            .await
            .map_err(|_| DirectConnectionError::MessageIoFailed)
    }
}

impl<Msg: DecodeOwned> RecvMessageStream<Msg> {
    pub(crate) fn new(inner: RecvStream, limit: usize) -> Self {
        Self {
            limit,
            prepared: None,
            inner,
            _phantom: PhantomData,
        }
    }

    // A replacement is committed only when the host starts a framed
    // application record. Cache that prefix so the normal reader sees the
    // complete first record. No extra wire bytes or unbounded read-ahead.
    pub(super) async fn prepare(&mut self) -> Result<(), DirectConnectionError> {
        if self.prepared.is_some() {
            return Ok(());
        }
        let len = self
            .inner
            .read_u32()
            .await
            .map_err(|_err| DirectConnectionError::MessageIoFailed)? as usize;
        trace!("Expecting message of len {len}");
        if len == 0 || len > self.limit {
            return Err(DirectConnectionError::MessageIoFailed);
        }
        self.prepared = Some(len);
        Ok(())
    }

    async fn recv_raw(&mut self) -> Result<Vec<u8>, DirectConnectionError> {
        self.prepare().await?;
        let len = self
            .prepared
            .take()
            .ok_or(DirectConnectionError::MessageIoFailed)?;
        let mut buf = vec![0; len];
        self.inner
            .read_exact(&mut buf)
            .await
            .map_err(|_err| DirectConnectionError::MessageIoFailed)?;
        Ok(buf)
    }
    pub(crate) async fn recv(&mut self) -> Result<Msg, DirectConnectionError> {
        let raw = self.recv_raw().await?;
        bitcode::decode(&raw).map_err(|_| DirectConnectionError::DecodeError)
    }
}
