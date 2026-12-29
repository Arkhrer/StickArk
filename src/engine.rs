//! Runs AI models, on the graphics card when possible.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use ort::environment::Environment;
use ort::ep::webgpu::BufferCacheMode;
use ort::ep::{ArbitrarilyConfigurableExecutionProvider, ExecutionProviderDispatch, WebGPU};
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

/// Tells the person how a slow task is going: its name, how many steps are
/// done and how many there are. An error here interrupts the task.
pub type Report = Arc<dyn Fn(&str, usize, usize) -> Result<()> + Send + Sync>;

pub struct Engine {
    environment: Environment, // ONNX Runtime allows only one per program
    processor: Processor,
    report: Report,
}

impl Engine {
    pub fn start(preferred: Processor, report: Report) -> Result<Self> {
        let environment = ort::init().with_telemetry(false).build()?;
        environment.set_log_level(LogLevel::Fatal); // errors are reported here

        let mut engine = Self {
            environment,
            processor: Processor::Cpu,
            report,
        };
        engine.use_processor(preferred);
        Ok(engine)
    }

    /// Changes where the next models run.
    pub fn use_processor(&mut self, preferred: Processor) {
        self.processor = preferred;
        if preferred == Processor::GraphicsCard && !has_graphics_card() {
            eprintln!("No graphics card found; using the CPU, which is slower.");
            self.processor = Processor::Cpu;
        }
    }

    /// Loads a model to be used any number of times with inputs of one size:
    /// images, channels, height, width.
    ///
    /// While the model is in use nobody else can use the engine, so there is
    /// never more than one model in the memory of the graphics card.
    pub fn load(&mut self, model: &Model, shape: [usize; 4]) -> Result<LoadedModel<'_>> {
        let path = model.path(&self.report)?;
        let session = match self.open(&path, shape) {
            Err(error) if self.processor == Processor::GraphicsCard => {
                self.leave_graphics_card(&error);
                self.open(&path, shape)?
            }
            result => result?,
        };
        Ok(LoadedModel {
            engine: self,
            session,
            path,
            shape,
        })
    }

    fn open(&self, model: &Path, shape: [usize; 4]) -> ort::Result<Session> {
        // models that accept any size are faster when told which one to expect
        let [_, _, height, width] = shape.map(|side| side as i64);
        let mut builder = Session::builder(&self.environment)?
            .with_dimension_override(HEIGHT, height)?
            .with_dimension_override(WIDTH, width)?;
        if self.processor == Processor::GraphicsCard {
            builder = builder.with_execution_providers([graphics_card()])?;
        }
        builder.commit_from_file(model)
    }

    fn leave_graphics_card(&mut self, error: &ort::Error) {
        eprintln!("The graphics card could not run the model: {error}");
        eprintln!("Using the CPU from now on, which is slower.");
        self.processor = Processor::Cpu;
    }
}

/// A model ready to run. Its memory is freed when this goes away.
pub struct LoadedModel<'e> {
    engine: &'e mut Engine,
    session: Session,
    path: PathBuf,
    shape: [usize; 4],
}

impl LoadedModel<'_> {
    /// Runs the model and returns its first output.
    ///
    /// If the graphics card fails, the CPU takes over.
    pub fn run(&mut self, input: &[f32]) -> Result<Vec<f32>> {
        match infer(&mut self.session, self.shape, input) {
            Err(error) if self.engine.processor == Processor::GraphicsCard => {
                self.engine.leave_graphics_card(&error);
                self.session = self.engine.open(&self.path, self.shape)?;
                Ok(infer(&mut self.session, self.shape, input)?)
            }
            result => Ok(result?),
        }
    }

    pub fn report(&self, task: &str, done: usize, total: usize) -> Result<()> {
        (self.engine.report)(task, done, total)
    }
}

/// How the models use the graphics card: with as little of its memory as
/// possible. Together, the two options save from a third to almost half of it,
/// and take only 3% longer.
fn graphics_card() -> ExecutionProviderDispatch {
    WebGPU::default()
        // memory that is no longer needed goes back at once, not to a reserve
        .with_storage_buffer_cache_mode(BufferCacheMode::Disabled)
        // the card receives one step at a time; what waits in line holds memory
        .with_arbitrary_config("maxNumPendingDispatches", 1)
        .build()
        .error_on_failure()
}

fn infer(session: &mut Session, shape: [usize; 4], input: &[f32]) -> ort::Result<Vec<f32>> {
    let input = TensorRef::from_array_view((shape, input))?;
    let outputs = session.run(ort::inputs![input])?;
    let (_, values) = outputs[0].try_extract_tensor::<f32>()?;
    Ok(values.to_vec())
}

/// Many systems without a graphics card have a Vulkan driver that imitates
/// one, and it is far slower than using the CPU directly.
pub fn has_graphics_card() -> bool {
    if !cfg!(target_os = "linux") {
        return true; // only Linux lists the cards this way
    }
    fs::read_dir("/dev/dri").is_ok_and(|entries| {
        entries
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().starts_with("renderD"))
    })
}
