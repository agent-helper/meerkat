//! Pre-allocation accounting for wire-v1 memory and stream budgets.
//!
//! Acquire a permit **before** allocating/queuing its corresponding payload and
//! retain it until that memory or stream is released. A complete control frame
//! (up to 128 MiB) consumes the process-wide 256 MiB domain independently of its
//! send-queue chunks (at most 8 MiB). Bulk chunks are at most 64 KiB. This module
//! does not allocate payload buffers, issue business grants or own connection
//! cancellation: dropping an acquisition future cancels its reservation, and
//! dropping an owned permit releases it even after its connection owner drops.
use meerkat_protocol::connectivity::{
    self, BULK_CHUNK_BYTES, BULK_RECEIVE_BYTES, CONTROL_RESERVED_BYTES, FrameError,
    GLOBAL_CONTROL_BYTES, PeerCapabilities, SEND_QUEUE_BYTES,
};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};

const BULK_SEND_BYTES: u32 = SEND_QUEUE_BYTES - CONTROL_RESERVED_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendClass {
    Control,
    Bulk,
}
#[derive(Debug, thiserror::Error)]
pub enum BudgetError {
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error("invalid {budget} request size {bytes}")]
    InvalidSize { budget: &'static str, bytes: u32 },
    #[error("bulk streams were not negotiated")]
    BulkDisabled,
    #[error("budget is closed")]
    Closed,
}
pub type Result<T> = std::result::Result<T, BudgetError>;

/// One complete-control-frame accounting domain shared by every connection in
/// the process. Cloning this handle preserves the same domain; it never creates
/// another 256 MiB allowance. Tests may construct isolated domains internally.
#[derive(Clone, Debug)]
pub struct GlobalControlBudget {
    frames: Arc<Semaphore>,
}
impl GlobalControlBudget {
    #[cfg(any(test, feature = "test-support"))]
    pub fn isolated_for_test() -> Self {
        Self {
            frames: Arc::new(Semaphore::new(GLOBAL_CONTROL_BYTES as usize)),
        }
    }

    pub fn shared() -> Self {
        static FRAMES: OnceLock<Arc<Semaphore>> = OnceLock::new();
        Self {
            frames: FRAMES
                .get_or_init(|| Arc::new(Semaphore::new(GLOBAL_CONTROL_BYTES as usize)))
                .clone(),
        }
    }
    /// Validates negotiated and hard frame limits before waiting or allocating.
    pub async fn acquire_frame(&self, bytes: u32, negotiated_max: u32) -> Result<MemoryPermit> {
        if negotiated_max == 0 || negotiated_max > connectivity::MAX_FRAME_BYTES {
            return Err(FrameError::InvalidCapabilities.into());
        }
        connectivity::validate_frame_length(bytes, negotiated_max)?;
        let permit = self
            .frames
            .clone()
            .acquire_many_owned(bytes)
            .await
            .map_err(|_| BudgetError::Closed)?;
        Ok(MemoryPermit {
            permit,
            _snapshot_quota: None,
        })
    }
    /// Includes reservations granted to futures that have not yet been polled.
    pub fn reserved_bytes(&self) -> u32 {
        GLOBAL_CONTROL_BYTES - self.frames.available_permits() as u32
    }
}
impl Default for GlobalControlBudget {
    fn default() -> Self {
        Self::shared()
    }
}

/// Cloneable owner of one connection's accounting, with an explicitly injected
/// global frame domain and validated negotiated capabilities.
#[derive(Clone, Debug)]
pub struct ConnectionBudget {
    global: GlobalControlBudget,
    caps: PeerCapabilities,
    send: Arc<SendPool>,
    receive: Arc<Semaphore>,
    snapshots: Arc<Semaphore>,
    streams: Arc<Semaphore>,
}
/// Owned memory reservation. Callers keep it with the buffer it accounts for.
#[derive(Debug)]
pub struct MemoryPermit {
    permit: OwnedSemaphorePermit,
    _snapshot_quota: Option<OwnedSemaphorePermit>,
}
impl MemoryPermit {
    /// Returns excess capacity to the pool; never waits for an additional permit.
    pub fn shrink_to(&mut self, bytes: u32) {
        let excess = self.bytes().saturating_sub(bytes);
        if excess != 0 {
            drop(self.permit.split(excess as usize));
        }
    }

