use std::time::Duration;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_foundation::NSRange;
use objc2_metal::{
    MTLBlitPassDescriptor, MTLCommonCounterSetTimestamp, MTLComputePassDescriptor,
    MTLCounterSampleBuffer, MTLCounterSampleBufferDescriptor, MTLCounterSamplingPoint,
    MTLCounterSet, MTLDevice, MTLRenderPassDescriptor, MTLStorageMode,
};

use crate::hal::{describe, Device};

const MAX_PASSES: usize = 64;
const SAMPLES_PER_PASS: usize = 4;
const UNSAMPLED: u64 = u64::MAX;

type SampleBuffer = Retained<ProtocolObject<dyn MTLCounterSampleBuffer>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PassTime {
    pub label: &'static str,
    pub duration: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PassTiming {
    Off,
    Unsupported(String),
    Measured {
        passes: Vec<PassTime>,
        unmeasured: u32,
    },
}

#[derive(Clone, Copy)]
enum Stages {
    Encoder,
    VertexAndFragment,
}

impl Stages {
    fn spans(self) -> usize {
        match self {
            Stages::Encoder => 1,
            Stages::VertexAndFragment => 2,
        }
    }
}

pub struct Probe {
    buffer: SampleBuffer,
    passes: Vec<(&'static str, Stages)>,
    beyond: u32,
}

fn unsupported(device: &Device) -> Option<String> {
    let raw = &device.raw;
    if device.info().families.apple.is_none() {
        return Some(format!(
            "{} is not an Apple GPU, whose timestamps count nanoseconds",
            device.info().name
        ));
    }
    if !raw.supportsCounterSampling(MTLCounterSamplingPoint::AtStageBoundary) {
        return Some(format!(
            "{} does not sample counters at stage boundaries",
            device.info().name
        ));
    }
    None
}

impl Probe {
    pub fn open(device: &Device) -> Result<Self, String> {
        if let Some(reason) = unsupported(device) {
            return Err(reason);
        }
        let sets = device
            .raw
            .counterSets()
            .ok_or_else(|| format!("{} exposes no counter sets", device.info().name))?;
        let timestamps = sets
            .iter()
            .find(|set| &*set.name() == unsafe { MTLCommonCounterSetTimestamp })
            .ok_or_else(|| format!("{} has no timestamp counters", device.info().name))?;
        let descriptor = MTLCounterSampleBufferDescriptor::new();
        descriptor.setCounterSet(Some(&timestamps));
        descriptor.setStorageMode(MTLStorageMode::Shared);
        unsafe { descriptor.setSampleCount(MAX_PASSES * SAMPLES_PER_PASS) };
        let buffer = device
            .raw
            .newCounterSampleBufferWithDescriptor_error(&descriptor)
            .map_err(|error| describe(&error))?;
        Ok(Self {
            buffer,
            passes: Vec::with_capacity(MAX_PASSES),
            beyond: 0,
        })
    }

    pub fn restart(&mut self) {
        self.passes.clear();
        self.beyond = 0;
    }

    fn reserve(&mut self, label: &'static str, stages: Stages) -> Option<usize> {
        if self.passes.len() == MAX_PASSES {
            self.beyond += 1;
            return None;
        }
        self.passes.push((label, stages));
        Some((self.passes.len() - 1) * SAMPLES_PER_PASS)
    }

    pub fn render(&mut self, label: &'static str, descriptor: &MTLRenderPassDescriptor) {
        let Some(first) = self.reserve(label, Stages::VertexAndFragment) else {
            return;
        };
        unsafe {
            let attachment = descriptor
                .sampleBufferAttachments()
                .objectAtIndexedSubscript(0);
            attachment.setSampleBuffer(Some(&self.buffer));
            attachment.setStartOfVertexSampleIndex(first);
            attachment.setEndOfVertexSampleIndex(first + 1);
            attachment.setStartOfFragmentSampleIndex(first + 2);
            attachment.setEndOfFragmentSampleIndex(first + 3);
        }
    }

    pub fn blit(&mut self, label: &'static str, descriptor: &MTLBlitPassDescriptor) {
        let Some(first) = self.reserve(label, Stages::Encoder) else {
            return;
        };
        unsafe {
            let attachment = descriptor
                .sampleBufferAttachments()
                .objectAtIndexedSubscript(0);
            attachment.setSampleBuffer(Some(&self.buffer));
            attachment.setStartOfEncoderSampleIndex(first);
            attachment.setEndOfEncoderSampleIndex(first + 1);
        }
    }

    pub fn compute(&mut self, label: &'static str, descriptor: &MTLComputePassDescriptor) {
        let Some(first) = self.reserve(label, Stages::Encoder) else {
            return;
        };
        unsafe {
            let attachment = descriptor
                .sampleBufferAttachments()
                .objectAtIndexedSubscript(0);
            attachment.setSampleBuffer(Some(&self.buffer));
            attachment.setStartOfEncoderSampleIndex(first);
            attachment.setEndOfEncoderSampleIndex(first + 1);
        }
    }

    pub fn collect(&self) -> PassTiming {
        if self.passes.is_empty() {
            return PassTiming::Measured {
                passes: Vec::new(),
                unmeasured: self.beyond,
            };
        }
        let range = NSRange::new(0, self.passes.len() * SAMPLES_PER_PASS);
        let Some(resolved) = (unsafe { self.buffer.resolveCounterRange(range) }) else {
            return PassTiming::Measured {
                passes: Vec::new(),
                unmeasured: self.passes.len() as u32 + self.beyond,
            };
        };
        let samples: Vec<u64> = resolved
            .to_vec()
            .chunks_exact(8)
            .map(bytemuck::pod_read_unaligned)
            .collect();
        let passes: Vec<PassTime> = self
            .passes
            .iter()
            .zip(samples.chunks_exact(SAMPLES_PER_PASS))
            .filter_map(|((label, stages), samples)| {
                busy(&samples[..stages.spans() * 2]).map(|duration| PassTime { label, duration })
            })
            .collect();
        PassTiming::Measured {
            unmeasured: (self.passes.len() - passes.len()) as u32 + self.beyond,
            passes,
        }
    }
}

fn busy(samples: &[u64]) -> Option<Duration> {
    samples
        .chunks_exact(2)
        .filter(|span| span[0] != 0 && span[0] != UNSAMPLED && span[1] != UNSAMPLED)
        .filter_map(|span| span[1].checked_sub(span[0]))
        .map(Duration::from_nanos)
        .reduce(|left, right| left + right)
}
