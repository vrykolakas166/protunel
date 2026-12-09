use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use smoltcp::phy::{self, Device, DeviceCapabilities, Medium};
use smoltcp::time::Instant as SmolInstant;
use tokio::sync::mpsc;

/// Maximum staged inbound packets inside the device queue before tail-dropping.
const MAX_STAGED_RX_PACKETS: usize = 4096;

#[derive(Default)]
pub(crate) struct DeviceCounters {
    pub(crate) packets_in: AtomicU64,
    pub(crate) packets_out: AtomicU64,
    pub(crate) bytes_in: AtomicU64,
    pub(crate) bytes_out: AtomicU64,
    pub(crate) outbound_drops: AtomicU64,
}

pub(crate) struct ChannelDevice {
    mtu: usize,
    rx_queue: VecDeque<Vec<u8>>,
    pub(crate) outbound: mpsc::Sender<Vec<u8>>,
    counters: Arc<DeviceCounters>,
}

impl ChannelDevice {
    pub(crate) fn new(
        mtu: usize,
        outbound: mpsc::Sender<Vec<u8>>,
        counters: Arc<DeviceCounters>,
    ) -> Self {
        Self {
            mtu,
            rx_queue: VecDeque::with_capacity(64),
            outbound,
            counters,
        }
    }

    pub(crate) fn mtu(&self) -> usize {
        self.mtu
    }

    pub(crate) fn push_inbound(&mut self, pkt: Vec<u8>) {
        if pkt.is_empty() {
            return;
        }
        if self.rx_queue.len() >= MAX_STAGED_RX_PACKETS {
            return;
        }
        self.counters.packets_in.fetch_add(1, Ordering::Relaxed);
        self.counters
            .bytes_in
            .fetch_add(pkt.len() as u64, Ordering::Relaxed);
        self.rx_queue.push_back(pkt);
    }
}

pub(crate) struct RxToken(Vec<u8>);

impl phy::RxToken for RxToken {
    fn consume<R, F>(self, f: F) -> R
    where
        F: FnOnce(&[u8]) -> R,
    {
        f(&self.0)
    }
}

pub(crate) struct TxToken<'a> {
    outbound: &'a mpsc::Sender<Vec<u8>>,
    counters: &'a DeviceCounters,
}

impl phy::TxToken for TxToken<'_> {
    fn consume<R, F>(self, len: usize, f: F) -> R
    where
        F: FnOnce(&mut [u8]) -> R,
    {
        let mut buf = vec![0u8; len];
        let result = f(&mut buf);
        match self.outbound.try_send(buf) {
            Ok(()) => {
                self.counters.packets_out.fetch_add(1, Ordering::Relaxed);
                self.counters
                    .bytes_out
                    .fetch_add(len as u64, Ordering::Relaxed);
            }
            Err(mpsc::error::TrySendError::Full(_))
            | Err(mpsc::error::TrySendError::Closed(_)) => {
                self.counters.outbound_drops.fetch_add(1, Ordering::Relaxed);
            }
        }
        result
    }
}

impl Device for ChannelDevice {
    type RxToken<'a>
        = RxToken
    where
        Self: 'a;
    type TxToken<'a>
        = TxToken<'a>
    where
        Self: 'a;

    fn receive(&mut self, _timestamp: SmolInstant) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
        let pkt = self.rx_queue.pop_front()?;
        Some((
            RxToken(pkt),
            TxToken {
                outbound: &self.outbound,
                counters: &self.counters,
            },
        ))
    }

    fn transmit(&mut self, _timestamp: SmolInstant) -> Option<Self::TxToken<'_>> {
        Some(TxToken {
            outbound: &self.outbound,
            counters: &self.counters,
        })
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ip;
        caps.max_transmission_unit = self.mtu;
        caps
    }
}
