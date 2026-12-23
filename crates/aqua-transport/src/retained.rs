use aqua_core::Oklch;
use aqua_graph::{
    CustomPassSpec, Extent, Fingerprint, FramePlan, Hasher128, PaintCommand, PassKind, PlanLimits,
    Repaint, TextInk, ToneCurve,
};

const MAX_COMMANDS: usize = 4096;
const MAX_INSTANCES: usize = 32_768;
const MAX_SHADER_BYTES: usize = 1 << 20;

fn hash_params(params: &[f32]) -> Fingerprint {
    let mut h = Hasher128::default();
    h.write_u64(params.len() as u64);
    for value in params {
        h.write_f32(*value);
    }
    h.finish()
}

fn hash_ink(ink: Option<TextInk>, h: &mut Hasher128) {
    match ink {
        Some(ink) => {
            h.write_u32(1);
            for value in ink.matrix_rows() {
                h.write_f32(value);
            }
        }
        None => h.write_u32(0),
    }
}

fn hash_command(command: &PaintCommand, h: &mut Hasher128, shaders: &mut Vec<Fingerprint>) {
    match command {
        PaintCommand::Quad(q) => {
            h.write_u32(1);
            h.write_rect(q.bounds);
            h.write_f32(q.radius);
            h.write_f32(q.border_width);
            h.write_oklch(q.fill);
            h.write_oklch(q.border_color);
        }
        PaintCommand::GradientQuad(gq) => {
            h.write_u32(2);
            h.write_rect(gq.quad.bounds);
            h.write_f32(gq.quad.radius);
            h.write_f32(gq.quad.border_width);
            h.write_oklch(gq.quad.fill);
            h.write_oklch(gq.quad.border_color);
            h.write_f32(gq.gradient.start[0]);
            h.write_f32(gq.gradient.start[1]);
            h.write_f32(gq.gradient.end[0]);
            h.write_f32(gq.gradient.end[1]);
            for stop in &gq.gradient.stops {
                h.write_f32(stop.offset);
                h.write_oklch(stop.color);
            }
        }
        PaintCommand::Shadow(s) => {
            h.write_u32(3);
            h.write_rect(s.bounds);
            h.write_f32(s.radius);
            h.write_f32(s.offset[0]);
            h.write_f32(s.offset[1]);
            h.write_f32(s.sigma);
            h.write_f32(s.spread);
            h.write_oklch(s.color);
            h.write_u32(s.cast as u32);
        }
        PaintCommand::Glyphs(run) => {
            h.write_u32(4);
            h.write_u32(run.atlas.0);
            h.write_u32(run.coverage as u32);
            hash_ink(run.ink, h);
            h.write_u64(run.glyphs.len() as u64);
            for g in run.glyphs.iter() {
                h.write_rect(g.bounds);
                h.write_rect(g.texels);
                h.write_oklch(g.color);
            }
        }
        PaintCommand::Image(img) => {
            h.write_u32(5);
            h.write_u32(img.source.0);
            h.write_rect(img.bounds);
            h.write_rect(img.texels);
            h.write_f32(img.radius);
        }
        PaintCommand::Slug(run) => {
            h.write_u32(6);
            h.write_u32(run.store.0);
            hash_ink(run.ink, h);
            match run.shimmer {
                Some(s) => {
                    h.write_u32(1);
                    h.write_u64(s.key);
                    h.write_f32(s.target[0]);
                    h.write_f32(s.target[1]);
                    h.write_f32(s.target[2]);
                    h.write_f32(s.origin_x);
                    h.write_f32(s.inv_width);
                    h.write_f32(s.width);
                    h.write_f32(s.phase);
                    h.write_f64(s.delay_secs);
                    h.write_f64(s.duration_secs);
                }
                None => h.write_u32(0),
            }
            h.write_u64(run.glyphs.len() as u64);
            for g in run.glyphs.iter() {
                h.write_f32(g.origin[0]);
                h.write_f32(g.origin[1]);
                h.write_linear(g.linear);
                h.write_u32(g.glyph);
                for b in g.em_bounds {
                    h.write_f32(b);
                }
                h.write_oklch(g.color);
                h.write_opt_rect(g.clip);
                h.write_f32(g.opacity);
            }
        }
        PaintCommand::Linear { linear, leaf } => {
            h.write_u32(7);
            h.write_linear(*linear);
            hash_command(leaf, h, shaders);
        }
        PaintCommand::Transformed {
            transform,
            commands,
        } => {
            h.write_u32(22);
            h.write_linear(aqua_graph::Linear2::of(*transform));
            h.write_f32(transform.tx);
            h.write_f32(transform.ty);
            h.write_usize(commands.len());
            for command in commands {
                hash_command(command, h, shaders);
            }
        }
        PaintCommand::BackdropBlur(blur) => {
            h.write_u32(8);
            h.write_rect(blur.bounds);
            h.write_f32(blur.radius);
            h.write_f32(blur.corner_radius);
            match blur.mask {
                Some(mask) => {
                    h.write_u32(1);
                    h.write_u32(mask.source.0);
                    h.write_rect(mask.bounds);
                    h.write_rect(mask.texels);
                }
                None => h.write_u32(0),
            }
        }
        PaintCommand::PushClip(rect) => {
            h.write_u32(9);
            h.write_rect(*rect);
        }
        PaintCommand::PushRoundedClip { rect, radius } => {
            h.write_u32(10);
            h.write_rect(*rect);
            h.write_f32(*radius);
        }
        PaintCommand::PushCornerClip { rect, radii } => {
            h.write_u32(21);
            h.write_rect(*rect);
            h.write_f32(radii.top_left);
            h.write_f32(radii.top_right);
            h.write_f32(radii.bottom_right);
            h.write_f32(radii.bottom_left);
        }
        PaintCommand::PushMask { bounds, tiles } => {
            h.write_u32(20);
            h.write_rect(*bounds);
            h.write_u64(tiles.len() as u64);
            for tile in tiles {
                h.write_u32(tile.source.0);
                h.write_rect(tile.bounds);
                h.write_rect(tile.texels);
            }
        }
        PaintCommand::PopClip => h.write_u32(11),
        PaintCommand::PushOpacity(opacity) => {
            h.write_u32(12);
            h.write_f32(*opacity);
        }
        PaintCommand::PopOpacity => h.write_u32(13),
        PaintCommand::PushContentBlur { bounds, radius } => {
            h.write_u32(14);
            h.write_rect(*bounds);
            h.write_f32(*radius);
        }
        PaintCommand::PopContentBlur => h.write_u32(15),
        PaintCommand::PushColorMatrix { bounds, matrix } => {
            h.write_u32(16);
            h.write_rect(*bounds);
            for value in matrix.0 {
                h.write_f32(value);
            }
        }
        PaintCommand::PopColorMatrix => h.write_u32(17),
        PaintCommand::PushCustomEffect { bounds, spec } => {
            h.write_u32(18);
            h.write_rect(*bounds);
            h.write_rect(spec.bounds);
            h.write_bytes(spec.name.as_bytes());
            h.write_bytes(spec.entry.as_bytes());
            h.write_bytes(spec.hlsl.as_bytes());
            h.write_bool(spec.isolate_backdrop);
            h.write_usize(spec.reference.map_or(0, |reference| reference.0 as usize));
            match &spec.compiled {
                Some(compiled) => {
                    h.write_u32(1);
                    h.write_bytes(compiled.entry.as_bytes());
                    h.write_usize(compiled.dxbc.as_ptr() as usize);
                    h.write_usize(compiled.spirv.as_ptr() as usize);
                    h.write_usize(compiled.msl.as_ptr() as usize);
                }
                None => h.write_u32(0),
            }
            h.write_u64(spec.params.len() as u64);
            shaders.push(hash_params(&spec.params));
        }
        PaintCommand::PopCustomEffect => h.write_u32(19),
    }
}