    /// Split a small control envelope from an existing atomic exchange reservation.
    /// Snapshot leases have a separate quota and cannot take this path.
    pub fn split_control(&mut self, bytes: u32) -> Option<Self> {
        if self._snapshot_quota.is_some() {
            return None;
        }
        Some(Self {
            permit: self.permit.split(bytes as usize)?,
            _snapshot_quota: None,
        })
    }
    pub fn bytes(&self) -> u32 {
        self.permit.num_permits() as u32
    }
}
#[derive(Debug)]
pub struct BulkStreamPermit {
    _permit: OwnedSemaphorePermit,
}
/// Owned send-queue reservation; a control reservation may borrow unused bulk
/// capacity, but bulk can never consume the final control-reserved MiB.
#[derive(Debug)]
pub struct SendPermit {
    pool: Arc<SendPool>,
    class: SendClass,
    bytes: u32,
}
impl SendPermit {
    pub fn bytes(&self) -> u32 {
        self.bytes
    }
    pub fn class(&self) -> SendClass {
        self.class
    }
}
impl Drop for SendPermit {
    fn drop(&mut self) {
        let mut state = self.pool.state.lock().unwrap_or_else(|e| e.into_inner());
        state.release(self.class, self.bytes);
        state.schedule();
    }
}

/// Instantaneous reserved quantities, including granted-but-unconsumed permits.
/// Fields may be observed at slightly different instants under concurrent use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BudgetSnapshot {
    pub global_control_bytes: u32,
    pub send_control_bytes: u32,
    pub send_bulk_bytes: u32,
    pub bulk_receive_bytes: u32,
    pub bulk_streams: u32,
    pub waiting_sends: usize,
}
/// A buffer and its reservation travel together through dispatch and completion.
#[derive(Debug)]
pub struct Accounted<T> {
    pub value: T,
    pub permit: MemoryPermit,
}
impl<T> Accounted<T> {
    pub fn new(value: T, permit: MemoryPermit) -> Self {
        Self { value, permit }
    }
}
impl ConnectionBudget {
    pub fn new(global: GlobalControlBudget, caps: PeerCapabilities) -> Result<Self> {
        connectivity::negotiate(caps, caps)?;
        Ok(Self {
            global,
            caps,
            send: Arc::new(SendPool::default()),
            receive: Arc::new(Semaphore::new(BULK_RECEIVE_BYTES as usize)),
            snapshots: Arc::new(Semaphore::new((BULK_RECEIVE_BYTES - 1024 * 1024) as usize)),
            streams: Arc::new(Semaphore::new(caps.max_bulk_streams as usize)),
        })
    }
    pub fn snapshot(&self) -> BudgetSnapshot {
        let state = self.send.state.lock().unwrap_or_else(|e| e.into_inner());
        BudgetSnapshot {
            global_control_bytes: self.global.reserved_bytes(),
            send_control_bytes: state.control,
            send_bulk_bytes: state.bulk,
            bulk_receive_bytes: BULK_RECEIVE_BYTES - self.receive.available_permits() as u32,
            bulk_streams: self.caps.max_bulk_streams - self.streams.available_permits() as u32,
            waiting_sends: state.waiting.len(),
        }
    }
    /// Reserve raw bytes and prost's decoded byte payload atomically before reading.
    /// This is byte-buffer accounting, not a bound on arbitrary decoded Rust metadata.
    pub async fn acquire_decode_peak(&self, bytes: u32) -> Result<MemoryPermit> {
        connectivity::validate_frame_length(bytes, self.caps.max_frame_bytes)?;
        let permit = self
            .global
            .frames
            .clone()
            .acquire_many_owned(bytes.checked_mul(2).ok_or(BudgetError::InvalidSize {
                budget: "decode",
                bytes,
            })?)
            .await
            .map_err(|_| BudgetError::Closed)?;
        Ok(MemoryPermit {
            permit,
            _snapshot_quota: None,
        })
    }
    /// One atomic exchange lease covers decoding plus a bounded Host reply and its
    /// encoded copy. Reuse this lease; never release/reacquire behind a full-frame waiter.
    pub async fn acquire_exchange(&self, bytes: u32, reply_limit: u32) -> Result<MemoryPermit> {
        connectivity::validate_frame_length(bytes, self.caps.max_frame_bytes)?;
        let peak = (bytes as u64 * 2).max(bytes as u64 + reply_limit as u64 * 2);
        if peak > GLOBAL_CONTROL_BYTES as u64 {
            return Err(BudgetError::InvalidSize {
                budget: "exchange",
                bytes,
            });
        }
        let permit = self
            .global
            .frames
            .clone()
            .acquire_many_owned(peak as u32)
            .await
            .map_err(|_| BudgetError::Closed)?;
        Ok(MemoryPermit {
            permit,
            _snapshot_quota: None,
        })
    }
    pub fn max_frame_bytes(&self) -> u32 {
        self.caps.max_frame_bytes
    }
    /// Nonblocking owner reservation, taken before making an immutable image snapshot.
    pub fn try_snapshot(&self, bytes: u32) -> Result<MemoryPermit> {
        self.require_bulk()?;
        validate_size("snapshot", bytes, BULK_RECEIVE_BYTES)?;
        let quota = self
            .snapshots
            .clone()
            .try_acquire_many_owned(bytes)
            .map_err(|_| BudgetError::Closed)?;
        let permit = self
            .receive
            .clone()
            .try_acquire_many_owned(bytes)
            .map_err(|_| BudgetError::Closed)?;
        Ok(MemoryPermit {
            permit,
            _snapshot_quota: Some(quota),
        })
    }
    /// Encoded bulk envelope + decoded chunk overlap; acquired before either allocation.
    pub async fn acquire_bulk_envelope(&self, bytes: u32) -> Result<MemoryPermit> {
        self.require_bulk()?;
        validate_size("bulk envelope", bytes, BULK_CHUNK_BYTES + 1024)?;
        let permit = self
            .receive
            .clone()
            .acquire_many_owned(bytes * 2)
            .await
            .map_err(|_| BudgetError::Closed)?;
        Ok(MemoryPermit {
            permit,
            _snapshot_quota: None,
        })
    }
    pub fn try_control_frame(&self, bytes: u32) -> Result<MemoryPermit> {
        connectivity::validate_frame_length(bytes, self.caps.max_frame_bytes)?;
        let permit = self
            .global
            .frames
            .clone()
            .try_acquire_many_owned(bytes)
            .map_err(|_| BudgetError::Closed)?;
        Ok(MemoryPermit {
            permit,
            _snapshot_quota: None,
        })
    }
    /// A bounded batch of small outgoing control DTOs; each encoded frame still
    /// observes its own negotiated prefix limit at the writer.
    pub async fn acquire_control_batch(&self, bytes: u32) -> Result<MemoryPermit> {
        validate_size("control batch", bytes, 64 * 1024)?;
        self.global.acquire_frame(bytes, 64 * 1024).await
    }
    pub async fn acquire_control_frame(&self, bytes: u32) -> Result<MemoryPermit> {
        self.global
            .acquire_frame(bytes, self.caps.max_frame_bytes)
            .await
    }
    pub async fn acquire_send(&self, class: SendClass, bytes: u32) -> Result<SendPermit> {
        let limit = match class {
            SendClass::Control => SEND_QUEUE_BYTES,
            SendClass::Bulk => {
                self.require_bulk()?;
                BULK_CHUNK_BYTES
            }
        };
        validate_size("send queue", bytes, limit)?;
        // Allocate only fixed-size waiter metadata, after validating size. A
        // cancelled waiter releases even a grant it has not yet observed.
        let waiter = Arc::new(SendWaiter {
            class,
            bytes,
            ready: Notify::new(),
            granted: AtomicBool::new(false),
        });
        let pending = PendingSend {
            pool: self.send.clone(),
            waiter: waiter.clone(),
            active: true,
        };
        {
            let mut state = self.send.state.lock().unwrap_or_else(|e| e.into_inner());
            state.waiting.push_back(waiter.clone());
            state.schedule();
        }
        loop {
            let notified = waiter.ready.notified();
            if waiter.granted.load(Ordering::Acquire) {
                return Ok(pending.finish());
            }
            notified.await;
        }
    }
    pub async fn acquire_bulk_receive(&self, bytes: u32) -> Result<MemoryPermit> {
        self.require_bulk()?;
        validate_size("bulk receive chunk", bytes, BULK_CHUNK_BYTES)?;
        let permit = self
            .receive
            .clone()
            .acquire_many_owned(bytes)
            .await
            .map_err(|_| BudgetError::Closed)?;
        Ok(MemoryPermit {
            permit,
            _snapshot_quota: None,
        })
    }
    pub async fn acquire_bulk_stream(&self) -> Result<BulkStreamPermit> {
        self.require_bulk()?;
        let permit = self
            .streams
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| BudgetError::Closed)?;
        Ok(BulkStreamPermit { _permit: permit })
    }
    fn require_bulk(&self) -> Result<()> {
        if self.caps.max_bulk_streams == 0 {
            Err(BudgetError::BulkDisabled)
        } else {
            Ok(())
        }
    }
}
fn validate_size(budget: &'static str, bytes: u32, limit: u32) -> Result<()> {
    if bytes == 0 || bytes > limit {
        Err(BudgetError::InvalidSize { budget, bytes })
    } else {
        Ok(())
    }
}

