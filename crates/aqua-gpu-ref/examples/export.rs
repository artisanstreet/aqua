use std::path::Path;

use aqua_core::geometry::Rect;
use aqua_core::Oklch;
use aqua_gpu_ref::conformance::{all_cases, class_mask, Case, Session, SuiteConfig, Tolerance};
use aqua_gpu_ref::RefBackend;
use aqua_graph::{
    Blend, CopySampling, Coverage, FramePlan, Gradient, GradientStop, Linear2, LoadOp, Pass,
    PassKind, ShaderId, ShadowCast, SolidColor, TextureFormat, TextureRef,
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
            words.word(2).list(instances, |words, quad| {
                words
                    .rect(quad.bounds)
                    .reals([quad.radius, quad.border_width])
                    .color(quad.fill)
                    .color(quad.border_color)
                    .clip(quad.clip)
                    .option(quad.gradient, Words::gradient)
                    .reals([quad.opacity])
                    .linear(quad.linear);
            });
        }
        PassKind::Shadows { instances } => {
            words.word(3).list(instances, |words, shadow| {
                words
                    .rect(shadow.bounds)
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
            });
        }
        PassKind::Glyphs {
            atlas,
            coverage,
            instances,
            ..
        } => {
            words
                .words([
                    4,
                    atlas.0,
                    match coverage {
                        Coverage::Subpixel => 0,
                        Coverage::Text => 1,
                        Coverage::Exact => 2,
                    },
                ])
                .option(kind.text_uniforms(), |words, rows| {
                    words.reals(rows);
                })
                .list(instances, |words, glyph| {
                    words
                        .rect(glyph.bounds)
                        .rect(glyph.texels)
                        .color(glyph.color)
                        .clip(glyph.clip)
                        .reals([glyph.opacity]);
                });
        }
        PassKind::Images { instances } => {
            words.word(5).list(instances, |words, image| {
                words
                    .texture(image.source)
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
            });
        }
        PassKind::Slug {
            store, instances, ..
        } => {
            words
                .words([6, store.0])
                .option(kind.text_uniforms(), |words, rows| {
                    words.reals(rows);
                })
                .list(instances, |words, glyph| {
                    words
                        .reals(glyph.origin)
                        .linear(glyph.linear)
                        .word(glyph.glyph)
                        .reals(glyph.em_bounds)
                        .color(glyph.color)
                        .clip(glyph.clip)
                        .reals([glyph.opacity]);
                });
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
        write("pixels", &pixels.rgba8);
        write("classes", &classes);
    }
    std::fs::write(folder.join("names"), names).expect("a written file");
}
