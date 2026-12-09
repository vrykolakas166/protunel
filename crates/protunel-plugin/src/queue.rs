//! Bounded outbound packet queue with non-blocking tail-drop flow control.
//!
//! See Section 3.3 of `docs/vpn-plugin-protocol.md`:
//! - Recommended outbound queue capacity: `512` packets or `2 MiB` (`2,097,152` bytes) of
//!   queued payloads.
//! - When full (either packet count or byte budget would be exceeded), newly arriving
//!   packets are dropped immediately at the queue boundary without blocking.

use std::collections::VecDeque;

/// Spec-recommended default maximum number of packets held in an outbound queue (`512`).
pub const DEFAULT_MAX_PACKETS: usize = 512;

/// Spec-recommended default maximum total payload bytes held in an outbound queue (`2 MiB`).
pub const DEFAULT_MAX_BYTES: usize = 2 * 1024 * 1024;

/// Result of attempting to enqueue a packet into a bounded tail-drop queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushOutcome {
    /// The packet was accepted and appended to the tail of the queue.
    Enqueued,
    /// The queue was full (by packet count or byte budget), or closed, and the
    /// newly arriving packet was tail-dropped immediately.
    Dropped,
}

impl PushOutcome {
    /// Returns `true` when the packet was enqueued.
    pub const fn is_enqueued(self) -> bool {
        matches!(self, Self::Enqueued)
    }

    /// Returns `true` when the packet was tail-dropped.
    pub const fn is_dropped(self) -> bool {
        matches!(self, Self::Dropped)
    }
}

/// Snapshot of current occupancy and cumulative packet/byte counters for a [`PacketQueue`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QueueStats {
    pub queued_packets: usize,
    pub queued_bytes: usize,
    pub enqueued_packets: u64,
    pub enqueued_bytes: u64,
    pub dropped_packets: u64,
    pub dropped_bytes: u64,
}

/// Synchronous bounded FIFO packet queue enforcing both packet-count and byte-budget limits
/// via immediate tail-drop.
#[derive(Debug, Clone)]
pub struct PacketQueue {
    packets: VecDeque<Vec<u8>>,
    max_packets: usize,
    max_bytes: usize,
    queued_bytes: usize,
    enqueued_packets: u64,
    enqueued_bytes: u64,
    dropped_packets: u64,
    dropped_bytes: u64,
}

