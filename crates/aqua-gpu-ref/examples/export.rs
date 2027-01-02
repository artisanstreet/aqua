use std::path::Path;

use aqua_core::geometry::Rect;
use aqua_core::Oklch;
use aqua_gpu_ref::conformance::{
    all_cases, class_mask, Case, Scene, Session, SuiteConfig, Tolerance,
};
use aqua_gpu_ref::RefBackend;
use aqua_graph::{
    Blend, BlurMask, CopySampling, Coverage, FramePlan, GlyphInstance, Gradient, GradientStop,
    ImageInstance, Linear2, LoadOp, PaintCommand, Pass, PassKind, Quad, QuadInstance, Repaint,
    ShaderId, ShadowCast, ShadowInstance, SlugInstance, SolidColor, TextureFormat, TextureRef,
};
use aqua_protocol::{TextureOp, UploadBatch};

#[derive(Default)]
struct Words(Vec<u32>);

impl Words {
    fn word(&mut self, value: u32) -> &mut Self {
        self.0.push(value);
        self
    }

    fn words(&mut self, values: impl IntoIterator<Item = u32>) -> &mut Self {
        self.0.extend(values);
        self
    }

    fn reals(&mut self, values: impl IntoIterator<Item = f32>) -> &mut Self {
        self.words(values.into_iter().map(f32::to_bits))
    }

    fn rect(&mut self, rect: Rect) -> &mut Self {
        self.reals([rect.x, rect.y, rect.w, rect.h])
    }

    fn color(&mut self, color: Oklch) -> &mut Self {
        self.reals([color.l, color.c, color.h, color.alpha])
    }

    fn linear(&mut self, linear: Linear2) -> &mut Self {
        self.reals([linear.a, linear.b, linear.c, linear.d])
    }

    fn option<T>(&mut self, value: Option<T>, write: impl FnOnce(&mut Self, T)) -> &mut Self {
        match value {
            Some(value) => {
                self.word(1);
                write(self, value);
            }
            None => {
                self.word(0);
            }
        }
        self
    }

    fn clip(&mut self, clip: Option<Rect>) -> &mut Self {
        self.option(clip, |words, clip| {
            words.rect(clip);
        })
    }

    fn list<T>(&mut self, values: &[T], mut write: impl FnMut(&mut Self, &T)) -> &mut Self {
        self.word(values.len() as u32);
        values.iter().for_each(|value| write(self, value));
        self
    }

    fn bytes(&mut self, bytes: &[u8]) -> &mut Self {
        self.word(bytes.len() as u32);
        self.words(bytes.chunks(4).map(|chunk| {
            let mut word = [0; 4];
            word[..chunk.len()].copy_from_slice(chunk);
            u32::from_le_bytes(word)
        }))
    }

    fn texture(&mut self, reference: TextureRef) -> &mut Self {
        match reference {
            TextureRef::Surface => self.words([0, 0]),
            TextureRef::Transient(id) => self.words([1, id.0]),
            TextureRef::Persistent(handle) => self.words([2, handle.0]),
        }
    }

    fn stop(&mut self, stop: GradientStop) -> &mut Self {
        self.reals([stop.offset]).color(stop.color)
    }

    fn gradient(&mut self, gradient: Gradient) {
        self.reals(gradient.start)
            .reals(gradient.end)
            .stop(gradient.stops[0])
            .stop(gradient.stops[1]);
    }

    fn ink(&mut self, rows: Option<[f32; 20]>) -> &mut Self {
        self.option(rows, |words, rows| {
            words.reals(rows);
        })
    }

    fn quad(&mut self, quad: &QuadInstance) {
        self.rect(quad.bounds)
            .reals([quad.radius, quad.border_width])
            .color(quad.fill)
            .color(quad.border_color)
            .clip(quad.clip)
            .option(quad.gradient, Words::gradient)
            .reals([quad.opacity])
            .linear(quad.linear);
    }

    fn shadow(&mut self, shadow: &ShadowInstance) {
        self.rect(shadow.bounds)
            .reals([shadow.radius])
            .reals(shadow.offset)
            .reals([shadow.sigma, shadow.spread])
            .color(shadow.color)
            .clip(shadow.clip)
            .reals([shadow.opacity])
            .word(match shadow.cast {
                ShadowCast::Whole => 0,
                ShadowCast::Outside => 1,
                ShadowCast::Inset => 2,
            });
    }

