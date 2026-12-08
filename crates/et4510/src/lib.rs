//! `et4510` — driver, protocol model, simulator and async service for the
//! East Tester ET4501/4502/4510 LCR meter family.
//!
//! # Layers
//!
//! ```text
//! CLI / MCP server / GUI  ──►  service::DeviceHandle  (async, one actor thread)
//!                                   │
//!                                   ├─► device::Et4510     (typed SCPI methods)
//!                                   │        │
//!                                   │        └─► transport::Transport
//!                                   │              serial: | tcp:// | ssh:// | sim:
//!                                   └─► model::{Reading, Status, SweepResult}
//! ```
//!
//! # Quick start
//!
//! ```no_run
//! use et4510::Et4510;
//!
//! let mut meter = Et4510::open("serial:/dev/ttyACM0").unwrap();
//! let settings = et4510::Settings::default();
//! let reading = meter.reading(&settings).unwrap();
//! println!("{}", reading.formatted);
//! ```

pub mod device;
pub mod error;
pub mod model;
pub mod protocol;
pub mod service;
pub mod sim;
pub mod sweep;
pub mod transport;

pub use device::{DEFAULT_TIMEOUT, Et4510, RawExchange, RawReply, fmt_num};
pub use error::{Error, Result};
pub use model::{
    COMMAND_DOCS, Capabilities, CommandDoc, ComparatorState, DeviceInfo, DisplayReadout, Limits,
    ListPoint, MinMax, Quantity, RawReading, Reading, ReadingMode, Settings, SettingsPatch, Status,
    SweepPoint, SweepRequest, SweepResult, now_unix,
};
pub use protocol::{
    Aperture, BeepTone, ComparatorBin, ComparatorChannel, DisplayPage, Equivalent, ListMode,
    MainParameter, MaxMinAvg, SecondaryParameter, StartMode, TriggerSource, limits,
};
pub use service::{DeviceHandle, DeviceService, Event, ServiceOptions, SharedState, run_sweep};
pub use sweep as sweep_engine;
pub use transport::{
    DEFAULT_SSH_DEVICE, HttpTransport, SerialTransport, SshTransport, TcpTransport, Transport,
    TransportSpec,
};