#[derive(Debug, Default)]
struct SendPool {
    state: Mutex<SendState>,
}
#[derive(Debug, Default)]
struct SendState {
    control: u32,
    bulk: u32,
    waiting: VecDeque<Arc<SendWaiter>>,
}
#[derive(Debug)]
struct SendWaiter {
    class: SendClass,
    bytes: u32,
    ready: Notify,
    granted: AtomicBool,
}
impl SendState {
    fn fits(&self, waiter: &SendWaiter) -> bool {
        self.control + self.bulk + waiter.bytes <= SEND_QUEUE_BYTES
            && (waiter.class == SendClass::Control || self.bulk + waiter.bytes <= BULK_SEND_BYTES)
    }
    fn release(&mut self, class: SendClass, bytes: u32) {
        match class {
            SendClass::Control => self.control -= bytes,
            SendClass::Bulk => self.bulk -= bytes,
        }
    }
    fn schedule(&mut self) {
        while let Some(first) = self.waiting.front() {
            let index = if self.fits(first) {
                0
            } else if first.class == SendClass::Bulk && self.bulk + first.bytes > BULK_SEND_BYTES {
                // Only bypass a bulk head blocked by its seven-MiB quota. Its
                // unused reserved control capacity must remain reachable. The
                // first control retains FIFO order against other controls.
                let Some(index) = self
                    .waiting
                    .iter()
                    .position(|w| w.class == SendClass::Control)
                else {
                    break;
                };
                if !self.fits(&self.waiting[index]) {
                    break;
                }
                index
            } else {
                // If bulk is blocked only by total capacity, control already
                // occupies the reserve. Preserve FIFO so neither traffic class
                // can continually steal capacity from an earlier large waiter.
                break;
            };
            let waiter = self.waiting.remove(index).expect("queued send waiter");
            match waiter.class {
                SendClass::Control => self.control += waiter.bytes,
                SendClass::Bulk => self.bulk += waiter.bytes,
            }
            waiter.granted.store(true, Ordering::Release);
            waiter.ready.notify_one();
        }
    }
}
/// Owns a queue entry or an unobserved grant until returned as a SendPermit.
struct PendingSend {
    pool: Arc<SendPool>,
    waiter: Arc<SendWaiter>,
    active: bool,
}
impl PendingSend {
    fn finish(mut self) -> SendPermit {
        self.active = false;
        SendPermit {
            pool: self.pool.clone(),
            class: self.waiter.class,
            bytes: self.waiter.bytes,
        }
    }
}
impl Drop for PendingSend {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let mut state = self.pool.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = state
            .waiting
            .iter()
            .position(|w| Arc::ptr_eq(w, &self.waiter))
        {
            state.waiting.remove(index);
        } else if self.waiter.granted.load(Ordering::Acquire) {
            state.release(self.waiter.class, self.waiter.bytes);
        }
        state.schedule();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use connectivity::{
        BULK_CHUNK_BYTES, BULK_RECEIVE_BYTES, CONTROL_RESERVED_BYTES, GLOBAL_CONTROL_BYTES,
        MAX_FRAME_BYTES, SEND_QUEUE_BYTES,
    };
    use futures_util::poll;

