use std::time::Duration;

use windows::core::Interface;
use windows::Win32::Foundation::S_OK;
use windows::Win32::Graphics::Direct3D11::*;

use super::Error;
use crate::ledger::{record, Kind, Token};

const STAMPS_PER_SLOT: usize = 64;
const SLOTS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PassTime {
    pub label: &'static str,
    pub duration: Duration,
}

struct Slot {
    disjoint: ID3D11Query,
    stamps: Vec<ID3D11Query>,
    labels: Vec<&'static str>,
    pending: bool,
    #[cfg(feature = "tracy")]
    zoned: bool,
}

pub struct Timestamps {
    slots: Vec<Slot>,
    next: usize,
    recording: Option<usize>,
    latest: Option<Duration>,
    latest_passes: Vec<PassTime>,
    #[cfg(feature = "tracy")]
    zones: Option<tracy_client::GpuContext>,
    _token: Token,
}

#[cfg(feature = "tracy")]
fn query_id(slot: usize, stamp: usize, closing: bool) -> u16 {
    ((slot * STAMPS_PER_SLOT + stamp) * 2 + usize::from(closing)) as u16
}

fn query(device: &ID3D11Device, kind: D3D11_QUERY) -> Result<ID3D11Query, Error> {
    let mut created = None;
    unsafe {
        device.CreateQuery(
            &D3D11_QUERY_DESC {
                Query: kind,
                MiscFlags: 0,
            },
            Some(&mut created),
        )?
    };
    created.ok_or(Error::NoAdapter)
}

fn ready<T: Default>(context: &ID3D11DeviceContext1, query: &ID3D11Query) -> Option<T> {
    let mut data = T::default();
    let code = unsafe {
        (Interface::vtable(context).base__.GetData)(
            Interface::as_raw(context),
            Interface::as_raw(query),
            &mut data as *mut T as *mut _,
            std::mem::size_of::<T>() as u32,
            D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32,
        )
    };
    (code == S_OK).then_some(data)
}

fn ticks(start: u64, end: u64, frequency: u64) -> Option<Duration> {
    match (frequency, end.checked_sub(start)) {
        (0, _) | (_, None) => None,
        (frequency, Some(ticks)) => Some(Duration::from_nanos(
            (ticks as u128 * 1_000_000_000 / frequency as u128).min(u64::MAX as u128) as u64,
        )),
    }
}