impl Default for PacketQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl PacketQueue {
    /// Creates a new queue using the spec's recommended defaults
    /// ([`DEFAULT_MAX_PACKETS`] = 512 packets, [`DEFAULT_MAX_BYTES`] = 2 MiB).
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_MAX_PACKETS, DEFAULT_MAX_BYTES)
    }

    /// Creates a new queue bounded by `max_packets` packets and `max_bytes` total payload bytes.
    pub fn with_capacity(max_packets: usize, max_bytes: usize) -> Self {
        Self {
            packets: VecDeque::new(),
            max_packets,
            max_bytes,
            queued_bytes: 0,
            enqueued_packets: 0,
            enqueued_bytes: 0,
            dropped_packets: 0,
            dropped_bytes: 0,
        }
    }

    /// Attempts to enqueue `packet` at the tail of the queue without blocking.
    ///
    /// If adding `packet` would exceed `max_packets` or `max_bytes`, `packet` is dropped
    /// immediately (preserving all previously queued packets), `dropped_packets` and
    /// `dropped_bytes` are incremented, and [`PushOutcome::Dropped`] is returned.
    pub fn push(&mut self, packet: Vec<u8>) -> PushOutcome {
        let pkt_len = packet.len();
        if self.packets.len() >= self.max_packets
            || pkt_len > self.max_bytes.saturating_sub(self.queued_bytes)
        {
            self.dropped_packets += 1;
            self.dropped_bytes += pkt_len as u64;
            return PushOutcome::Dropped;
        }

        self.queued_bytes += pkt_len;
        self.enqueued_packets += 1;
        self.enqueued_bytes += pkt_len as u64;
        self.packets.push_back(packet);
        PushOutcome::Enqueued
    }

    /// Removes and returns the oldest queued packet from the head of the queue.
    pub fn pop(&mut self) -> Option<Vec<u8>> {
        let pkt = self.packets.pop_front()?;
        self.queued_bytes -= pkt.len();
        Some(pkt)
    }

    /// Borrows the oldest queued packet without removing it.
    pub fn peek(&self) -> Option<&[u8]> {
        self.packets.front().map(Vec::as_slice)
    }

    /// Drops all currently buffered packets without altering cumulative drop/enqueue counters.
    pub fn clear(&mut self) {
        self.packets.clear();
        self.queued_bytes = 0;
    }

    /// Returns the number of packets currently buffered.
    pub fn len(&self) -> usize {
        self.packets.len()
    }

    /// Returns `true` if no packets are currently buffered.
    pub fn is_empty(&self) -> bool {
        self.packets.is_empty()
    }

    /// Returns the total payload byte length of all currently buffered packets.
    pub const fn queued_bytes(&self) -> usize {
        self.queued_bytes
    }

    /// Returns the configured packet-count capacity.
    pub const fn max_packets(&self) -> usize {
        self.max_packets
    }

    /// Returns the configured total payload byte capacity.
    pub const fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// Returns the cumulative number of packets dropped due to tail-drop.
    pub const fn dropped_packets(&self) -> u64 {
        self.dropped_packets
    }

    /// Returns the cumulative byte count of packets dropped due to tail-drop.
    pub const fn dropped_bytes(&self) -> u64 {
        self.dropped_bytes
    }

    /// Returns a snapshot of current queue occupancy and cumulative counters.
    pub fn stats(&self) -> QueueStats {
        QueueStats {
            queued_packets: self.packets.len(),
            queued_bytes: self.queued_bytes,
            enqueued_packets: self.enqueued_packets,
            enqueued_bytes: self.enqueued_bytes,
            dropped_packets: self.dropped_packets,
            dropped_bytes: self.dropped_bytes,
        }
    }
}

#[cfg(feature = "tokio")]
mod async_queue {
    use std::pin::pin;
    use std::sync::{Arc, Mutex};

    use tokio::sync::Notify;

    use super::{PacketQueue, PushOutcome, QueueStats, DEFAULT_MAX_BYTES, DEFAULT_MAX_PACKETS};

    #[derive(Debug)]
    struct Inner {
        queue: PacketQueue,
        sender_count: usize,
        closed: bool,
    }

    #[derive(Debug)]
    struct Shared {
        inner: Mutex<Inner>,
        notify: Notify,
    }

    /// Cloneable non-blocking producer half of an async tail-drop packet channel.
    #[derive(Debug)]
    pub struct PacketSender {
        shared: Arc<Shared>,
    }

    impl Clone for PacketSender {
        fn clone(&self) -> Self {
            {
                let mut inner = self.shared.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.sender_count += 1;
            }
            Self {
                shared: Arc::clone(&self.shared),
            }
        }
    }

    impl Drop for PacketSender {
        fn drop(&mut self) {
            let wake_all = {
                let mut inner = self.shared.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.sender_count -= 1;
                if inner.sender_count == 0 && !inner.closed {
                    inner.closed = true;
                    true
                } else {
                    false
                }
            };
            if wake_all {
                self.shared.notify.notify_waiters();
            }
        }
    }

    impl PacketSender {
        /// Enqueues `packet` without blocking, tail-dropping immediately when full or closed.
        pub fn send(&self, packet: Vec<u8>) -> PushOutcome {
            let outcome = {
                let mut inner = self.shared.inner.lock().unwrap_or_else(|e| e.into_inner());
                if inner.closed {
                    return PushOutcome::Dropped;
                }
                inner.queue.push(packet)
            };
            if outcome.is_enqueued() {
                self.shared.notify.notify_one();
            }
            outcome
        }