    // Each test owns an isolated accounting domain. Production uses shared().
    fn global() -> GlobalControlBudget {
        GlobalControlBudget {
            frames: Arc::new(Semaphore::new(GLOBAL_CONTROL_BYTES as usize)),
        }
    }
    fn connection(global: GlobalControlBudget, max_bulk_streams: u32) -> ConnectionBudget {
        ConnectionBudget::new(
            global,
            PeerCapabilities {
                max_frame_bytes: MAX_FRAME_BYTES,
                max_bulk_streams,
            },
        )
        .unwrap()
    }
    async fn fill_bulk_send(budget: &ConnectionBudget) -> Vec<SendPermit> {
        let mut permits = Vec::new();
        for _ in 0..(SEND_QUEUE_BYTES - CONTROL_RESERVED_BYTES) / BULK_CHUNK_BYTES {
            permits.push(
                budget
                    .acquire_send(SendClass::Bulk, BULK_CHUNK_BYTES)
                    .await
                    .unwrap(),
            );
        }
        permits
    }

    #[tokio::test]
    async fn independent_shared_handles_observe_the_same_global_reservation() {
        let a = GlobalControlBudget::shared();
        let b = GlobalControlBudget::default();
        let held = a.acquire_frame(64, MAX_FRAME_BYTES).await.unwrap();
        assert!(
            b.reserved_bytes() >= 64,
            "shared factories created separate process limits"
        );
        drop(held);
    }

