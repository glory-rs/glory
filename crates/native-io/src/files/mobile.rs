//! Shared protocol-v1 file jobs. The host owns OS handles and physical permits.
use super::*;
use crate::mobile::{Client, poll_delay};

pub(super) trait Host: Send + Sync + 'static {
    fn begin_pick(&self, id: i64, packet: &[u8]) -> Result<i64, FileRejection>;
    fn poll_pick(&self, id: i64) -> Result<i64, FileRejection>;
    fn metadata(&self, id: i64) -> Result<Vec<u8>, FileRejection>;
    fn adopt(&self, id: i64) -> Result<bool, FileRejection>;
    fn cancel_pick(&self, id: i64);
    fn begin_read(
        &self,
        id: i64,
        file: i64,
        offset: i64,
        length: i64,
    ) -> Result<i64, FileRejection>;
    fn poll_read(&self, id: i64) -> Result<i64, FileRejection>;
    fn take_read(&self, id: i64, length: usize) -> Result<Vec<u8>, FileRejection>;
    fn cancel_read(&self, id: i64);
    fn release(&self, file: i64);
}

/// Bounded native file admission statistics reported by the platform ledger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub picker: usize,
    pub read_records: usize,
    pub handles: usize,
    pub jobs: usize,
    pub clients: usize,
    pub active_reads: usize,
    pub metadata_bytes: usize,
    pub declared_bytes: u64,
}

impl Stats {
    pub(super) fn decode(values: [i64; 8]) -> Result<Self, FileRejection> {
        if values.iter().any(|v| *v < 0)
            || values[0] > 1
            || values[1] > 4
            || values[2] > 160
            || values[3] > 170
            || values[4] > 32
            || values[5] > 4
            || values[6] > 160 * 1024
            || values[7] > 2 * (1i64 << 30)
        {
            return Err(FileRejection::Failed);
        }
        Ok(Self {
            picker: values[0] as usize,
            read_records: values[1] as usize,
            handles: values[2] as usize,
            jobs: values[3] as usize,
            clients: values[4] as usize,
            active_reads: values[5] as usize,
            metadata_bytes: values[6] as usize,
            declared_bytes: values[7] as u64,
        })
    }
}

pub(super) fn pick<H: Host>(
    client: &Arc<Client<H>>,
    config: FileConfig,
) -> Reply<Option<Vec<SelectedFile>>> {
    let packet = match protocol::encode(&config) {
        Ok(packet) => packet,
        Err(error) => return Box::pin(std::future::ready(Err(error))),
    };
    let client = client.clone();
    Box::pin(async move {
        let host = &client.host;
        let receipt = client.submit(FileRejection::Failed, H::cancel_pick, |id| {
            protocol::status(host.begin_pick(id, &packet)?)
        })?;
        drop(packet);
        loop {
            let code = host.poll_pick(receipt.id)?;
            protocol::status(code)?;
            match code {
                0 => poll_delay().await,
                1 => return Ok(None),
                _ => break,
            }
        }
        // Validate the entire packet before committing any handles.
        let metadata = protocol::decode(&host.metadata(receipt.id)?)?;
        if !host.adopt(receipt.id)? {
            return Err(FileRejection::Unavailable);
        }
        receipt.consumed();
        Ok(Some(
            metadata
                .into_iter()
                .map(|file| SelectedFile {
                    name: file.name,
                    media_type: file.media_type,
                    size: file.size,
                    reader: Arc::new(Reader {
                        client: client.clone(),
                        file: file.id,
                    }),
                })
                .collect(),
        ))
    })
}

struct Reader<H: Host> {
    client: Arc<Client<H>>,
    file: i64,
}

impl<H: Host> Drop for Reader<H> {
    fn drop(&mut self) {
        self.client.host.release(self.file);
    }
}

impl<H: Host> FileReader for Reader<H> {
    fn read(&self, offset: u64, length: u32) -> Reply<Vec<u8>> {
        if length > glory_render::MAX_FILE_CHUNK_BYTES
            || offset
                .checked_add(u64::from(length))
                .is_none_or(|end| end > glory_render::MAX_FILE_BYTES)
        {
            return Box::pin(std::future::ready(Err(FileRejection::Bytes)));
        }
        let client = self.client.clone();
        let file = self.file;
        Box::pin(async move {
            let host = &client.host;
            let receipt = client.submit(FileRejection::Failed, H::cancel_read, |id| {
                protocol::status(host.begin_read(id, file, offset as i64, i64::from(length))?)
            })?;
            loop {
                let code = host.poll_read(receipt.id)?;
                protocol::status(code)?;
                match code {
                    0 => poll_delay().await,
                    2 => break,
                    _ => return Err(FileRejection::Failed),
                }
            }
            let bytes = host.take_read(receipt.id, length as usize)?;
            receipt.consumed();
            if bytes.len() != length as usize {
                return Err(FileRejection::Bytes);
            }
            Ok(bytes)
        })
    }
}
