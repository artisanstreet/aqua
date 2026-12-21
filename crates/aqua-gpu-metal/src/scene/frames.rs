use std::sync::Arc;
use std::time::Duration;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_metal::{
    MTLBlitCommandEncoder, MTLBlitPassDescriptor, MTLBuffer, MTLClearColor, MTLCommandBuffer,
    MTLCommandBufferStatus, MTLCommandEncoder, MTLComputeCommandEncoder, MTLComputePassDescriptor,
    MTLLoadAction, MTLOrigin, MTLRenderCommandEncoder, MTLRenderPassDescriptor, MTLSize,
    MTLStoreAction,
};

use super::timing::{PassTiming, Probe};
use crate::hal::{Buffer, Device, Error, InFlight, View};
use crate::ledger::Kind;

pub const SLOTS: usize = 2;
const MIN_RING_BYTES: u64 = 1 << 16;
const FRAME_LABEL: &str = "aqua frame";
const READBACK_LABEL: &str = "aqua readback";

#[derive(Default)]
struct Slot {
    ring: Option<Buffer>,
    in_flight: Option<InFlight>,
    probe: Option<Probe>,
}

impl Slot {
    fn collect(&self, times: &mut Times) {
        if let Some(probe) = &self.probe {
            times.passes = probe.collect();
        }
    }
}

struct Times {
    latest: Option<Duration>,
    passes: PassTiming,
}

pub struct Frames {
    device: Arc<Device>,
    slots: [Slot; SLOTS],
    next: usize,
    times: Times,
    readback: Option<Buffer>,
}

impl Frames {
    pub fn new(device: &Arc<Device>, timestamps: bool) -> Self {
        let mut slots: [Slot; SLOTS] = Default::default();
        let opened = match timestamps {
            false => Ok(PassTiming::Off),
            true => slots
                .iter_mut()
                .try_for_each(|slot| {
                    slot.probe = Some(Probe::open(device)?);
                    Ok(())
                })
                .map(|()| PassTiming::Measured {
                    passes: Vec::new(),
                    unmeasured: 0,
                }),
        };
        let passes = opened.unwrap_or_else(|reason: String| {
            slots.iter_mut().for_each(|slot| slot.probe = None);
            PassTiming::Unsupported(reason)
        });
        Self {
            device: Arc::clone(device),
            slots,
            next: 0,
            times: Times {
                latest: None,
                passes,
            },
            readback: None,
        }
    }

    pub fn pass_timing(&self) -> &PassTiming {
        &self.times.passes
    }

    pub fn gpu_time(&self) -> Option<Duration> {
        self.times.latest
    }

    pub fn ring_bytes(&self) -> u64 {
        self.slots
            .iter()
            .filter_map(|slot| slot.ring.as_ref())
            .map(Buffer::capacity)
            .sum()
    }

    pub fn reap_completed(&mut self) {
        for age in 0..SLOTS {
            let slot = &mut self.slots[(self.next + age) % SLOTS];
            let done = slot.in_flight.as_ref().is_some_and(|InFlight(command)| {
                matches!(
                    command.status(),
                    MTLCommandBufferStatus::Completed | MTLCommandBufferStatus::Error
                )
            });
            if done
                && let Some(InFlight(command)) = slot.in_flight.take()
                && command.status() == MTLCommandBufferStatus::Completed
            {
                let seconds = command.GPUEndTime() - command.GPUStartTime();
                if seconds > 0.0 {
                    self.times.latest = Some(Duration::from_secs_f64(seconds));
                }
                slot.collect(&mut self.times);
            }
        }
    }

    pub fn shrink(&mut self) {
        self.reap_completed();
        self.slots.iter_mut().for_each(|slot| slot.ring = None);
        self.readback = None;
    }

    fn settle(device: &Device, slot: &mut Slot, times: &mut Times) -> Result<(), Error> {
        match slot.in_flight.take() {
            None => Ok(()),
            Some(InFlight(command)) => {
                times.latest = device.settle(FRAME_LABEL, &command)?;
                slot.collect(times);
                Ok(())
            }
        }
    }

