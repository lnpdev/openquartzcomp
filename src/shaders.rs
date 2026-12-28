//! GPU side of the window look: rounded clipping and drop shadows.

use std::rc::Rc;

use smithay::{
    backend::renderer::{
        element::{
            Element, Id, Kind, RenderElement, surface::WaylandSurfaceRenderElement, utils::RescaleRenderElement,
        },
        gles::{
            GlesError, GlesFrame, GlesPixelProgram, GlesRenderer, GlesTexProgram, Uniform, UniformName, UniformType,
            element::PixelShaderElement,
        },
        utils::{CommitCounter, DamageSet, OpaqueRegions},
    },
    utils::{Buffer, Logical, Physical, Rectangle, Scale, Size, Transform},
};

use crate::{geom::RectF, glass::Blur};

/// How far the shadow reaches around a window, in logical pixels.
pub const SHADOW_MARGIN: i32 = 56;

const SHADOW_SRC: &str = r#"
precision highp float;
uniform float alpha;
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif
uniform vec2 size;
varying vec2 v_coords;

uniform float margin;
uniform float radius;
uniform float strength;
uniform float opacity;

float box(vec2 p, vec2 half_size, float r) {
    vec2 q = abs(p) - half_size + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

void main() {
    vec2 p = v_coords * size - size * 0.5;
    vec2 half_size = size * 0.5 - margin;
    float window = box(p, half_size, radius);

    float wide = box(p - vec2(0.0, 14.0), half_size - 4.0, radius + 6.0);
    float tight = box(p - vec2(0.0, 2.0), half_size, radius);
    float shadow = strength / (1.0 + exp(wide / 7.5)) + strength * 0.35 / (1.0 + exp(tight / 2.0));
    // Hairline around the frame, keeps edges readable on similar backgrounds.
    float line = 0.26 * (1.0 - smoothstep(0.3, 1.2, window));

    float a = max(min(shadow, 0.8), line);
    // Nothing below the window itself, and a clean fade at the border.
    a *= smoothstep(-0.5, 0.5, window);
    vec2 edge = min(v_coords, 1.0 - v_coords) * size;
    a *= smoothstep(0.0, 10.0, min(edge.x, edge.y));
    gl_FragColor = vec4(0.0, 0.0, 0.0, a) * alpha * opacity;
}
"#;

const ROUNDED_SRC: &str = r#"#version 100

//_DEFINES_

#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif

precision highp float;
#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif

uniform float alpha;
varying vec2 v_coords;

#if defined(DEBUG_FLAGS)
uniform float tint;
#endif

uniform vec4 clip_rect;
uniform float clip_radius;
uniform vec4 frag_map;

void main() {
    vec4 color = texture2D(tex, v_coords);
#if defined(NO_ALPHA)
    color = vec4(color.rgb, 1.0);
#endif

    // Back from framebuffer coordinates to output pixels.
    vec2 p = gl_FragCoord.xy * frag_map.xy + frag_map.zw;
    vec2 half_size = clip_rect.zw * 0.5;
    vec2 q = abs(p - clip_rect.xy - half_size) - half_size + clip_radius;
    float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - clip_radius;

    color *= alpha * (1.0 - smoothstep(-0.5, 0.5, d));
    gl_FragColor = color;
}
"#;

/// Factors from `gl_FragCoord` to output pixels. Inverts the frame projection
/// (column major, no rotation), so it works whichever way up the framebuffer is.
pub fn frag_map(projection: &[f32; 9], output: Size<i32, Physical>) -> [f32; 4] {
    let p = projection;
    [
        2.0 / (output.w as f32 * p[0]),
        2.0 / (output.h as f32 * p[4]),
        (-1.0 - p[6]) / p[0],
        (-1.0 - p[7]) / p[4],
    ]
}

pub struct Shaders {
    pub shadow: GlesPixelProgram,
    pub rounded: GlesTexProgram,
    pub blur: Rc<Blur>,
}

impl Shaders {
    pub fn compile(renderer: &mut GlesRenderer) -> Result<Self, GlesError> {
        Ok(Self {
            blur: Blur::compile(renderer)?,
            shadow: renderer.compile_custom_pixel_shader(
                SHADOW_SRC,
                &[
                    UniformName::new("margin", UniformType::_1f),
                    UniformName::new("radius", UniformType::_1f),
                    UniformName::new("strength", UniformType::_1f),
                    UniformName::new("opacity", UniformType::_1f),
                ],
            )?,
            rounded: renderer.compile_custom_texture_shader(
                ROUNDED_SRC,
                &[
                    UniformName::new("clip_rect", UniformType::_4f),
                    UniformName::new("clip_radius", UniformType::_1f),
                    UniformName::new("frag_map", UniformType::_4f),
                ],
            )?,
        })
    }
}

/// Drop shadow of one window or panel. Keeps its identity between frames.
#[derive(Default)]
pub struct Shadow {
    element: Option<PixelShaderElement>,
    params: [f32; 3],
}

impl Shadow {
    pub fn element(
        &mut self,
        shaders: &Shaders,
        rect: RectF,
        radius: f64,
        strength: f64,
        opacity: f64,
    ) -> PixelShaderElement {
        let m = SHADOW_MARGIN;
        let area: Rectangle<i32, Logical> = Rectangle::new(
            (rect.x.round() as i32 - m, rect.y.round() as i32 - m).into(),
            (rect.w.round() as i32 + 2 * m, rect.h.round() as i32 + 2 * m).into(),
        );
        let params = [radius as f32, strength as f32, opacity as f32];
        let uniforms = || {
            vec![
                Uniform::new("margin", m as f32),
                Uniform::new("radius", params[0]),
                Uniform::new("strength", params[1]),
                Uniform::new("opacity", params[2]),
            ]
        };
        let element = self.element.get_or_insert_with(|| {
            PixelShaderElement::new(shaders.shadow.clone(), area, None, 1.0, uniforms(), Kind::Unspecified)
        });
        element.resize(area, None);
        if self.params != params {
            element.update_uniforms(uniforms());
            self.params = params;
        }
        element.clone()
    }
}

type Inner = RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>;

/// A client surface clipped to the rounded frame of its window.
pub struct RoundedElement {
    inner: Inner,
    program: GlesTexProgram,
    clip: Rectangle<f64, Physical>,
    radius: f32,
    output: Size<i32, Physical>,
}

impl RoundedElement {
    pub fn new(
        inner: Inner,
        program: GlesTexProgram,
        clip: Rectangle<f64, Physical>,
        radius: f64,
        output: Size<i32, Physical>,
    ) -> Self {
        Self {
            inner,
            program,
            clip,
            radius: radius as f32,
            output,
        }
    }
}

impl Element for RoundedElement {
    fn id(&self) -> &Id {
        self.inner.id()
    }

    fn current_commit(&self) -> CommitCounter {
        self.inner.current_commit()
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        self.inner.src()
    }

    fn transform(&self) -> Transform {
        self.inner.transform()
    }

    fn geometry(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.inner.geometry(scale)
    }

    fn damage_since(&self, scale: Scale<f64>, commit: Option<CommitCounter>) -> DamageSet<i32, Physical> {
        self.inner.damage_since(scale, commit)
    }

    // The corners are see-through, so nothing below may be skipped.
    fn opaque_regions(&self, _scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        OpaqueRegions::default()
    }

    fn alpha(&self) -> f32 {
        self.inner.alpha()
    }

    fn kind(&self) -> Kind {
        self.inner.kind()
    }
}

impl RenderElement<GlesRenderer> for RoundedElement {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        _opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        let frag_map = frag_map(frame.projection(), self.output);
        let clip = [
            self.clip.loc.x as f32,
            self.clip.loc.y as f32,
            self.clip.size.w as f32,
            self.clip.size.h as f32,
        ];
        frame.override_default_tex_program(
            self.program.clone(),
            vec![
                Uniform::new("clip_rect", clip),
                Uniform::new("clip_radius", self.radius),
                Uniform::new("frag_map", frag_map),
            ],
        );
        let result = RenderElement::<GlesRenderer>::draw(&self.inner, frame, src, dst, damage, &[]);
        frame.clear_tex_program_override();
        result
    }
}