pub(crate) struct FingerprintedCommands<'a> {
    commands: &'a [PaintCommand],
    structure_hash: Fingerprint,
    shader_params: Vec<Fingerprint>,
}

pub(crate) fn fingerprint_commands<'a>(
    commands: &'a [PaintCommand],
    parts: &[Repaint],
) -> FingerprintedCommands<'a> {
    let mut h = Hasher128::default();
    let mut shaders = Vec::new();
    match parts.iter().any(|part| part.drawn != part.shown) {
        true => {
            h.write_bool(true);
            h.write_u64(parts.len() as u64);
            for part in parts {
                h.write_rect(part.shown);
                h.write_rect(part.drawn);
            }
        }
        false => h.write_bool(false),
    }
    h.write_u64(commands.len() as u64);
    for command in commands {
        hash_command(command, &mut h, &mut shaders);
    }
    FingerprintedCommands {
        commands,
        structure_hash: h.finish(),
        shader_params: shaders,
    }
}

fn shader_bytes(commands: &[PaintCommand]) -> usize {
    commands
        .iter()
        .map(|command| match command {
            PaintCommand::PushCustomEffect { spec, .. } => {
                spec.name.capacity()
                    + spec.entry.capacity()
                    + spec.hlsl.capacity()
                    + spec.params.capacity() * size_of::<f32>()
            }
            PaintCommand::Linear { leaf, .. } => shader_bytes(std::slice::from_ref(leaf)),
            PaintCommand::Transformed { commands, .. } => shader_bytes(commands),
            _ => 0,
        })
        .sum()
}