    pub fn wait_idle(&mut self) {
        self.slots
            .iter_mut()
            .filter_map(|slot| slot.in_flight.take())
            .for_each(|InFlight(command)| command.waitUntilCompleted());
    }

    pub fn track(&mut self, index: usize, command: Retained<ProtocolObject<dyn MTLCommandBuffer>>) {
        self.slots[index].in_flight = Some(InFlight(command));
    }

    pub fn settle_slot(&mut self, index: usize) -> Result<(), Error> {
        Self::settle(&self.device, &mut self.slots[index], &mut self.times)
    }

    pub fn begin(&mut self, ring_bytes: u64) -> Result<Frame<'_>, Error> {
        self.device.check("frame begin")?;
        self.reap_completed();
        let index = self.next;
        self.next = (self.next + 1) % SLOTS;
        let device = &self.device;
        let slot = &mut self.slots[index];
        Self::settle(device, slot, &mut self.times)?;
        if slot
            .ring
            .as_ref()
            .is_none_or(|ring| ring.capacity() < ring_bytes)
        {
            slot.ring = Some(Buffer::shared(
                device,
                ring_bytes.max(MIN_RING_BYTES).next_power_of_two(),
                "frame_ring",
                Kind::DynamicBuffer,
            )?);
        }
        if let Some(probe) = &mut slot.probe {
            probe.restart();
        }
        let command = device.command_buffer(FRAME_LABEL)?;
        Ok(Frame {
            index,
            slot,
            command,
            written: 0,
        })
    }

    pub fn read_texture(&mut self, view: View<'_>, texel_bytes: u64) -> Result<Vec<u8>, Error> {
        self.device.check("surface readback")?;
        let row = view.extent.width as u64 * texel_bytes;
        let bytes = row * view.extent.height as u64;
        if self
            .readback
            .as_ref()
            .is_none_or(|buffer| buffer.capacity() < bytes)
        {
            self.readback = Some(Buffer::shared(
                &self.device,
                bytes.next_power_of_two(),
                "readback_buffer",
                Kind::StagingTexture,
            )?);
        }
        let buffer = self
            .readback
            .as_ref()
            .expect("invariant: the readback buffer was just ensured");
        let command = self.device.command_buffer(READBACK_LABEL)?;
        let blit = command.blitCommandEncoder().ok_or(Error::Unavailable {
            call: "blitCommandEncoder",
        })?;
        unsafe {
            blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toBuffer_destinationOffset_destinationBytesPerRow_destinationBytesPerImage(
                view.raw,
                0,
                0,
                MTLOrigin { x: 0, y: 0, z: 0 },
                MTLSize {
                    width: view.extent.width as usize,
                    height: view.extent.height as usize,
                    depth: 1,
                },
                buffer.raw(),
                0,
                row as usize,
                bytes as usize,
            )
        };
        blit.endEncoding();
        command.commit();
        self.device.settle(READBACK_LABEL, &command)?;
        Ok(buffer.read(bytes as usize))
    }
}

pub struct Frame<'a> {
    index: usize,
    slot: &'a mut Slot,
    command: Retained<ProtocolObject<dyn MTLCommandBuffer>>,
    written: u64,
}

