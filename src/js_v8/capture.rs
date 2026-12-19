use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub struct TimerEntry {
    pub callback: v8::Global<v8::Function>,
    pub arguments: Vec<v8::Global<v8::Value>>,
    pub deadline: Instant,
    pub interval: Option<Duration>,
}

pub struct WindowCapture {
    pub(super) messages: std::collections::VecDeque<super::runtime::messages::PostedMessage>,
    pub timers: BTreeMap<u32, TimerEntry>,
    pub animation_frames: BTreeMap<u32, v8::Global<v8::Function>>,
    pub next_timer_id: u32,
    pub next_raf_id: u32,
    pub time_origin: Instant,
    pub storage: Rc<RefCell<BTreeMap<String, String>>>,
    pub session: Rc<RefCell<BTreeMap<String, String>>>,
}

impl WindowCapture {
    pub fn new() -> Self {
        Self {
            messages: Default::default(),
            timers: BTreeMap::new(),
            animation_frames: BTreeMap::new(),
            next_timer_id: 1,
            next_raf_id: 1,
            time_origin: crate::clock::now(),
            storage: Rc::new(RefCell::new(BTreeMap::new())),
            session: Rc::new(RefCell::new(BTreeMap::new())),
        }
    }
}