        /// Returns a snapshot of the underlying queue statistics.
        pub fn stats(&self) -> QueueStats {
            self.shared
                .inner
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .queue
                .stats()
        }

        /// Returns `true` if the receiver has closed or dropped.
        pub fn is_closed(&self) -> bool {
            self.shared
                .inner
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .closed
        }
    }

    /// Single-consumer async receiver half of a tail-drop packet channel.
    #[derive(Debug)]
    pub struct PacketReceiver {
        shared: Arc<Shared>,
    }

    impl Drop for PacketReceiver {
        fn drop(&mut self) {
            let mut inner = self.shared.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.closed = true;
            inner.queue.clear();
        }
    }

    impl PacketReceiver {
        /// Waits asynchronously for the next queued packet, returning `None` once the
        /// channel is closed and all previously buffered packets have been drained.
        pub async fn recv(&mut self) -> Option<Vec<u8>> {
            loop {
                let mut notified = pin!(self.shared.notify.notified());
                notified.as_mut().enable();
                {
                    let mut inner = self.shared.inner.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(pkt) = inner.queue.pop() {
                        return Some(pkt);
                    }
                    if inner.closed {
                        return None;
                    }
                }
                notified.await;
            }
        }

        /// Attempts to pop an already-queued packet without waiting.
        pub fn try_recv(&mut self) -> Option<Vec<u8>> {
            self.shared
                .inner
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .queue
                .pop()
        }

        /// Prevents further packets from being enqueued while allowing buffered packets
        /// to be drained via [`PacketReceiver::recv`].
        pub fn close(&mut self) {
            {
                let mut inner = self.shared.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.closed = true;
            }
            self.shared.notify.notify_waiters();
        }

        /// Returns a snapshot of the underlying queue statistics.
        pub fn stats(&self) -> QueueStats {
            self.shared
                .inner
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .queue
                .stats()
        }
    }

    /// Creates an async tail-drop packet channel with the spec's default capacities
    /// ([`DEFAULT_MAX_PACKETS`] = 512 packets, [`DEFAULT_MAX_BYTES`] = 2 MiB).
    pub fn packet_channel() -> (PacketSender, PacketReceiver) {
        packet_channel_with_capacity(DEFAULT_MAX_PACKETS, DEFAULT_MAX_BYTES)
    }

    /// Creates an async tail-drop packet channel bounded by `max_packets` and `max_bytes`.
    pub fn packet_channel_with_capacity(
        max_packets: usize,
        max_bytes: usize,
    ) -> (PacketSender, PacketReceiver) {
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner {
                queue: PacketQueue::with_capacity(max_packets, max_bytes),
                sender_count: 1,
                closed: false,
            }),
            notify: Notify::new(),
        });
        (
            PacketSender {
                shared: Arc::clone(&shared),
            },
            PacketReceiver { shared },
        )
    }
}