    fn glyph(&mut self, glyph: &GlyphInstance) {
        self.rect(glyph.bounds)
            .rect(glyph.texels)
            .color(glyph.color)
            .clip(glyph.clip)
            .reals([glyph.opacity]);
    }

    fn image(&mut self, image: &ImageInstance) {
        self.texture(image.source)
            .rect(image.bounds)
            .rect(image.texels)
            .reals([image.radius, image.opacity])
            .clip(image.clip)
            .reals([image.clip_radius])
            .word(match image.blend {
                Blend::Over => 0,
                Blend::Replace => 1,
            })
            .linear(image.linear)
            .option(image.mask, |words, mask| {
                words
                    .texture(mask.source)
                    .reals(mask.offset)
                    .reals(mask.scale);
            });
    }

    fn slug(&mut self, glyph: &SlugInstance) {
        self.reals(glyph.origin)
            .linear(glyph.linear)
            .word(glyph.glyph)
            .reals(glyph.em_bounds)
            .color(glyph.color)
            .clip(glyph.clip)
            .reals([glyph.opacity]);
    }

    fn tile(&mut self, tile: &BlurMask) {
        self.word(tile.source.0).rect(tile.bounds).rect(tile.texels);
    }
}

fn coverage(coverage: Coverage) -> u32 {
    match coverage {
        Coverage::Subpixel => 0,
        Coverage::Text => 1,
        Coverage::Exact => 2,
    }
}

fn panel(words: &mut Words, quad: &Quad, gradient: Option<Gradient>, linear: Linear2) {
    words.word(0).quad(&QuadInstance {
        bounds: quad.bounds,
        radius: quad.radius,
        border_width: quad.border_width,
        fill: quad.fill,
        border_color: quad.border_color,
        clip: None,
        gradient,
        opacity: 1.0,
        linear,
    });
}

fn picture(words: &mut Words, image: &aqua_graph::Image, linear: Linear2) {
    words.word(4).image(&ImageInstance {
        source: TextureRef::Persistent(image.source),
        bounds: image.bounds,
        texels: image.texels,
        radius: image.radius,
        opacity: 1.0,
        clip: None,
        clip_radius: 0.0,
        blend: Blend::Over,
        linear,
        mask: None,
    });
}

fn nodes<'a>(words: &mut Words, commands: &mut impl Iterator<Item = &'a PaintCommand>) {
    let at = words.0.len();
    words.word(0);
    while let Some(command) = commands.next() {
        match command {
            PaintCommand::PopClip
            | PaintCommand::PopOpacity
            | PaintCommand::PopContentBlur
            | PaintCommand::PopColorMatrix
            | PaintCommand::PopCustomEffect => return,
            _ => words.0[at] += 1,
        }
        node(words, command, commands);
    }
}