    #[tokio::test]
    async fn saturated_bulk_waiter_cannot_block_reserved_control_and_fifo_progresses() {
        let budget = connection(global(), 4);
        let mut bulk = fill_bulk_send(&budget).await;
        let mut blocked_bulk = Box::pin(budget.acquire_send(SendClass::Bulk, BULK_CHUNK_BYTES));
        assert!(poll!(blocked_bulk.as_mut()).is_pending());
        let mut reserved =
            Box::pin(budget.acquire_send(SendClass::Control, CONTROL_RESERVED_BYTES));
        let control = match poll!(reserved.as_mut()) {
            std::task::Poll::Ready(Ok(p)) => p,
            other => panic!("reserved control was blocked behind bulk: {other:?}"),
        };
        assert_eq!(budget.snapshot().send_bulk_bytes, 7 * 1024 * 1024);
        assert_eq!(budget.snapshot().send_control_bytes, 1024 * 1024);
        // A full control queue request may use all eight MiB once earlier work
        // drains; later bulk may not repeatedly steal its released capacity.
        let mut all_control = Box::pin(budget.acquire_send(SendClass::Control, SEND_QUEUE_BYTES));
        assert!(poll!(all_control.as_mut()).is_pending());
        let mut later_bulk = Box::pin(budget.acquire_send(SendClass::Bulk, 1));
        assert!(poll!(later_bulk.as_mut()).is_pending());
        drop(bulk.pop());
        let first_bulk = blocked_bulk.await.unwrap();
        assert!(poll!(all_control.as_mut()).is_pending());
        assert!(poll!(later_bulk.as_mut()).is_pending());
        drop(bulk);
        drop(first_bulk);
        drop(control);
        let entire_queue = all_control.await.unwrap();
        assert_eq!(budget.snapshot().send_control_bytes, 8 * 1024 * 1024);
        assert!(poll!(later_bulk.as_mut()).is_pending());
        drop(entire_queue);
        let last = later_bulk.await.unwrap();
        drop(last);
        assert_eq!(budget.snapshot().send_bulk_bytes, 0);
        assert_eq!(budget.snapshot().send_control_bytes, 0);
    }

