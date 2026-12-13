use crate::SdkError;
use serde_json::Value;

pub struct JsonlDecoder {
    buffer: Vec<u8>,
    max_bytes: usize,
}
impl JsonlDecoder {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            buffer: Vec::new(),
            max_bytes,
        }
    }
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Value>, SdkError> {
        let mut frames = Vec::new();
        for &byte in bytes {
            if byte == b'\n' {
                if let Some(frame) = self.frame()? {
                    frames.push(frame);
                }
            } else {
                if self.buffer.len() >= self.max_bytes {
                    return Err(SdkError::FrameTooLarge);
                }
                self.buffer.push(byte);
            }
        }
        Ok(frames)
    }
    fn frame(&mut self) -> Result<Option<Value>, SdkError> {
        let bytes = std::mem::take(&mut self.buffer);
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(None);
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| SdkError::Protocol)
    }
    pub fn finish(&mut self) -> Result<Vec<Value>, SdkError> {
        Ok(self.frame()?.into_iter().collect())
    }
}
