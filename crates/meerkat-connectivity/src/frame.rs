//! Full peer control-frame buffers acquire their shared allowance before allocating.
use crate::budget::{Accounted, ConnectionBudget};
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt};
pub async fn read(
    reader: &mut (impl AsyncRead + Unpin),
    budget: &ConnectionBudget,
) -> io::Result<Accounted<Vec<u8>>> {
    let n = reader.read_u32().await?;
    let permit = budget
        .acquire_decode_peak(n)
        .await
        .map_err(io::Error::other)?;
    let mut bytes = vec![0; n as usize];
    reader.read_exact(&mut bytes).await?;
    Ok(Accounted::new(bytes, permit))
}

pub async fn read_exchange(
    reader: &mut (impl AsyncRead + Unpin),
    budget: &ConnectionBudget,
    reply_limit: u32,
) -> io::Result<Accounted<Vec<u8>>> {
    let n = reader.read_u32().await?;
    let permit = budget
        .acquire_exchange(n, reply_limit)
        .await
        .map_err(io::Error::other)?;
    let mut bytes = vec![0; n as usize];
    reader.read_exact(&mut bytes).await?;
    Ok(Accounted::new(bytes, permit))
}