    #[tokio::test]
    async fn cancelled_send_waiter_refunds_queued_and_granted_unconsumed_reservations() {
        let budget = connection(global(), 4);
        let full = budget
            .acquire_send(SendClass::Control, SEND_QUEUE_BYTES)
            .await
            .unwrap();
        let mut bulk = Box::pin(budget.acquire_send(SendClass::Bulk, BULK_CHUNK_BYTES));
        let mut control = Box::pin(budget.acquire_send(SendClass::Control, 64));
        assert!(poll!(bulk.as_mut()).is_pending());
        assert!(poll!(control.as_mut()).is_pending());
        assert_eq!(budget.snapshot().waiting_sends, 2);
        drop(bulk);
        assert_eq!(budget.snapshot().waiting_sends, 1);
        drop(full); // grants the queued control request, without polling it
        drop(control); // must refund its granted-but-unconsumed 64 bytes
        assert_eq!(budget.snapshot(), BudgetSnapshot::default());
        let permit = budget
            .acquire_send(SendClass::Control, SEND_QUEUE_BYTES)
            .await
            .unwrap();
        drop(permit);
        assert_eq!(budget.snapshot(), BudgetSnapshot::default());
    }

    #[tokio::test]
    async fn complete_control_frame_cap_is_shared_across_connections_and_cancel_safe() {
        let global = global();
        let a = connection(global.clone(), 4);
        let b = connection(global.clone(), 4);
        let c = connection(global, 4);
        let pa = a.acquire_control_frame(MAX_FRAME_BYTES).await.unwrap();
        let pb = b.acquire_control_frame(MAX_FRAME_BYTES).await.unwrap();
        assert_eq!(c.snapshot().global_control_bytes, GLOBAL_CONTROL_BYTES);
        let mut cancelled = Box::pin(c.acquire_control_frame(1));
        assert!(poll!(cancelled.as_mut()).is_pending());
        drop(cancelled);
        assert_eq!(c.snapshot().global_control_bytes, GLOBAL_CONTROL_BYTES);
        let mut waiting = Box::pin(c.acquire_control_frame(MAX_FRAME_BYTES));
        assert!(poll!(waiting.as_mut()).is_pending());
        drop(pa);
        let pc = waiting.await.unwrap();
        assert_eq!(a.snapshot().global_control_bytes, GLOBAL_CONTROL_BYTES);
        drop(pb);
        drop(pc);
        assert_eq!(a.snapshot().global_control_bytes, 0);
    }

