//! Protocol-v1 clipboard jobs. JNI and UIKit only provide the native calls.
use super::*;
use crate::mobile::{Client, poll_delay};

pub(super) trait Host: Send + Sync + 'static {
    fn begin(&self, id: i64, data: Option<&[u8]>, limit: i64) -> Result<i64, ClipboardError>;
    fn poll(&self, id: i64) -> Result<i64, ClipboardError>;
    fn take(&self, id: i64, limit: usize) -> Result<Vec<u8>, ClipboardError>;
    fn cancel(&self, id: i64);
}

fn status(value: i64) -> Result<i64, ClipboardError> {
    match value {
        0..=2 => Ok(value),
        -1 => Err(ClipboardError::Unavailable),
        -2 => Err(ClipboardError::Denied),
        -4 => Err(ClipboardError::Busy),
        -5 => Err(ClipboardError::TooLong),
        -6 => Err(ClipboardError::InvalidLimits),
        _ => Err(ClipboardError::Failed),
    }
}

async fn run<H: Host>(
    client: Arc<Client<H>>,
    text: Option<String>,
    limit: usize,
) -> Result<Option<String>, ClipboardError> {
    let host = &client.host;
    let receipt = client.submit(ClipboardError::Failed, H::cancel, |id| {
        status(host.begin(id, text.as_deref().map(str::as_bytes), limit as i64)?)?;
        Ok(())
    })?;
    // The platform has copied the write payload. Never retain it while waiting.
    drop(text);
    loop {
        match status(host.poll(receipt.id)?)? {
            0 => poll_delay().await,
            1 => {
                receipt.consumed();
                return Ok(None);
            }
            _ => {
                let bytes = host.take(receipt.id, limit)?;
                receipt.consumed();
                if bytes.len() > limit {
                    return Err(ClipboardError::TooLong);
                }
                let text = String::from_utf8(bytes).map_err(|_| ClipboardError::Failed)?;
                let canonical = glory_render::normalize_text(&text, true);
                if canonical.len() > limit {
                    return Err(ClipboardError::TooLong);
                }
                return Ok(Some(canonical.into_owned()));
            }
        }
    }
}

pub(super) fn write<H: Host>(client: &Arc<Client<H>>, text: String) -> Reply<()> {
    let limit = glory_render::MAX_CLIPBOARD_BYTES;
    if text.len() > limit {
        return Box::pin(std::future::ready(Err(ClipboardError::TooLong)));
    }
    let job = run(client.clone(), Some(text), limit);
    Box::pin(async move {
        match job.await? {
            None => Ok(()),
            Some(_) => Err(ClipboardError::Failed),
        }
    })
}

pub(super) fn read<H: Host>(client: &Arc<Client<H>>, limit: usize) -> Reply<String> {
    if limit == 0 || limit > glory_render::MAX_CLIPBOARD_BYTES {
        return Box::pin(std::future::ready(Err(ClipboardError::InvalidLimits)));
    }
    let job = run(client.clone(), None, limit);
    Box::pin(async move { job.await?.ok_or(ClipboardError::Failed) })
}

#[test]
fn clipboard_status_codes_are_distinct_from_file_errors() {
    for (code, expected) in [
        (-1, ClipboardError::Unavailable),
        (-2, ClipboardError::Denied),
        (-3, ClipboardError::Failed),
        (-4, ClipboardError::Busy),
        (-5, ClipboardError::TooLong),
        (-6, ClipboardError::InvalidLimits),
        (3, ClipboardError::Failed),
    ] {
        assert_eq!(status(code), Err(expected));
    }
}