impl Frame<'_> {
    pub fn ring(&self) -> &ProtocolObject<dyn MTLBuffer> {
        self.slot
            .ring
            .as_ref()
            .expect("invariant: a frame always holds its ring")
            .raw()
    }

    pub fn push(&mut self, align: u64, data: &[u8]) -> u64 {
        let offset = self.written.next_multiple_of(align.max(1));
        let ring = self
            .slot
            .ring
            .as_ref()
            .expect("invariant: a frame always holds its ring");
        ring.write_at(offset, data);
        self.written = offset + data.len() as u64;
        offset
    }

    pub fn push_iter<T: bytemuck::Pod>(
        &mut self,
        align: u64,
        count: usize,
        items: impl Iterator<Item = T>,
    ) -> (u64, u32) {
        let offset = self.written.next_multiple_of(align.max(1));
        let stride = std::mem::size_of::<T>();
        let ring = self
            .slot
            .ring
            .as_ref()
            .expect("invariant: a frame always holds its ring");
        let dest = ring.slice_mut(offset, count * stride);
        let mut written = 0usize;
        for item in items {
            let start = written * stride;
            dest[start..start + stride].copy_from_slice(bytemuck::bytes_of(&item));
            written += 1;
        }
        self.written = offset + (written * stride) as u64;
        (offset, written as u32)
    }

    pub fn render_pass(
        &mut self,
        label: &'static str,
        out: View<'_>,
        clear: Option<[f32; 4]>,
    ) -> Result<Retained<ProtocolObject<dyn MTLRenderCommandEncoder>>, Error> {
        let descriptor = MTLRenderPassDescriptor::new();
        let attachment = unsafe { descriptor.colorAttachments().objectAtIndexedSubscript(0) };
        attachment.setTexture(Some(out.raw));
        attachment.setStoreAction(MTLStoreAction::Store);
        match clear {
            Some([red, green, blue, alpha]) => {
                attachment.setLoadAction(MTLLoadAction::Clear);
                attachment.setClearColor(MTLClearColor {
                    red: red as f64,
                    green: green as f64,
                    blue: blue as f64,
                    alpha: alpha as f64,
                });
            }
            None => attachment.setLoadAction(MTLLoadAction::Load),
        }
        if let Some(probe) = &mut self.slot.probe {
            probe.render(label, &descriptor);
        }
        self.command
            .renderCommandEncoderWithDescriptor(&descriptor)
            .ok_or(Error::Unavailable {
                call: "renderCommandEncoderWithDescriptor",
            })
    }

    pub fn overwrite_pass(
        &mut self,
        label: &'static str,
        out: View<'_>,
    ) -> Result<Retained<ProtocolObject<dyn MTLRenderCommandEncoder>>, Error> {
        let descriptor = MTLRenderPassDescriptor::new();
        let attachment = unsafe { descriptor.colorAttachments().objectAtIndexedSubscript(0) };
        attachment.setTexture(Some(out.raw));
        attachment.setStoreAction(MTLStoreAction::Store);
        attachment.setLoadAction(MTLLoadAction::DontCare);
        if let Some(probe) = &mut self.slot.probe {
            probe.render(label, &descriptor);
        }
        self.command
            .renderCommandEncoderWithDescriptor(&descriptor)
            .ok_or(Error::Unavailable {
                call: "renderCommandEncoderWithDescriptor",
            })
    }

    pub fn clear(&mut self, out: View<'_>) -> Result<(), Error> {
        self.render_pass("clear", out, Some([0.0; 4]))?
            .endEncoding();
        Ok(())
    }

    pub fn blit(
        &mut self,
        label: &'static str,
    ) -> Result<Retained<ProtocolObject<dyn MTLBlitCommandEncoder>>, Error> {
        let descriptor = MTLBlitPassDescriptor::blitPassDescriptor();
        if let Some(probe) = &mut self.slot.probe {
            probe.blit(label, &descriptor);
        }
        self.command
            .blitCommandEncoderWithDescriptor(&descriptor)
            .ok_or(Error::Unavailable {
                call: "blitCommandEncoderWithDescriptor",
            })
    }

    pub fn compute(
        &mut self,
        label: &'static str,
    ) -> Result<Retained<ProtocolObject<dyn MTLComputeCommandEncoder>>, Error> {
        let descriptor = MTLComputePassDescriptor::computePassDescriptor();
        if let Some(probe) = &mut self.slot.probe {
            probe.compute(label, &descriptor);
        }
        self.command
            .computeCommandEncoderWithDescriptor(&descriptor)
            .ok_or(Error::Unavailable {
                call: "computeCommandEncoderWithDescriptor",
            })
    }

    pub fn finish(self) -> (usize, Retained<ProtocolObject<dyn MTLCommandBuffer>>) {
        (self.index, self.command)
    }

    pub fn submit(self) {
        self.command.commit();
        self.slot.in_flight = Some(InFlight(self.command));
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        self.wait_idle();
    }
}