impl Timestamps {
    pub fn new(device: &ID3D11Device) -> Result<Self, Error> {
        let slots = (0..SLOTS)
            .map(|_| {
                Ok(Slot {
                    disjoint: query(device, D3D11_QUERY_TIMESTAMP_DISJOINT)?,
                    stamps: (0..STAMPS_PER_SLOT)
                        .map(|_| query(device, D3D11_QUERY_TIMESTAMP))
                        .collect::<Result<_, Error>>()?,
                    labels: Vec::with_capacity(STAMPS_PER_SLOT),
                    pending: false,
                    #[cfg(feature = "tracy")]
                    zoned: false,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(Self {
            slots,
            next: 0,
            recording: None,
            latest: None,
            latest_passes: Vec::with_capacity(STAMPS_PER_SLOT),
            #[cfg(feature = "tracy")]
            zones: None,
            _token: record(
                "timestamp_queries",
                Kind::Query,
                (SLOTS * (STAMPS_PER_SLOT + 1) * 8) as u64,
            ),
        })
    }

    pub fn poll(&mut self, context: &ID3D11DeviceContext1) {
        for index in 0..self.slots.len() {
            let slot = &self.slots[index];
            if !slot.pending {
                continue;
            }
            let Some(disjoint) =
                ready::<D3D11_QUERY_DATA_TIMESTAMP_DISJOINT>(context, &slot.disjoint)
            else {
                continue;
            };
            let count = slot.labels.len() + 2;
            let mut stamps = [0u64; STAMPS_PER_SLOT];
            let complete =
                (0..count).all(|stamp| match ready::<u64>(context, &slot.stamps[stamp]) {
                    Some(value) => {
                        stamps[stamp] = value;
                        true
                    }
                    None => false,
                });
            if !complete {
                continue;
            }
            self.slots[index].pending = false;
            #[cfg(feature = "tracy")]
            self.upload_zones(index, &stamps[..count], &disjoint);
            if disjoint.Disjoint.as_bool() {
                continue;
            }
            let frequency = disjoint.Frequency;
            let Some(total) = ticks(stamps[0], stamps[count - 1], frequency) else {
                continue;
            };
            self.latest = Some(total);
            self.latest_passes.clear();
            for (stamp, label) in self.slots[index].labels.iter().enumerate() {
                if let Some(duration) = ticks(stamps[stamp + 1], stamps[stamp + 2], frequency) {
                    self.latest_passes.push(PassTime { label, duration });
                }
            }
        }
    }

    pub fn begin(&mut self, context: &ID3D11DeviceContext1) {
        let index = self.next;
        if self.slots[index].pending {
            self.recording = None;
            return;
        }
        self.next = (self.next + 1) % self.slots.len();
        let slot = &mut self.slots[index];
        slot.labels.clear();
        unsafe {
            context.Begin(&slot.disjoint);
            context.End(&slot.stamps[0]);
        }
        #[cfg(feature = "tracy")]
        {
            slot.zoned = self.zones.is_some() && tracy_client::Client::is_connected();
            if let Some(zones) = &self.zones {
                zones.begin_span(
                    tracy_client::span_location!("gpu.frame"),
                    query_id(index, 0, false),
                );
            }
        }
        self.recording = Some(index);
    }

    pub fn mark(&mut self, context: &ID3D11DeviceContext1, label: &'static str) {
        let Some(index) = self.recording else {
            return;
        };
        let slot = &mut self.slots[index];
        let used = slot.labels.len() + 1;
        if used + 1 >= STAMPS_PER_SLOT {
            return;
        }
        slot.labels.push(label);
        unsafe { context.End(&slot.stamps[used]) };
        #[cfg(feature = "tracy")]
        if let (true, Some(zones)) = (slot.zoned, &self.zones) {
            if used >= 2 {
                zones.end_span(query_id(index, used, true));
            }
            zones.begin_span_alloc(label, "", "", 0, query_id(index, used, false));
        }
    }

    pub fn end(&mut self, context: &ID3D11DeviceContext1) {
        let Some(index) = self.recording.take() else {
            return;
        };
        let slot = &mut self.slots[index];
        let last = slot.labels.len() + 1;
        unsafe {
            context.End(&slot.stamps[last]);
            context.End(&slot.disjoint);
        }
        #[cfg(feature = "tracy")]
        if let (true, Some(zones)) = (slot.zoned, &self.zones) {
            if last >= 2 {
                zones.end_span(query_id(index, last, true));
            }
            zones.end_span(query_id(index, last, false));
        }
        slot.pending = true;
    }

    #[cfg(feature = "tracy")]
    fn upload_zones(
        &mut self,
        index: usize,
        stamps: &[u64],
        disjoint: &D3D11_QUERY_DATA_TIMESTAMP_DISJOINT,
    ) {
        if let (Some(zones), true) = (&self.zones, self.slots[index].zoned) {
            for (stamp, &time) in stamps.iter().enumerate() {
                zones.upload_gpu_timestamp(query_id(index, stamp, false), time as i64);
                if stamp >= 2 {
                    zones.upload_gpu_timestamp(query_id(index, stamp, true), time as i64);
                }
            }
            return;
        }
        if self.zones.is_some() || disjoint.Disjoint.as_bool() || disjoint.Frequency == 0 {
            return;
        }
        let latest = stamps.last().copied().unwrap_or_default();
        self.zones = tracy_client::Client::running().and_then(|client| {
            client
                .new_gpu_context(
                    Some("d3d11"),
                    tracy_client::GpuContextType::Direct3D11,
                    latest as i64,
                    1_000_000_000.0 / disjoint.Frequency as f32,
                )
                .ok()
        });
    }

    pub fn latest(&self) -> Option<Duration> {
        self.latest
    }

    pub fn latest_passes(&self) -> &[PassTime] {
        &self.latest_passes
    }
}