    #[tokio::test]
    async fn bulk_receive_and_negotiated_stream_limits_release_and_cancel_cleanly() {
        let budget = connection(global(), 2);
        let mut chunks = Vec::new();
        for _ in 0..BULK_RECEIVE_BYTES / BULK_CHUNK_BYTES {
            chunks.push(budget.acquire_bulk_receive(BULK_CHUNK_BYTES).await.unwrap());
        }
        let mut receive = Box::pin(budget.acquire_bulk_receive(BULK_CHUNK_BYTES));
        assert!(poll!(receive.as_mut()).is_pending());
        drop(receive);
        assert_eq!(budget.snapshot().bulk_receive_bytes, 8 * 1024 * 1024);
        let mut receive = Box::pin(budget.acquire_bulk_receive(BULK_CHUNK_BYTES));
        assert!(poll!(receive.as_mut()).is_pending());
        drop(chunks.pop());
        let received = receive.await.unwrap();
        assert_eq!(budget.snapshot().bulk_receive_bytes, 8 * 1024 * 1024);
        let s1 = budget.acquire_bulk_stream().await.unwrap();
        let s2 = budget.acquire_bulk_stream().await.unwrap();
        let mut s3 = Box::pin(budget.acquire_bulk_stream());
        assert!(poll!(s3.as_mut()).is_pending());
        drop(s1);
        let s3 = s3.await.unwrap();
        assert_eq!(budget.snapshot().bulk_streams, 2);
        drop(s2);
        drop(s3);
        drop(chunks);
        drop(received);
        assert_eq!(budget.snapshot(), BudgetSnapshot::default());
    }

