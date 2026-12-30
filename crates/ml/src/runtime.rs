//! ONNX Runtime, loaded from the models folder.

use std::sync::Mutex;

use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor;

use crate::SubjectModel;
use crate::image::SIZE;

/// The loaded runtime. Its lock also serialises runs: each needs several GB.
static RUNTIME: Mutex<Option<Environment>> = Mutex::new(None);

/// The model's foreground probability for `input` (planar RGB, `SIZE`²).
pub(crate) fn run(files: &SubjectModel, input: Vec<f32>) -> Result<Vec<f32>, String> {
    let mut runtime = RUNTIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if runtime.is_none() {
        let loaded = ort::init_from(&files.runtime).map_err(|e| format!("couldn't load {}: {e}", files.runtime.display()))?;
        *runtime = Some(loaded.build().map_err(|e| format!("couldn't start {}: {e}", files.runtime.display()))?);
    }
    let environment = runtime.as_ref().ok_or("the model runtime did not start")?;
    let failed = |e: &dyn std::fmt::Display| format!("couldn't run {}: {e}", files.model.display());
    // The session is dropped on return, which gives the model's memory back.
    let mut session = Session::builder(environment).map_err(|e| failed(&e))?.commit_from_file(&files.model).map_err(|e| failed(&e))?;
    let input = Tensor::from_array(([1, 3, SIZE, SIZE], input)).map_err(|e| failed(&e))?;
    let outputs = session.run(ort::inputs!["input_image" => input]).map_err(|e| failed(&e))?;
    let output = outputs.get("output_image").ok_or_else(|| failed(&"it has no output_image"))?;
    let (_, mask) = output.try_extract_tensor::<f32>().map_err(|e| failed(&e))?;
    if mask.len() != SIZE * SIZE {
        return Err(failed(&"its mask has an unexpected size"));
    }
    Ok(mask.to_vec())
}
