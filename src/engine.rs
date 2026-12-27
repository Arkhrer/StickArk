//! Runs AI models, on the graphics card when possible.

use std::fs;
use std::path::Path;

use anyhow::Result;
use ort::environment::Environment;
use ort::ep::WebGPU;
use ort::logging::LogLevel;
use ort::session::Session;
use ort::value::TensorRef;

use crate::models::Model;

/// What the models that accept any size call their two sides.
const HEIGHT: &str = "alt";
const WIDTH: &str = "larg";

/// Where the calculations are done.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Processor {
    /// Through Vulkan, so it works on cards of any brand.
    GraphicsCard,
    Cpu,
}

pub struct Engine {
    environment: Environment, // ONNX Runtime allows only one per program
    processor: Processor,
}

impl Engine {
    pub fn start(preferred: Processor) -> Result<Self> {
        let environment = ort::init().with_telemetry(false).build()?;
        environment.set_log_level(LogLevel::Fatal); // errors are reported here

        let mut processor = preferred;
        if processor == Processor::GraphicsCard && !has_graphics_card() {
            eprintln!("No graphics card found; using the CPU, which is slower.");
            processor = Processor::Cpu;
        }
        Ok(Self {
            environment,
            processor,
        })
    }

    /// Runs a model once for each input and returns the first output of each.
    /// `shape` is the size of every input: images, channels, height, width.
    ///
    /// If the graphics card fails, the CPU takes over from then on.
    pub fn run(
        &mut self,
        model: &Model,
        shape: [usize; 4],
        inputs: &[Vec<f32>],
    ) -> Result<Vec<Vec<f32>>> {
        let path = model.path()?;
        let result = run_on(self.processor, &self.environment, &path, shape, inputs);
        match result {
            Err(error) if self.processor == Processor::GraphicsCard => {
                eprintln!("The graphics card could not run the model: {error}");
                eprintln!("Using the CPU instead, which is slower.");
                self.processor = Processor::Cpu;
                self.run(model, shape, inputs)
            }
            result => Ok(result?),
        }
    }
}

fn run_on(
    processor: Processor,
    environment: &Environment,
    model: &Path,
    shape: [usize; 4],
    inputs: &[Vec<f32>],
) -> ort::Result<Vec<Vec<f32>>> {
    // models that accept any size are faster when told which one to expect
    let [_, _, height, width] = shape.map(|side| side as i64);
    let mut builder = Session::builder(environment)?
        .with_dimension_override(HEIGHT, height)?
        .with_dimension_override(WIDTH, width)?;
    if processor == Processor::GraphicsCard {
        let card = WebGPU::default().build().error_on_failure();
        builder = builder.with_execution_providers([card])?;
    }
    // the session, and the memory it takes on the card, is gone when this ends
    let mut session = builder.commit_from_file(model)?;
    inputs
        .iter()
        .map(|input| {
            let input = TensorRef::from_array_view((shape, input.as_slice()))?;
            let outputs = session.run(ort::inputs![input])?;
            let (_, values) = outputs[0].try_extract_tensor::<f32>()?;
            Ok(values.to_vec())
        })
        .collect()
}

/// Many systems without a graphics card have a Vulkan driver that imitates
/// one, and it is far slower than using the CPU directly.
fn has_graphics_card() -> bool {
    if !cfg!(target_os = "linux") {
        return true; // only Linux lists the cards this way
    }
    fs::read_dir("/dev/dri").is_ok_and(|entries| {
        entries
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().starts_with("renderD"))
    })
}
