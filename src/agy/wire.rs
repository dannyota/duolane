use anyhow::{Result, anyhow, bail};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const LIMIT: usize = 1024 * 1024;

pub(super) struct Reader<R> {
    reader: R,
    pending: Vec<u8>,
    buffer: [u8; 8192],
    start: usize,
    end: usize,
}

impl<R: AsyncRead + Unpin> Reader<R> {
    pub(super) fn new(reader: R) -> Self {
        Self {
            reader,
            pending: Vec::new(),
            buffer: [0; 8192],
            start: 0,
            end: 0,
        }
    }

    pub(super) async fn drain(&mut self) {
        let mut buffer = [0; 8192];
        loop {
            match self.reader.read(&mut buffer).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
    }

    pub(super) async fn next(&mut self) -> Result<Option<Value>> {
        loop {
            if self.start == self.end {
                self.end = self
                    .reader
                    .read(&mut self.buffer)
                    .await
                    .map_err(|_| anyhow!("frame read failed"))?;
                self.start = 0;
                if self.end == 0 {
                    if self.pending.is_empty() {
                        return Ok(None);
                    }
                    bail!("incomplete frame");
                }
            }
            let bytes = &self.buffer[self.start..self.end];
            let newline = bytes.iter().position(|b| *b == b'\n');
            let len = newline.unwrap_or(bytes.len());
            if self.pending.len() + len > LIMIT {
                bail!("frame exceeds limit");
            }
            self.pending.extend_from_slice(&bytes[..len]);
            self.start += len + usize::from(newline.is_some());
            if newline.is_some() {
                let result = serde_json::from_slice(&self.pending)
                    .map_err(|_| anyhow!("invalid JSON frame"));
                self.pending.clear();
                return result.map(Some);
            }
        }
    }
}

struct LimitedBuffer(Vec<u8>);

impl std::io::Write for LimitedBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > LIMIT - self.0.len() {
            return Err(std::io::Error::other("frame exceeds limit"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(super) fn bound_reply(value: &mut Value, envelope: impl Fn(&Value) -> Value) -> Result<()> {
    if serde_json::to_vec(&envelope(value))?.len() <= LIMIT {
        return Ok(());
    }
    let Some(events) = value.get_mut("events").and_then(Value::as_array_mut) else {
        bail!("Response exceeds limit");
    };
    let retained = std::mem::take(events);
    value["truncated"] = Value::Bool(true);
    let mut low = 0;
    let mut high = retained.len();
    while low < high {
        let mid = (low + high) / 2;
        value["events"] = Value::Array(retained[mid..].to_vec());
        if serde_json::to_vec(&envelope(value))?.len() <= LIMIT {
            high = mid;
        } else {
            low = mid + 1;
        }
    }
    value["events"] = Value::Array(retained[low..].to_vec());
    if serde_json::to_vec(&envelope(value))?.len() > LIMIT {
        bail!("Response exceeds limit");
    }
    Ok(())
}

pub(super) async fn write(writer: &mut (impl AsyncWrite + Unpin), value: &Value) -> Result<()> {
    let mut buffer = LimitedBuffer(Vec::with_capacity(LIMIT));
    serde_json::to_writer(&mut buffer, value)
        .map_err(|_| anyhow!("frame serialization failed or exceeds limit"))?;
    let mut bytes = buffer.0;
    bytes.push(b'\n');
    writer
        .write_all(&bytes)
        .await
        .map_err(|_| anyhow!("frame write failed"))?;
    writer
        .flush()
        .await
        .map_err(|_| anyhow!("frame write failed"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::AsyncWriteExt;

    #[test]
    fn bounds_escaped_status_at_each_envelope() {
        let text = "\\\"".repeat(32768);
        let mut value = json!({"prompt":text,"result":text,"events":(0..180).map(|n| json!({"n":n,"text":"\\\"".repeat(2048)})).collect::<Vec<_>>(),"next_cursor":180,"truncated":false});
        bound_reply(&mut value, |v| json!({"result":v})).unwrap();
        bound_reply(&mut value, |v| json!({"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":v.to_string()}]}})).unwrap();
        let envelope = json!({"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":value.to_string()}]}});
        assert!(serde_json::to_vec(&envelope).unwrap().len() <= LIMIT);
        assert_eq!(value["truncated"], true);
        assert!(
            value["events"].as_array().unwrap()[0]["n"]
                .as_u64()
                .unwrap()
                > 0
        );
        assert_eq!(value["next_cursor"], 180);
        assert_eq!(value["prompt"], text);
        assert_eq!(value["result"], text);
        let mut oversized = json!({"prompt":"x".repeat(LIMIT),"events":[]});
        assert_eq!(
            bound_reply(&mut oversized, |v| json!({"result":v}))
                .unwrap_err()
                .to_string(),
            "Response exceeds limit"
        );
    }

    #[tokio::test]
    async fn frames_survive_cancellation_and_require_newline() {
        let (mut tx, rx) = tokio::io::duplex(128);
        let mut reader = Reader::new(rx);
        tx.write_all(b"{\"x\":").await.unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), reader.next())
                .await
                .is_err()
        );
        tx.write_all(b"1}\n").await.unwrap();
        assert_eq!(reader.next().await.unwrap(), Some(json!({"x":1})));
        tx.write_all(b"{}").await.unwrap();
        drop(tx);
        assert!(reader.next().await.is_err());
    }

    #[tokio::test]
    async fn round_trip_and_oversize() {
        let (mut tx, rx) = tokio::io::duplex(1024);
        let mut reader = Reader::new(rx);
        write(&mut tx, &json!({"ok":true})).await.unwrap();
        assert_eq!(reader.next().await.unwrap(), Some(json!({"ok":true})));
        drop(tx);
        assert_eq!(reader.next().await.unwrap(), None);
        let mut reader = Reader::new(std::io::Cursor::new(vec![b'x'; 1024 * 1024 + 1]));
        assert!(reader.next().await.is_err());
    }
}