fn node<'a>(
    words: &mut Words,
    command: &PaintCommand,
    commands: &mut impl Iterator<Item = &'a PaintCommand>,
) {
    match command {
        PaintCommand::Quad(quad) => return panel(words, quad, None, Linear2::IDENTITY),
        PaintCommand::GradientQuad(item) => {
            return panel(words, &item.quad, Some(item.gradient), Linear2::IDENTITY)
        }
        PaintCommand::Image(image) => return picture(words, image, Linear2::IDENTITY),
        PaintCommand::Linear { linear, leaf } => {
            return match &**leaf {
                PaintCommand::Quad(quad) => panel(words, quad, None, *linear),
                PaintCommand::GradientQuad(item) => {
                    panel(words, &item.quad, Some(item.gradient), *linear)
                }
                PaintCommand::Image(image) => picture(words, image, *linear),
                other => panic!("{other:?} cannot be turned"),
            }
        }
        PaintCommand::Shadow(shadow) => {
            return words.word(1).shadow(&ShadowInstance {
                bounds: shadow.bounds,
                radius: shadow.radius,
                offset: shadow.offset,
                sigma: shadow.sigma,
                spread: shadow.spread,
                color: shadow.color,
                clip: None,
                opacity: 1.0,
                cast: shadow.cast,
            })
        }
        PaintCommand::Glyphs(run) => {
            words
                .words([2, run.atlas.0, coverage(run.coverage)])
                .ink(run.ink.map(|ink| ink.matrix_rows()))
                .list(&run.glyphs, |words, glyph| {
                    words.glyph(&GlyphInstance {
                        bounds: glyph.bounds,
                        texels: glyph.texels,
                        color: glyph.color,
                        clip: None,
                        opacity: 1.0,
                    });
                });
            return;
        }
        PaintCommand::Slug(run) => {
            let shimmer = run.shimmer.map(|shimmer| shimmer.matrix_rows());
            words
                .words([3, run.store.0])
                .ink(run.ink.map(|ink| ink.matrix_rows()).or(shimmer))
                .list(&run.glyphs, Words::slug);
            return;
        }
        PaintCommand::BackdropBlur(blur) => {
            words
                .word(5)
                .rect(blur.bounds)
                .reals([blur.radius, blur.corner_radius])
                .option(blur.mask, |words, tile| words.tile(&tile));
            return;
        }
        PaintCommand::Transformed {
            transform,
            commands,
        } => {
            words
                .word(13)
                .linear(Linear2::of(*transform))
                .reals([transform.tx, transform.ty]);
            return nodes(words, &mut commands.iter());
        }
        PaintCommand::PushClip(rect) => words.word(6).rect(*rect),
        PaintCommand::PushRoundedClip { rect, radius } => {
            words.word(7).rect(*rect).reals([*radius; 4])
        }
        PaintCommand::PushCornerClip { rect, radii } => words.word(7).rect(*rect).reals([
            radii.top_left,
            radii.top_right,
            radii.bottom_right,
            radii.bottom_left,
        ]),
        PaintCommand::PushMask { bounds, tiles } => {
            words.word(8).rect(*bounds).list(tiles, Words::tile)
        }
        PaintCommand::PushOpacity(opacity) => words.word(9).reals([*opacity]),
        PaintCommand::PushContentBlur { bounds, radius } => {
            words.word(10).rect(*bounds).reals([*radius])
        }
        PaintCommand::PushColorMatrix { bounds, matrix } => {
            words.word(11).rect(*bounds).reals(matrix.0)
        }
        PaintCommand::PushCustomEffect { bounds, spec } => words
            .word(12)
            .rect(*bounds)
            .words([0, u32::from(spec.isolate_backdrop)])
            .list(&spec.params, |words, value| {
                words.reals([*value]);
            }),
        PaintCommand::PopClip
        | PaintCommand::PopOpacity
        | PaintCommand::PopContentBlur
        | PaintCommand::PopColorMatrix
        | PaintCommand::PopCustomEffect => return,
    };
    nodes(words, commands);
}

fn drawing(scene: &Scene) -> Vec<u8> {
    let mut words = Words::default();
    words.option(scene.repaint, |words, Repaint { shown, drawn }| {
        words.rect(shown).rect(drawn);
    });
    nodes(&mut words, &mut scene.commands.iter());
    words.0.into_iter().flat_map(u32::to_le_bytes).collect()
}

fn format(format: TextureFormat) -> u32 {
    match format {
        TextureFormat::Rgba8Unorm => 0,
        TextureFormat::Bgra8Unorm => 1,
        TextureFormat::Rgba16Float => 2,
        TextureFormat::R8Unorm => 3,
        TextureFormat::Rgba32Float => 4,
    }
}

fn uploads(words: &mut Words, batch: &UploadBatch) {
    words.list(&batch.textures, |words, upload| {
        let handle = upload.handle.0;
        match &upload.op {
            TextureOp::Create {
                extent,
                format: kind,
            } => words.words([0, handle, extent.width, extent.height, format(*kind)]),
            TextureOp::Write { region, data } => words
                .words([
                    1,
                    handle,
                    region.x,
                    region.y,
                    region.extent.width,
                    region.extent.height,
                ])
                .bytes(data),
            TextureOp::Release => words.words([2, handle]),
        };
    });
}

