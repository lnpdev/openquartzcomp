//! Translucent material. When a glass element is drawn, everything below it is
//! already in the framebuffer: that area is copied to a half size texture,
//! blurred with a dual Kawase filter, then drawn back with more saturation and
//! a tint.
//!
//! This only works when the frame is redrawn from scratch, see `draw_frame`.

use std::{cell::RefCell, ffi::CStr, ptr, rc::Rc};

use smithay::{
    backend::renderer::{
        element::{Element, Id, Kind, RenderElement},
        gles::{Capability, GlesError, GlesFrame, GlesRenderer, ffi},
        utils::CommitCounter,
    },
    utils::{Buffer, Physical, Rectangle, Scale, Size},
};

use crate::{geom::RectF, shaders::frag_map, theme::Rgba};

/// Halvings of the framebuffer. More levels give a wider blur.
const LEVELS: usize = 4;
/// Pixels blurred around the element so its borders get the right colors.
const SPREAD: i32 = 96;

/// Covers the whole viewport, the scissor box limits what is painted.
static TRIANGLE: [f32; 6] = [-1.0, -1.0, 3.0, -1.0, -1.0, 3.0];

const VERTEX_SRC: &str = r#"#version 100
attribute vec2 pos;
void main() {
    gl_Position = vec4(pos, 0.0, 1.0);
}
"#;

const DOWN_SRC: &str = r#"#version 100
precision highp float;
uniform sampler2D tex;
uniform vec2 size;
uniform vec2 step_size;

void main() {
    vec2 uv = gl_FragCoord.xy / size;
    vec3 sum = texture2D(tex, uv).rgb * 4.0;
    sum += texture2D(tex, uv - step_size).rgb;
    sum += texture2D(tex, uv + step_size).rgb;
    sum += texture2D(tex, uv + vec2(step_size.x, -step_size.y)).rgb;
    sum += texture2D(tex, uv - vec2(step_size.x, -step_size.y)).rgb;
    gl_FragColor = vec4(sum / 8.0, 1.0);
}
"#;

const UP_SRC: &str = r#"#version 100
precision highp float;
uniform sampler2D tex;
uniform vec2 size;
uniform vec2 step_size;

void main() {
    vec2 uv = gl_FragCoord.xy / size;
    vec2 d = step_size;
    vec3 sum = texture2D(tex, uv + vec2(-d.x * 2.0, 0.0)).rgb;
    sum += texture2D(tex, uv + vec2(d.x * 2.0, 0.0)).rgb;
    sum += texture2D(tex, uv + vec2(0.0, -d.y * 2.0)).rgb;
    sum += texture2D(tex, uv + vec2(0.0, d.y * 2.0)).rgb;
    sum += texture2D(tex, uv + vec2(-d.x, d.y)).rgb * 2.0;
    sum += texture2D(tex, uv + vec2(d.x, d.y)).rgb * 2.0;
    sum += texture2D(tex, uv + vec2(d.x, -d.y)).rgb * 2.0;
    sum += texture2D(tex, uv + vec2(-d.x, -d.y)).rgb * 2.0;
    gl_FragColor = vec4(sum / 12.0, 1.0);
}
"#;

const GLASS_SRC: &str = r#"#version 100
precision highp float;
uniform sampler2D tex;
uniform vec2 size;
uniform vec4 map;
uniform vec4 rect;
uniform vec4 tint;
// Corner radius, opacity, and 1 when `tex` holds the blurred background.
uniform vec3 params;

void main() {
    vec2 p = gl_FragCoord.xy * map.xy + map.zw;
    vec2 half_size = rect.zw * 0.5;
    vec2 q = abs(p - rect.xy - half_size) - half_size + params.x;
    float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - params.x;

    vec3 color = texture2D(tex, gl_FragCoord.xy / size).rgb;
    float luma = dot(color, vec3(0.2126, 0.7152, 0.0722));
    color = clamp(mix(vec3(luma), color, 1.8), 0.0, 1.0);
    color = mix(color, tint.rgb, mix(1.0, tint.a, params.z));

    float a = params.y * (1.0 - smoothstep(-0.5, 0.5, d));
    gl_FragColor = vec4(color, 1.0) * a;
}
"#;

struct Program {
    id: u32,
}

