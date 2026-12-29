//! Runs AI models, on the graphics card when possible.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use anyhow::{Result, anyhow};
use ort::environment::Environment;
use ort::ep::webgpu::BufferCacheMode;
use ort::ep::{ArbitrarilyConfigurableExecutionProvider, ExecutionProviderDispatch, WebGPU};
use ort::logging::LogLevel;
use ort::memory::DeviceType;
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

/// What all the models share. ONNX Runtime allows only one per program.
static ENVIRONMENT: LazyLock<ort::Result<Environment>> = LazyLock::new(|| {
    let environment = ort::init().with_telemetry(false).build()?;
    environment.set_log_level(LogLevel::Fatal); // errors are reported here
    Ok(environment)
});

pub struct Engine {
    environment: &'static Environment,
    processor: Processor,
    refused: Vec<PathBuf>, // the models that the graphics card could not run
    report: Report,
}

impl Engine {
    pub fn start(preferred: Processor, report: Report) -> Result<Self> {
        let mut engine = Self {
            environment: environment()?,
            processor: Processor::Cpu,
            refused: Vec::new(),
            report,
        };
        engine.use_processor(preferred);
        Ok(engine)
    }

    /// Changes where the next models run. Every model has a new chance.
    pub fn use_processor(&mut self, preferred: Processor) {
        self.refused.clear();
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
        let mut processor = self.processor;
        if self.refused.contains(&path) {
            processor = Processor::Cpu;
        }
        let session = match self.open(&path, shape, processor) {
            Err(error) if processor == Processor::GraphicsCard => {
                self.refuse(&path, &error);
                processor = Processor::Cpu;
                self.open(&path, shape, processor)?
            }
            result => result?,
        };
        Ok(LoadedModel {
            engine: self,
            session,
            processor,
            path,
            shape,
        })
    }

    fn open(&self, model: &Path, shape: [usize; 4], processor: Processor) -> ort::Result<Session> {
        // models that accept any size are faster when told which one to expect
        let [_, _, height, width] = shape.map(|side| side as i64);
        let mut builder = Session::builder(self.environment)?
            .with_dimension_override(HEIGHT, height)?
            .with_dimension_override(WIDTH, width)?;
        if processor == Processor::GraphicsCard {
            builder = builder.with_execution_providers([graphics_card()])?;
        }
        builder.commit_from_file(model)
    }

    /// Remembers that the graphics card cannot run a model, almost always
    /// because its memory is too small. The other models may still fit.
    fn refuse(&mut self, model: &Path, error: &ort::Error) {
        let name = model.file_stem().unwrap_or_default().to_string_lossy();
        eprintln!("The graphics card could not run {name}: {error}");
        eprintln!("Using the CPU for this model, which is slower.");
        self.refused.push(model.to_path_buf());
    }
}

/// A model ready to run. Its memory is freed when this goes away.
pub struct LoadedModel<'e> {
    engine: &'e mut Engine,
    session: Session,
    processor: Processor,
    path: PathBuf,
    shape: [usize; 4],
}

impl LoadedModel<'_> {
    /// Runs the model and returns its first output.
    ///
    /// If the graphics card fails, the CPU takes over. A card without enough
    /// memory always fails with an error, never with a wrong answer.
    pub fn run(&mut self, input: &[f32]) -> Result<Vec<f32>> {
        match infer(&mut self.session, self.shape, input) {
            Err(error) if self.processor == Processor::GraphicsCard => {
                self.engine.refuse(&self.path, &error);
                self.processor = Processor::Cpu;
                self.session = self.engine.open(&self.path, self.shape, self.processor)?;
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

fn environment() -> Result<&'static Environment> {
    ENVIRONMENT.as_ref().map_err(|error| anyhow!("{error}"))
}

/// Many systems without a graphics card have a driver that imitates one, and it
/// is far slower than using the CPU directly.
pub fn has_graphics_card() -> bool {
    if cfg!(target_os = "linux") {
        // the list below also has cards that only show the image on the screen
        return fs::read_dir("/dev/dri").is_ok_and(|entries| {
            entries
                .flatten()
                .any(|entry| entry.file_name().to_string_lossy().starts_with("renderD"))
        });
    }
    environment().is_ok_and(|environment| {
        environment
            .devices()
            .any(|device| device.hardware_device().ty() == DeviceType::GPU)
    })
}
