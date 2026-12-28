//! Where frames go: a window of another session, or the screen itself.

use smithay::{
    backend::{
        renderer::{damage::OutputDamageTracker, gles::GlesRenderer},
        winit::WinitGraphicsBackend,
    },
    utils::{Physical, Size},
};

use crate::{render::OutputElement, tty::Tty};

pub const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

pub enum Backend {
    Nested(Box<WinitGraphicsBackend<GlesRenderer>>),
    Tty(Box<Tty>),
}

impl Backend {
    pub fn renderer(&mut self) -> &mut GlesRenderer {
        match self {
            Backend::Nested(backend) => backend.renderer(),
            Backend::Tty(tty) => &mut tty.renderer,
        }
    }

    pub fn size(&self) -> Size<i32, Physical> {
        match self {
            Backend::Nested(backend) => backend.window_size(),
            Backend::Tty(tty) => tty.size(),
        }
    }

    pub fn nested(&self) -> bool {
        matches!(self, Backend::Nested(_))
    }

    /// A frame is on its way to the screen, its arrival starts the next one.
    pub fn busy(&mut self) -> bool {
        match self {
            Backend::Nested(_) => false,
            Backend::Tty(tty) => tty.busy(),
        }
    }

    /// Whether clients should keep drawing.
    pub fn dark(&self) -> bool {
        match self {
            Backend::Nested(_) => false,
            Backend::Tty(tty) => tty.dark(),
        }
    }

    /// Whether a frame can be shown now.
    pub fn ready(&mut self) -> bool {
        match self {
            Backend::Nested(_) => true,
            Backend::Tty(tty) => tty.ready(),
        }
    }

    /// Draw everything from scratch and show it.
    pub fn present(&mut self, damage: &mut OutputDamageTracker, elements: &[OutputElement]) -> Result<(), String> {
        match self {
            Backend::Nested(backend) => {
                {
                    let (renderer, mut framebuffer) = backend.bind().map_err(|err| err.to_string())?;
                    damage
                        .render_output(renderer, &mut framebuffer, 0, elements, BLACK)
                        .map_err(|err| err.to_string())?;
                }
                backend.submit(None).map_err(|err| err.to_string())
            }
            Backend::Tty(tty) => tty.present(damage, elements),
        }
    }
}
