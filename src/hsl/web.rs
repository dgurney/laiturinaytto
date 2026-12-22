//! Download and filter the regional GTFS archive off the UI thread.
use super::{
    DAY, Platform, SCHEDULE, Train, Trip, scheduled,
    timetable::{self, Timetable},
};
use eframe::web::storage::{local_storage_get, local_storage_set};
use std::{cell::Cell, rc::Rc};
use wasm_bindgen::prelude::*;
use web_sys::{ErrorEvent, Event, MessageEvent, Worker, WorkerOptions, WorkerType};

const CACHE: &str = "laiturinaytto.metro";

#[wasm_bindgen]
pub fn parse_timetable(bytes: &[u8]) -> Result<String, JsError> {
    let table = timetable::parse(bytes, chrono::Utc::now().timestamp())
        .map_err(|e| JsError::new(&e.to_string()))?;
    Ok(serde_json::to_string(&table)?)
}

struct Request {
    worker: Worker,
    result: Rc<Cell<Option<Result<String, String>>>>,
    _message: Closure<dyn FnMut(MessageEvent)>,
    _error: Closure<dyn FnMut(Event)>,
}

impl Request {
    fn start() -> Result<Self, JsValue> {
        let options = WorkerOptions::new();
        options.set_type(WorkerType::Module);
        let worker = Worker::new_with_options("./timetable.js", &options)?;
        let result = Rc::new(Cell::new(None));
        let done = result.clone();
        let message = Closure::new(move |event: MessageEvent| {
            let data = event.data();
            done.set(Some(data.as_string().ok_or_else(|| format!("{data:?}"))));
        });
        let failed = result.clone();
        let error = Closure::new(move |event: Event| {
            event.prevent_default();
            // A worker script that failed to load only dispatches a plain Event.
            let message = event
                .dyn_ref::<ErrorEvent>()
                .map(ErrorEvent::message)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Could not load the timetable worker".into());
            failed.set(Some(Err(message)));
        });
        worker.set_onmessage(Some(message.as_ref().unchecked_ref()));
        worker.set_onerror(Some(error.as_ref().unchecked_ref()));
        let request = Self {
            worker,
            result,
            _message: message,
            _error: error,
        };
        request.worker.post_message(&SCHEDULE.into())?;
        Ok(request)
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        self.worker.set_onmessage(None);
        self.worker.set_onerror(None);
        self.worker.terminate();
    }
}

pub struct Feed {
    platform: Platform,
    timetable: Timetable,
    trips: Vec<Trip>,
    pub trains: Vec<Train>,
    pending: Option<Request>,
    due: i64,
    error: Option<String>,
}

impl Feed {
    pub fn new(platform: Platform) -> Self {
        let timetable: Timetable = local_storage_get(CACHE)
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        Self {
            platform,
            trips: timetable.trips(platform.id),
            due: timetable.saved + DAY,
            timetable,
            trains: Vec::new(),
            pending: None,
            error: None,
        }
    }

    pub fn platform(&self) -> Platform {
        self.platform
    }

    pub fn select(&mut self, platform: Platform) {
        self.platform = platform;
        self.trips = self.timetable.trips(platform.id);
        self.trains.clear();
    }

    fn failed(&mut self, now: i64, error: String) {
        self.error = Some(error);
        self.due = now + 60;
    }

    pub fn poll(&mut self, now: i64) {
        if let Some(result) = self.pending.as_ref().and_then(|r| r.result.take()) {
            self.pending = None;
            let timetable = result.and_then(|json| {
                let table = serde_json::from_str(&json).map_err(|e| e.to_string())?;
                local_storage_set(CACHE, &json);
                Ok(table)
            });
            match timetable {
                Ok(table) => {
                    self.timetable = table;
                    self.due = self.timetable.saved + DAY;
                    self.error = None;
                    self.select(self.platform);
                }
                Err(error) => self.failed(now, error),
            }
        }
        if self.pending.is_none() && now >= self.due {
            match Request::start() {
                Ok(request) => self.pending = Some(request),
                Err(error) => self.failed(now, format!("{error:?}")),
            }
        }
        self.trains = scheduled(&self.trips, now);
    }

    pub fn error(&self) -> Option<(&'static str, &str)> {
        self.error
            .as_deref()
            .map(|message| ("Timetable refresh", message))
    }

    pub fn empty_status(&self) -> &str {
        if !self.timetable.is_empty() {
            "No upcoming service at this platform"
        } else if self.error.is_some() {
            "No timetable cached"
        } else {
            "Loading HSL timetable…"
        }
    }
}