fn source_instances(commands: &[PaintCommand]) -> usize {
    commands
        .iter()
        .map(|command| match command {
            PaintCommand::Glyphs(run) => run.glyphs.len(),
            PaintCommand::Slug(run) => run.glyphs.len(),
            PaintCommand::Linear { leaf, .. } => source_instances(std::slice::from_ref(leaf)),
            PaintCommand::Transformed { commands, .. } => source_instances(commands),
            _ => 1,
        })
        .sum()
}

fn shader_specs<'a>(
    commands: &'a [PaintCommand],
    specs: &mut Vec<&'a CustomPassSpec>,
    pass_order: &mut Vec<usize>,
) {
    let mut pending = Vec::new();
    for command in commands {
        match command {
            PaintCommand::PushCustomEffect { spec, .. } => {
                pending.push(specs.len());
                specs.push(spec);
            }
            PaintCommand::PopCustomEffect => pass_order.push(
                pending
                    .pop()
                    .expect("invariant: the retained plan has balanced shader effects"),
            ),
            PaintCommand::Transformed { commands, .. } => shader_specs(commands, specs, pass_order),
            _ => {}
        }
    }
}

struct Entry {
    command_count: usize,
    source_instances: usize,
    shader_bytes: usize,
    structure_hash: Fingerprint,
    shader_params: Vec<Fingerprint>,
    plan: FramePlan,
    limits: PlanLimits,
}

#[derive(Default)]
pub(crate) struct RetainedPlan {
    entry: Option<Entry>,
}

impl RetainedPlan {
    pub fn get(&self) -> Option<&FramePlan> {
        self.entry.as_ref().map(|entry| &entry.plan)
    }

    pub fn get_mut(
        &mut self,
        extent: Extent,
        clear: Oklch,
        limits: PlanLimits,
    ) -> Option<&mut FramePlan> {
        let entry = self.entry.as_mut()?;
        (entry.plan.extent == extent && entry.plan.clear == clear && entry.limits == limits)
            .then_some(&mut entry.plan)
    }

    pub fn clear(&mut self) {
        self.entry = None;
    }

    pub fn reuse(
        &mut self,
        extent: Extent,
        clear: Oklch,
        tone: ToneCurve,
        limits: PlanLimits,
        input: &FingerprintedCommands<'_>,
    ) -> Option<&FramePlan> {
        let entry = self.entry.as_mut()?;
        let commands = input.commands;
        let shader_params = input.shader_params.as_slice();
        if entry.plan.extent != extent
            || entry.plan.clear != clear
            || entry.plan.text_tone != tone
            || entry.limits != limits
            || entry.command_count != commands.len()
            || entry.structure_hash != input.structure_hash
            || entry.shader_params.len() != shader_params.len()
        {
            return None;
        }
        if entry.shader_params != shader_params {
            let mut cmd_specs = Vec::with_capacity(shader_params.len());
            let mut pass_order = Vec::with_capacity(shader_params.len());
            shader_specs(commands, &mut cmd_specs, &mut pass_order);
            let pass_specs: Vec<&mut CustomPassSpec> = entry
                .plan
                .passes
                .iter_mut()
                .filter_map(|pass| match &mut pass.kind {
                    PassKind::Custom(spec) => Some(spec),
                    _ => None,
                })
                .collect();
            if cmd_specs.len() != pass_specs.len() || cmd_specs.len() != shader_params.len() {
                return None;
            }
            if cmd_specs.len() > 1
                && cmd_specs.iter().enumerate().any(|(i, a)| {
                    cmd_specs[i + 1..]
                        .iter()
                        .any(|b| a.bounds == b.bounds && a.name == b.name)
                })
            {
                return None;
            }
            for (index, planned) in pass_order.into_iter().zip(pass_specs) {
                if entry.shader_params[index] != shader_params[index] {
                    planned.params.clone_from(&cmd_specs[index].params);
                    entry.shader_params[index] = shader_params[index];
                }
            }
        }
        Some(&entry.plan)
    }

    pub fn store(&mut self, input: FingerprintedCommands<'_>, plan: FramePlan, limits: PlanLimits) {
        let FingerprintedCommands {
            commands,
            structure_hash,
            shader_params,
        } = input;
        self.entry = Some(Entry {
            command_count: commands.len(),
            source_instances: source_instances(commands),
            shader_bytes: shader_bytes(commands),
            structure_hash,
            shader_params,
            plan,
            limits,
        });
    }

    pub fn bounded(&self) -> bool {
        self.entry.as_ref().is_none_or(|entry| {
            entry.command_count <= MAX_COMMANDS
                && entry.plan.instance_count() <= MAX_INSTANCES
                && entry.source_instances <= MAX_INSTANCES
                && entry.shader_bytes <= MAX_SHADER_BYTES
        })
    }
}