#[cfg(feature = "tokio")]
pub use self::async_queue::{
    packet_channel, packet_channel_with_capacity, PacketReceiver, PacketSender,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_constants_match_spec() {
        let q = PacketQueue::new();
        assert_eq!(q.max_packets(), 512);
        assert_eq!(q.max_bytes(), 2 * 1024 * 1024);
        assert!(q.is_empty());
        assert_eq!(q.len(), 0);
        assert_eq!(q.queued_bytes(), 0);
        assert_eq!(q.dropped_packets(), 0);
        assert_eq!(q.dropped_bytes(), 0);
    }

    #[test]
    fn tail_drops_on_packet_count_limit_and_recovers_after_pop() {
        let mut q = PacketQueue::with_capacity(3, 1024);

        assert_eq!(q.push(vec![1; 10]), PushOutcome::Enqueued);
        assert_eq!(q.push(vec![2; 20]), PushOutcome::Enqueued);
        assert_eq!(q.push(vec![3; 30]), PushOutcome::Enqueued);
        assert_eq!(q.len(), 3);
        assert_eq!(q.queued_bytes(), 60);

        // 4th packet must tail-drop even though byte budget (1024) has plenty of room.
        assert_eq!(q.push(vec![4; 40]), PushOutcome::Dropped);
        assert_eq!(q.push(vec![5; 15]), PushOutcome::Dropped);
        assert_eq!(q.dropped_packets(), 2);
        assert_eq!(q.dropped_bytes(), 55);
        assert_eq!(q.len(), 3);
        assert_eq!(q.queued_bytes(), 60);

        // Earlier packets at the head must remain intact in FIFO order.
        assert_eq!(q.peek(), Some(&[1u8; 10][..]));
        assert_eq!(q.pop(), Some(vec![1; 10]));
        assert_eq!(q.len(), 2);
        assert_eq!(q.queued_bytes(), 50);

        // Now one slot is free again; drop counters stay cumulative.
        assert_eq!(q.push(vec![6; 25]), PushOutcome::Enqueued);
        assert_eq!(q.pop(), Some(vec![2; 20]));
        assert_eq!(q.pop(), Some(vec![3; 30]));
        assert_eq!(q.pop(), Some(vec![6; 25]));
        assert_eq!(q.pop(), None);
        assert_eq!(q.queued_bytes(), 0);

        assert_eq!(
            q.stats(),
            QueueStats {
                queued_packets: 0,
                queued_bytes: 0,
                enqueued_packets: 4,
                enqueued_bytes: 85,
                dropped_packets: 2,
                dropped_bytes: 55,
            }
        );
    }

    #[test]
    fn tail_drops_on_byte_budget_limit() {
        let mut q = PacketQueue::with_capacity(512, 100);

        assert_eq!(q.push(vec![0xAA; 60]), PushOutcome::Enqueued);
        // 60 + 41 = 101 > 100 -> tail-dropped.
        assert_eq!(q.push(vec![0xBB; 41]), PushOutcome::Dropped);
        assert_eq!(q.dropped_packets(), 1);
        assert_eq!(q.dropped_bytes(), 41);

        // Exact fit: 60 + 40 == 100 -> accepted.
        assert_eq!(q.push(vec![0xCC; 40]), PushOutcome::Enqueued);
        assert_eq!(q.queued_bytes(), 100);
        assert_eq!(q.len(), 2);

        // Even a 1-byte packet now exceeds 100 bytes.
        assert_eq!(q.push(vec![0xDD; 1]), PushOutcome::Dropped);
        assert_eq!(q.dropped_packets(), 2);
        assert_eq!(q.dropped_bytes(), 42);

        // Single packet larger than total capacity is dropped even when empty.
        q.clear();
        assert_eq!(q.queued_bytes(), 0);
        assert_eq!(q.push(vec![0xEE; 101]), PushOutcome::Dropped);
        assert_eq!(q.dropped_packets(), 3);
        assert_eq!(q.dropped_bytes(), 143);
    }

    #[cfg(feature = "tokio")]
    #[test]
    fn async_packet_channel_tail_drops_and_drains_on_close() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();

        rt.block_on(async {
            let (tx, mut rx) = packet_channel_with_capacity(2, 50);
            assert!(tx.send(vec![1; 30]).is_enqueued());
            assert!(tx.send(vec![2; 25]).is_dropped()); // 30 + 25 > 50
            assert!(tx.send(vec![3; 20]).is_enqueued()); // 30 + 20 == 50
            assert!(tx.send(vec![4; 1]).is_dropped()); // packet count 2 reached

            assert_eq!(tx.stats().dropped_packets, 2);
            assert_eq!(tx.stats().dropped_bytes, 26);

            drop(tx);
            assert_eq!(rx.recv().await, Some(vec![1; 30]));
            assert_eq!(rx.recv().await, Some(vec![3; 20]));
            assert_eq!(rx.recv().await, None);
        });
    }
}