impl Program {
    unsafe fn compile(gl: &ffi::Gles2, fragment: &str) -> Result<Self, GlesError> {
        unsafe {
            let id = gl.CreateProgram();
            for (kind, source) in [(ffi::VERTEX_SHADER, VERTEX_SRC), (ffi::FRAGMENT_SHADER, fragment)] {
                let shader = gl.CreateShader(kind);
                let (text, length) = (source.as_ptr().cast(), source.len() as i32);
                gl.ShaderSource(shader, 1, &text, &length);
                gl.CompileShader(shader);
                let mut ok = 0;
                gl.GetShaderiv(shader, ffi::COMPILE_STATUS, &mut ok);
                if ok == 0 {
                    gl.DeleteShader(shader);
                    gl.DeleteProgram(id);
                    return Err(GlesError::ShaderCompileError);
                }
                gl.AttachShader(id, shader);
                // Freed together with the program.
                gl.DeleteShader(shader);
            }
            gl.BindAttribLocation(id, 0, c"pos".as_ptr());
            gl.LinkProgram(id);
            let mut ok = 0;
            gl.GetProgramiv(id, ffi::LINK_STATUS, &mut ok);
            if ok == 0 {
                gl.DeleteProgram(id);
                return Err(GlesError::ProgramLinkError);
            }
            Ok(Self { id })
        }
    }

    unsafe fn uniform(&self, gl: &ffi::Gles2, name: &CStr) -> i32 {
        unsafe { gl.GetUniformLocation(self.id, name.as_ptr()) }
    }
}

struct Level {
    texture: u32,
    framebuffer: u32,
    size: (i32, i32),
}

/// Area in framebuffer pixels: x0, y0, x1, y1.
type Area = [i32; 4];

pub struct Blur {
    down: Program,
    up: Program,
    glass: Program,
    /// Needs framebuffer blits. Surfaces are opaque without them.
    supported: bool,
    levels: RefCell<(Size<i32, Physical>, Vec<Level>)>,
}

impl Blur {
    pub fn compile(renderer: &mut GlesRenderer) -> Result<Rc<Self>, GlesError> {
        let supported = renderer.capabilities().contains(&Capability::Blit);
        if !supported {
            tracing::warn!("OpenGL ES 3 is missing, translucent surfaces will be opaque");
        }
        renderer.with_context(|gl| -> Result<Rc<Self>, GlesError> {
            let compile = |source: &str| unsafe { Program::compile(gl, source) };
            Ok(Rc::new(Self {
                down: compile(DOWN_SRC)?,
                up: compile(UP_SRC)?,
                glass: compile(GLASS_SRC)?,
                supported,
                levels: RefCell::new(((0, 0).into(), Vec::new())),
            }))
        })?
    }

    /// Textures covering the whole output, so every pass uses the same coordinates.
    unsafe fn allocate(&self, gl: &ffi::Gles2, output: Size<i32, Physical>) {
        let mut guard = self.levels.borrow_mut();
        let (size, levels) = &mut *guard;
        if *size == output {
            return;
        }
        *size = output;
        unsafe {
            for level in levels.drain(..) {
                gl.DeleteFramebuffers(1, &level.framebuffer);
                gl.DeleteTextures(1, &level.texture);
            }
            for i in 0..LEVELS {
                let f = 2i32 << i;
                let (w, h) = (((output.w + f - 1) / f).max(1), ((output.h + f - 1) / f).max(1));
                let (mut texture, mut framebuffer) = (0, 0);
                gl.GenTextures(1, &mut texture);
                gl.BindTexture(ffi::TEXTURE_2D, texture);
                for (name, value) in [
                    (ffi::TEXTURE_MIN_FILTER, ffi::LINEAR),
                    (ffi::TEXTURE_MAG_FILTER, ffi::LINEAR),
                    (ffi::TEXTURE_WRAP_S, ffi::CLAMP_TO_EDGE),
                    (ffi::TEXTURE_WRAP_T, ffi::CLAMP_TO_EDGE),
                ] {
                    gl.TexParameteri(ffi::TEXTURE_2D, name, value as i32);
                }
                gl.TexImage2D(
                    ffi::TEXTURE_2D,
                    0,
                    ffi::RGBA as i32,
                    w,
                    h,
                    0,
                    ffi::RGBA,
                    ffi::UNSIGNED_BYTE,
                    ptr::null(),
                );
                gl.GenFramebuffers(1, &mut framebuffer);
                gl.BindFramebuffer(ffi::FRAMEBUFFER, framebuffer);
                gl.FramebufferTexture2D(
                    ffi::FRAMEBUFFER,
                    ffi::COLOR_ATTACHMENT0,
                    ffi::TEXTURE_2D,
                    texture,
                    0,
                );
                levels.push(Level {
                    texture,
                    framebuffer,
                    size: (w, h),
                });
            }
        }
    }

