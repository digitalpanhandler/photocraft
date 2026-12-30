//! Optional local models, run on the user's computer. Nothing is bundled: a model is used only
//! when its files are in [`models_dir`] and the program has called [`enable`]. The desktop app and
//! the CLI do; libraries and tests don't, so they never pick up what a developer has installed.
//! See `docs/subject-model.md`.

mod image;
#[cfg(not(target_arch = "wasm32"))]
mod runtime;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use photocraft_algo::segment::Sampler;
use photocraft_algo::selection::Region;
use photocraft_geom::Rect;

const MODEL_FILE: &str = "birefnet-lite.onnx";
const RUNTIME_FILE: &str = if cfg!(windows) {
    "onnxruntime.dll"
} else if cfg!(target_os = "macos") {
    "libonnxruntime.dylib"
} else {
    "libonnxruntime.so"
};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Lets this process use installed models. Call once at start-up.
pub fn enable() {
    ENABLED.store(true, Ordering::Relaxed);
}

/// `PHOTOCRAFT_MODELS_DIR`, else `Photocraft/models` in the user's data folder. Never taken from a
/// command parameter: the runtime library in it is loaded as code.
pub fn models_dir() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(dir) = var("PHOTOCRAFT_MODELS_DIR") {
        return dir.is_absolute().then_some(dir);
    }
    let data = if cfg!(windows) {
        var("LOCALAPPDATA")?.join("Photocraft")
    } else if cfg!(target_os = "macos") {
        var("HOME")?.join("Library/Application Support/Photocraft")
    } else {
        var("XDG_DATA_HOME").or_else(|| Some(var("HOME")?.join(".local/share")))?.join("photocraft")
    };
    Some(data.join("models"))
}

/// The subject model's files, when this process may use them and both are there.
#[derive(Clone, Debug)]
pub struct SubjectModel {
    model: PathBuf,
    runtime: PathBuf,
}

pub fn subject_model() -> Option<SubjectModel> {
    if cfg!(target_arch = "wasm32") || !ENABLED.load(Ordering::Relaxed) {
        return None;
    }
    let dir = models_dir()?;
    let found = SubjectModel { model: dir.join(MODEL_FILE), runtime: dir.join(RUNTIME_FILE) };
    (found.model.is_file() && found.runtime.is_file()).then_some(found)
}

impl SubjectModel {
    /// The subjects in `canvas` as a soft selection, `None` when the model sees none.
    /// `progress` gets the fraction done and the stage; the model itself reports nothing, so its
    /// share is estimated from the time it has been running.
    pub fn select(&self, pixels: &dyn Sampler, canvas: Rect, progress: &(dyn Fn(f32, &str) + Sync)) -> Result<Option<Region>, String> {
        if canvas.is_empty() {
            return Ok(None);
        }
        progress(0.02, "Preparing image");
        let input = image::model_input(pixels, canvas)?;
        #[cfg(not(target_arch = "wasm32"))]
        let mask = {
            let (done, running) = std::sync::mpsc::channel::<()>();
            std::thread::scope(|scope| {
                progress(0.1, "Finding subject");
                let started = std::time::Instant::now();
                // Should the ticker not start, the bar only waits where it is.
                let _ = std::thread::Builder::new().spawn_scoped(scope, move || {
                    while running.recv_timeout(TICK) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                        progress(estimated_fraction(started.elapsed()), "Finding subject");
                    }
                });
                let mask = runtime::run(self, input);
                drop(done);
                mask
            })?
        };
        #[cfg(target_arch = "wasm32")]
        let mask: Vec<f32> = {
            drop(input);
            return Err("local models are not available in the web build".into());
        };
        progress(0.92, "Refining edges");
        image::region(&mask, pixels, canvas)
    }
}

#[cfg(not(target_arch = "wasm32"))]
const TICK: std::time::Duration = std::time::Duration::from_millis(100);

/// From 0.1 towards, but never past, 0.9: quick at first, slower the longer the model takes.
#[cfg(not(target_arch = "wasm32"))]
fn estimated_fraction(elapsed: std::time::Duration) -> f32 {
    0.1 + 0.8 * (1.0 - (-elapsed.as_secs_f32() / 4.0).exp())
}