    #[tokio::test]
    async fn invalid_sizes_and_disabled_bulk_fail_before_any_memory_is_reserved() {
        let global = global();
        assert!(global.acquire_frame(1, MAX_FRAME_BYTES + 1).await.is_err());
        let budget = ConnectionBudget::new(
            global.clone(),
            PeerCapabilities {
                max_frame_bytes: 1024 * 1024,
                max_bulk_streams: 4,
            },
        )
        .unwrap();
        for bytes in [0, 1024 * 1024 + 1, MAX_FRAME_BYTES + 1, u32::MAX] {
            assert!(budget.acquire_control_frame(bytes).await.is_err());
        }
        for bytes in [0, SEND_QUEUE_BYTES + 1, u32::MAX] {
            assert!(
                budget
                    .acquire_send(SendClass::Control, bytes)
                    .await
                    .is_err()
            );
        }
        for bytes in [0, BULK_CHUNK_BYTES + 1, u32::MAX] {
            assert!(budget.acquire_send(SendClass::Bulk, bytes).await.is_err());
            assert!(budget.acquire_bulk_receive(bytes).await.is_err());
        }
        assert_eq!(budget.snapshot(), BudgetSnapshot::default());
        let disabled = connection(global.clone(), 0);
        assert!(matches!(
            disabled.acquire_bulk_stream().await,
            Err(BudgetError::BulkDisabled)
        ));
        assert!(matches!(
            disabled.acquire_send(SendClass::Bulk, 1).await,
            Err(BudgetError::BulkDisabled)
        ));
        assert!(matches!(
            disabled.acquire_bulk_receive(1).await,
            Err(BudgetError::BulkDisabled)
        ));
        assert!(
            ConnectionBudget::new(
                global,
                PeerCapabilities {
                    max_frame_bytes: MAX_FRAME_BYTES,
                    max_bulk_streams: 5
                }
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod allocation_tests {
    use super::*;
    #[tokio::test]
    async fn decode_peak_is_atomic_and_buffers_hold_reservations() {
        let budget = ConnectionBudget::new(
            GlobalControlBudget {
                frames: Arc::new(Semaphore::new(GLOBAL_CONTROL_BYTES as usize)),
            },
            PeerCapabilities {
                max_frame_bytes: connectivity::MAX_FRAME_BYTES,
                max_bulk_streams: 4,
            },
        )
        .unwrap();
        let permit = budget.acquire_decode_peak(4096).await.unwrap();
        let bytes = Accounted::new(vec![0u8; 4096], permit);
        assert_eq!(budget.snapshot().global_control_bytes, 8192);
        assert_eq!(bytes.value.len(), 4096);
        drop(bytes);
        assert_eq!(budget.snapshot().global_control_bytes, 0);
        let snapshot = budget.try_snapshot(4096).unwrap();
        let bytes = Accounted::new(vec![0u8; 4096], snapshot);
        assert_eq!(
            budget.snapshot().bulk_receive_bytes,
            bytes.value.capacity() as u32
        );
        drop(bytes);
        assert_eq!(budget.snapshot().bulk_receive_bytes, 0);
    }
}

#[cfg(test)]
mod exchange_tests {
    use super::*;
    use futures_util::poll;
    #[tokio::test]
    async fn actual_max_frame_buffers_reuse_exchange_lease_without_queuing_behind_a_waiter() {
        let global = GlobalControlBudget {
            frames: Arc::new(Semaphore::new(GLOBAL_CONTROL_BYTES as usize)),
        };
        let caps = PeerCapabilities {
            max_frame_bytes: connectivity::MAX_FRAME_BYTES,
            max_bulk_streams: 4,
        };
        let a = ConnectionBudget::new(global.clone(), caps).unwrap();
        let b = ConnectionBudget::new(global, caps).unwrap();
        let n = connectivity::MAX_FRAME_BYTES;
        let r = 16 * 1024 * 1024;
        let mut lease = a.acquire_exchange(n, r).await.unwrap();
        // Real allocating owners: raw frame overlaps its decoded byte payload.
        let raw = vec![7u8; n as usize];
        let decoded = raw.clone();
        assert_eq!(raw.capacity() + decoded.capacity(), lease.bytes() as usize);
        assert_eq!(b.snapshot().global_control_bytes, GLOBAL_CONTROL_BYTES);
        let mut waiting = Box::pin(b.acquire_exchange(n, r));
        assert!(poll!(waiting.as_mut()).is_pending());
        drop(raw);
        let reply = vec![9u8; r as usize];
        let encoded = reply.clone();
        assert!(
            decoded.capacity() + reply.capacity() + encoded.capacity() <= lease.bytes() as usize
        );
        drop((decoded, reply));
        lease.shrink_to(encoded.capacity() as u32);
        // Encoding reused the original reservation despite the older all-capacity
        // waiter. Sequential release/reacquire here would deadlock behind it.
        assert!(poll!(waiting.as_mut()).is_pending());
        drop(encoded);
        drop(lease);
        let full = waiting.await.unwrap();
        drop(full);
        assert_eq!(a.snapshot().global_control_bytes, 0);
    }
    #[tokio::test]
    async fn cancelled_read_releases_an_actual_full_frame_allocation_and_waiters() {
        use tokio::io::AsyncWriteExt;
        let global = GlobalControlBudget {
            frames: Arc::new(Semaphore::new(GLOBAL_CONTROL_BYTES as usize)),
        };
        let budget = ConnectionBudget::new(
            global,
            PeerCapabilities {
                max_frame_bytes: connectivity::MAX_FRAME_BYTES,
                max_bulk_streams: 4,
            },
        )
        .unwrap();
        let (mut writer, mut reader) = tokio::io::duplex(64);
        writer
            .write_u32(connectivity::MAX_FRAME_BYTES)
            .await
            .unwrap();
        let mut reading = Box::pin(crate::frame::read_exchange(
            &mut reader,
            &budget,
            16 * 1024 * 1024,
        ));
        assert!(poll!(reading.as_mut()).is_pending());
        assert_eq!(budget.snapshot().global_control_bytes, GLOBAL_CONTROL_BYTES);
        drop(reading);
        assert_eq!(budget.snapshot().global_control_bytes, 0);
    }
}