    /// Leaves the blurred framebuffer in the first level.
    unsafe fn blur(&self, gl: &ffi::Gles2, target: u32, output: Size<i32, Physical>, area: Area) {
        // Even on the low side, so half size pixels line up between frames.
        let x0 = (area[0] - SPREAD).max(0) & !1;
        let y0 = (area[1] - SPREAD).max(0) & !1;
        let x1 = (area[2] + SPREAD).min(output.w);
        let y1 = (area[3] + SPREAD).min(output.h);
        let guard = self.levels.borrow();
        let levels = &guard.1;
        unsafe {
            gl.Disable(ffi::SCISSOR_TEST);
            gl.BindFramebuffer(ffi::READ_FRAMEBUFFER, target);
            gl.BindFramebuffer(ffi::DRAW_FRAMEBUFFER, levels[0].framebuffer);
            gl.BlitFramebuffer(
                x0,
                y0,
                x1,
                y1,
                x0 / 2,
                y0 / 2,
                (x1 + 1) / 2,
                (y1 + 1) / 2,
                ffi::COLOR_BUFFER_BIT,
                ffi::LINEAR,
            );
            gl.Enable(ffi::SCISSOR_TEST);
            gl.Disable(ffi::BLEND);

            let pass = |program: &Program, from: usize, to: usize| {
                let (source, level) = (&levels[from], &levels[to]);
                let (w, h) = level.size;
                let f = 2i32 << to;
                gl.BindFramebuffer(ffi::FRAMEBUFFER, level.framebuffer);
                gl.Viewport(0, 0, w, h);
                gl.Scissor(x0 / f, y0 / f, (x1 - x0) / f + 2, (y1 - y0) / f + 2);
                gl.BindTexture(ffi::TEXTURE_2D, source.texture);
                gl.UseProgram(program.id);
                gl.Uniform1i(program.uniform(gl, c"tex"), 0);
                gl.Uniform2f(program.uniform(gl, c"size"), w as f32, h as f32);
                // Half a pixel of the smaller of the two textures.
                let small = levels[from.max(to)].size;
                gl.Uniform2f(
                    program.uniform(gl, c"step_size"),
                    0.5 / small.0 as f32,
                    0.5 / small.1 as f32,
                );
                gl.DrawArrays(ffi::TRIANGLES, 0, 3);
            };
            for i in 1..LEVELS {
                pass(&self.down, i - 1, i);
            }
            for i in (1..LEVELS).rev() {
                pass(&self.up, i, i - 1);
            }
        }
    }

