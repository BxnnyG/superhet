//! Band survey (ADR-0036, `docs/band-survey.md`): pure logic shared by the device daemon (hop
//! planning, detection), the worker (schedule, aggregation keys) and the API (classification
//! labels, validation). No I/O, no clocks; everything takes the time as an argument.

pub mod bandplan;
pub mod classify;
pub mod config;
pub mod detect;
pub mod plan;
pub mod probe;
pub mod report;
pub mod schedule;

pub use classify::{Classification, Evidence, Features, classify};
pub use config::{Config, Mode, Range, Settings};
pub use detect::{Accumulator, Detection, HopResult};
pub use plan::{Hop, HopState, plan_hops};
pub use report::{Phase, Report};
pub use schedule::{Schedule, Window};