fn draw(words: &mut Words, kind: &PassKind) -> Option<()> {
    match kind {
        PassKind::SrgbaSolids { bounds, fills } => {
            words
                .word(0)
                .list(bounds, |words, bounds| {
                    words.rect(*bounds);
                })
                .list(fills, |words, fill| {
                    words.reals(fill.to_srgba());
                });
        }
        PassKind::Solids { instances } => {
            words.word(1).list(instances, |words, solid| {
                words.rect(solid.bounds);
                match solid.fill {
                    SolidColor::Oklch(fill) => words.word(0).color(fill),
                    SolidColor::Srgba(fill) => words.word(1).reals(fill.to_srgba()),
                };
            });
        }
        PassKind::Instanced {
            shader: ShaderId::Quad,
            instances,
        } => {
            words.word(2).list(instances, Words::quad);
        }
        PassKind::Shadows { instances } => {
            words.word(3).list(instances, Words::shadow);
        }
        PassKind::Glyphs {
            atlas,
            coverage,
            instances,
            ..
        } => {
            words
                .words([4, atlas.0, self::coverage(*coverage)])
                .ink(kind.text_uniforms())
                .list(instances, Words::glyph);
        }
        PassKind::Images { instances } => {
            words.word(5).list(instances, Words::image);
        }
        PassKind::Slug {
            store, instances, ..
        } => {
            words
                .words([6, store.0])
                .ink(kind.text_uniforms())
                .list(instances, Words::slug);
        }
        PassKind::Fullscreen {
            shader: ShaderId::LayerOver,
            opacity,
        } => {
            words.word(7).reals([*opacity]);
        }
        PassKind::Filter { shader, params } => {
            let which = match shader {
                ShaderId::BlurDown => 0,
                ShaderId::BlurUp => 1,
                ShaderId::ColorMatrix => 2,
                _ => return None,
            };
            words
                .words([8, which])
                .rect(params.region)
                .reals(params.values)
                .reals(params.matrix.0);
        }
        PassKind::Copy {
            sampling: CopySampling::Region | CopySampling::Layer { .. },
            source_origin,
            dest_origin,
            size,
        } => {
            words
                .word(9)
                .words(*source_origin)
                .words(*dest_origin)
                .words([size.width, size.height]);
        }
        PassKind::Custom(spec) => {
            words.words([10, 0]).list(&spec.params, |words, value| {
                words.reals([*value]);
            });
        }
        PassKind::Compute { params, .. } => {
            words.words([10, 1]).list(params, |words, value| {
                words.reals([*value]);
            });
        }
        PassKind::Instanced { .. } | PassKind::Fullscreen { .. } => return None,
    }
    Some(())
}

fn pass(words: &mut Words, pass: &Pass) -> Option<()> {
    words.list(&pass.writes, |words, write| {
        words.texture(*write);
    });
    words.list(&pass.reads, |words, read| {
        words.texture(*read);
    });
    match pass.load {
        LoadOp::Load | LoadOp::DontCare => words.word(0),
        LoadOp::Clear(color) => words.word(1).color(color),
    };
    draw(words, &pass.kind)
}

fn plan(words: &mut Words, plan: &FramePlan) -> Option<()> {
    words
        .words([plan.extent.width, plan.extent.height])
        .color(plan.clear)
        .reals(plan.text_tone.ratios())
        .reals([plan.text_tone.contrast()])
        .list(&plan.textures, |words, texture| {
            words.words([
                texture.id.0,
                texture.extent.width,
                texture.extent.height,
                format(texture.format),
            ]);
        })
        .word(plan.passes.len() as u32);
    plan.passes.iter().try_for_each(|item| pass(words, item))
}

fn encoded(case: &Case) -> Option<Vec<u8>> {
    let mut words = Words::default();
    uploads(&mut words, &case.uploads);
    plan(&mut words, &case.plan)?;
    Some(words.0.into_iter().flat_map(u32::to_le_bytes).collect())
}

fn main() {
    let folder = std::env::args().nth(1).expect("a folder to write to");
    let folder = Path::new(&folder);
    let mut reference = RefBackend::default();
    let mut session = Session::new(&mut reference);
    let mut names = String::new();
    for case in all_cases(&SuiteConfig::default()) {
        let Some(bytes) = encoded(&case) else {
            eprintln!("left out {}", case.name);
            continue;
        };
        let pixels = session
            .render_case(&case)
            .unwrap_or_else(|error| panic!("{}: {error}", case.name));
        let classes: Vec<u8> = class_mask(&case.plan, f32::from(Tolerance::default().edge_band))
            .into_iter()
            .map(|class| class as u8)
            .collect();
        let index = names.lines().count();
        names.push_str(&format!("{}\n", case.name));
        let write = |kind: &str, bytes: &[u8]| {
            std::fs::write(folder.join(format!("{index}.{kind}")), bytes).expect("a written file")
        };
        write("plan", &bytes);
        if let Some(scene) = &case.scene {
            write("scene", &drawing(scene));
        }
        write("pixels", &pixels.rgba8);
        write("classes", &classes);
    }
    std::fs::write(folder.join("names"), names).expect("a written file");
}