    unsafe fn draw(&self, gl: &ffi::Gles2, element: &GlassElement, area: Area, map: [f32; 4]) {
        let output = element.output;
        unsafe {
            let mut target = 0;
            gl.GetIntegerv(ffi::DRAW_FRAMEBUFFER_BINDING, &mut target);
            let target = target as u32;

            gl.ActiveTexture(ffi::TEXTURE0);
            gl.BindBuffer(ffi::ARRAY_BUFFER, 0);
            gl.EnableVertexAttribArray(0);
            gl.VertexAttribPointer(0, 2, ffi::FLOAT, ffi::FALSE, 0, TRIANGLE.as_ptr().cast());
            if self.supported {
                gl.VertexAttribDivisor(0, 0);
                self.allocate(gl, output);
                self.blur(gl, target, output, area);
            }

            gl.BindFramebuffer(ffi::FRAMEBUFFER, target);
            gl.Viewport(0, 0, output.w, output.h);
            gl.Scissor(area[0], area[1], area[2] - area[0], area[3] - area[1]);
            gl.Enable(ffi::BLEND);

            let blurred = self.levels.borrow().1.first().map_or(0, |level| level.texture);
            let program = &self.glass;
            gl.BindTexture(ffi::TEXTURE_2D, blurred);
            gl.UseProgram(program.id);
            gl.Uniform1i(program.uniform(gl, c"tex"), 0);
            gl.Uniform2f(program.uniform(gl, c"size"), output.w as f32, output.h as f32);
            gl.Uniform4f(program.uniform(gl, c"map"), map[0], map[1], map[2], map[3]);
            let r = element.rect;
            gl.Uniform4f(
                program.uniform(gl, c"rect"),
                r.loc.x as f32,
                r.loc.y as f32,
                r.size.w as f32,
                r.size.h as f32,
            );
            let t = element.params.tint.map(|v| v as f32 / 255.0);
            gl.Uniform4f(program.uniform(gl, c"tint"), t[0], t[1], t[2], t[3]);
            gl.Uniform3f(
                program.uniform(gl, c"params"),
                element.params.radius,
                element.params.alpha,
                if self.supported { 1.0 } else { 0.0 },
            );
            gl.DrawArrays(ffi::TRIANGLES, 0, 3);

            // Back to what the renderer set up at the start of the frame.
            gl.BindTexture(ffi::TEXTURE_2D, 0);
            gl.DisableVertexAttribArray(0);
            gl.Scissor(0, 0, output.w, output.h);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Params {
    radius: f32,
    tint: Rgba,
    alpha: f32,
}

/// Material behind one shell surface. Keeps its identity between frames.
pub struct Glass {
    id: Id,
    commit: CommitCounter,
    params: Option<Params>,
}

impl Default for Glass {
    fn default() -> Self {
        Self {
            id: Id::new(),
            commit: CommitCounter::default(),
            params: None,
        }
    }
}

/// Where glass goes in the current frame.
#[derive(Clone, Copy)]
pub struct Frame<'a> {
    pub blur: &'a Rc<Blur>,
    pub scale: f64,
    pub output: Size<i32, Physical>,
}

impl Glass {
    pub fn element(&mut self, frame: Frame, rect: RectF, radius: f64, tint: Rgba, alpha: f64) -> GlassElement {
        let s = frame.scale;
        let params = Params {
            radius: (radius * s) as f32,
            tint,
            alpha: alpha as f32,
        };
        if self.params != Some(params) {
            self.params = Some(params);
            self.commit.increment();
        }
        let px = |v: f64| (v * s).round() as i32;
        GlassElement {
            id: self.id.clone(),
            commit: self.commit,
            rect: Rectangle::new((px(rect.x), px(rect.y)).into(), (px(rect.w), px(rect.h)).into()),
            params,
            output: frame.output,
            blur: frame.blur.clone(),
        }
    }
}

pub struct GlassElement {
    id: Id,
    commit: CommitCounter,
    rect: Rectangle<i32, Physical>,
    params: Params,
    output: Size<i32, Physical>,
    blur: Rc<Blur>,
}

impl Element for GlassElement {
    fn id(&self) -> &Id {
        &self.id
    }

    fn current_commit(&self) -> CommitCounter {
        self.commit
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        Rectangle::from_size((1.0, 1.0).into())
    }

    fn geometry(&self, _scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.rect
    }

    fn alpha(&self) -> f32 {
        self.params.alpha
    }

    fn kind(&self) -> Kind {
        Kind::Unspecified
    }
}

impl RenderElement<GlesRenderer> for GlassElement {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        _src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        _damage: &[Rectangle<i32, Physical>],
        _opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        // Output pixels to framebuffer pixels, whichever way up it is.
        let p = *frame.projection();
        let (w, h) = (self.output.w, self.output.h);
        let x = |v: i32| ((p[0] * v as f32 + p[6] + 1.0) * 0.5 * w as f32).round() as i32;
        let y = |v: i32| ((p[4] * v as f32 + p[7] + 1.0) * 0.5 * h as f32).round() as i32;
        let (xa, xb) = (x(dst.loc.x), x(dst.loc.x + dst.size.w));
        let (ya, yb) = (y(dst.loc.y), y(dst.loc.y + dst.size.h));
        let area = [
            xa.min(xb).clamp(0, w),
            ya.min(yb).clamp(0, h),
            xa.max(xb).clamp(0, w),
            ya.max(yb).clamp(0, h),
        ];
        if area[0] >= area[2] || area[1] >= area[3] {
            return Ok(());
        }
        let map = frag_map(&p, self.output);
        frame.with_context(|gl| unsafe { self.blur.draw(gl, self, area, map) })
    }
}
