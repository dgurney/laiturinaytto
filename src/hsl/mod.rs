//! Helsinki metro. Only the timetable is persisted. Predictions and
//! positions have independent freshness limits and never delay the display.
mod platform;
#[cfg(not(target_arch = "wasm32"))]
mod realtime;
mod timetable;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::Feed;

pub use platform::{DEFAULT, PLATFORMS, Platform};
#[cfg(not(target_arch = "wasm32"))]
use realtime::{Positions, Update, Updates};
#[cfg(not(target_arch = "wasm32"))]
use std::{
    collections::HashMap,
    fs,
    thread::{self, JoinHandle},
    time::Duration,
};
#[cfg(not(target_arch = "wasm32"))]
use timetable::Timetable;

const SCHEDULE: &str = "https://infopalvelut.storage.hsldev.com/gtfs/hsl.zip";
#[cfg(not(target_arch = "wasm32"))]
const UPDATES: &str = "https://realtime.hsl.fi/realtime/trip-updates/v2/hsl";
#[cfg(not(target_arch = "wasm32"))]
const POSITIONS: &str = "https://realtime.hsl.fi/realtime/vehicle-positions/v2/hsl";
const DAY: i64 = 86400;
const DWELL_SECONDS: i64 = 30;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
struct Key {
    day: String,
    route: String,
    direction: u32,
    start: String,
}

struct Trip {
    #[cfg(not(target_arch = "wasm32"))]
    key: Key,
    destination: String,
    arrival: i64,
    #[cfg(not(target_arch = "wasm32"))]
    next_stop: u32,
}

#[cfg(not(target_arch = "wasm32"))]
fn download(agent: &ureq::Agent, url: &str, seconds: u64) -> Result<Vec<u8>> {
    Ok(agent
        .get(url)
        .config()
        .timeout_global(Some(Duration::from_secs(seconds)))
        .build()
        .call()?
        .body_mut()
        .with_config()
        .limit(if url == SCHEDULE { 256 << 20 } else { 32 << 20 })
        .read_to_vec()?)
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct Download<T> {
    data: T,
    pending: Option<JoinHandle<Result<T>>>,
    due: i64,
    error: Option<String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + 'static> Download<T> {
    fn receive(&mut self, now: i64) -> bool {
        if self.pending.as_ref().is_some_and(JoinHandle::is_finished) {
            match self.pending.take().unwrap().join().unwrap() {
                Ok(data) => {
                    self.data = data;
                    self.error = None;
                    return true;
                }
                Err(e) => {
                    let message = e.to_string();
                    if self.error.as_ref() != Some(&message) {
                        eprintln!("HSL: {message}");
                    }
                    self.error = Some(message);
                    self.due = self.due.min(now + 60);
                }
            }
        }
        false
    }

    fn request(
        &mut self,
        now: i64,
        interval: i64,
        load: impl FnOnce() -> Result<T> + Send + 'static,
    ) {
        if self.pending.is_none() && now >= self.due {
            self.due = now + interval;
            self.pending = Some(thread::spawn(load));
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Train {
    pub destination: String,
    pub arrival: i64,
    pub realtime: bool,
}

#[cfg(any(target_arch = "wasm32", test))]
fn scheduled(trips: &[Trip], now: i64) -> Vec<Train> {
    let first = trips.partition_point(|t| t.arrival + DWELL_SECONDS <= now);
    trips[first..]
        .iter()
        .take(2)
        .take_while(|t| t.arrival < now + DAY)
        .map(|t| Train {
            destination: t.destination.clone(),
            arrival: t.arrival,
            realtime: false,
        })
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
pub struct Feed {
    platform: Platform,
    agent: ureq::Agent,
    timetable: Download<Timetable>,
    trips: Vec<Trip>,
    updates: Download<Updates>,
    positions: Download<Positions>,
    passed: HashMap<u32, HashMap<Key, i64>>,
    pub trains: Vec<Train>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for Feed {
    fn default() -> Self {
        Self {
            platform: DEFAULT,
            agent: ureq::Agent::new_with_defaults(),
            timetable: Default::default(),
            trips: Vec::new(),
            updates: Default::default(),
            positions: Default::default(),
            passed: HashMap::new(),
            trains: Vec::new(),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Feed {
    pub fn new(platform: Platform) -> Self {
        let mut feed = Self {
            platform,
            ..Self::default()
        };
        if let Some(path) = cache_path()
            && let Ok(saved) = Timetable::read(&path)
        {
            feed.timetable.due = saved.saved + DAY;
            feed.trips = saved.trips(platform.id);
            feed.timetable.data = saved;
        }
        feed
    }

    pub fn platform(&self) -> Platform {
        self.platform
    }

    pub fn select(&mut self, platform: Platform) {
        self.platform = platform;
        self.trips = self.timetable.data.trips(platform.id);
        self.trains.clear();
    }

    pub fn poll(&mut self, now: i64) {
        if self.timetable.receive(now) {
            self.trips = self.timetable.data.trips(self.platform.id);
        }
        self.updates.receive(now);
        self.positions.receive(now);

        let agent = self.agent.clone();
        self.timetable.request(now, DAY, move || {
            let bytes = download(&agent, SCHEDULE, 90)?;
            let times = timetable::parse(&bytes, now)?;
            if let Some(path) = cache_path() {
                if let Err(e) = times.write(&path) {
                    eprintln!("Could not save metro timetable: {e}");
                } else {
                    let _ = fs::remove_file(path.with_file_name("kontula.json"));
                }
            }
            Ok(times)
        });

        if self
            .trips
            .get(self.first_upcoming(now))
            .is_some_and(|c| c.arrival < now + 3600)
        {
            let agent = self.agent.clone();
            self.updates.request(now, 15, move || {
                realtime::updates(&download(&agent, UPDATES, 5)?)
            });
        } else {
            self.updates.error = None;
        }
        let (trains, near) = self.next(now);
        self.trains = trains;
        if near {
            let agent = self.agent.clone();
            self.positions.request(now, 3, move || {
                realtime::positions(&download(&agent, POSITIONS, 3)?)
            });
        } else {
            self.positions.error = None;
        }
    }

    pub fn error(&self) -> Option<(&'static str, &str)> {
        [
            ("Timetable refresh", &self.timetable.error),
            ("Predictions", &self.updates.error),
            ("Positions", &self.positions.error),
        ]
        .into_iter()
        .find_map(|(source, error)| Some((source, error.as_deref()?)))
    }

    pub fn empty_status(&self) -> &str {
        if self.timetable.data.is_empty() {
            return if self.timetable.error.is_some() {
                "No timetable cached"
            } else {
                "Loading HSL timetable…"
            };
        }
        "No upcoming service at this platform"
    }

    fn first_upcoming(&self, now: i64) -> usize {
        self.trips.partition_point(|trip| trip.arrival < now - 3600)
    }

    fn next(&mut self, now: i64) -> (Vec<Train>, bool) {
        let updates = &self.updates.data;
        let fresh = (0..60).contains(&(now - updates.timestamp));
        let first = self.first_upcoming(now);
        // A train seen leaving must not reappear when it drops out of a feed.
        self.passed.retain(|_, stops| {
            stops.retain(|_, arrival| *arrival >= now - 3600);
            !stops.is_empty()
        });
        let passed = self.passed.entry(self.platform.id).or_default();
        let mut next = Vec::with_capacity(2);
        let mut near = false;
        for trip in self.trips[first..]
            .iter()
            .take_while(|t| t.arrival < now + DAY)
        {
            if passed.contains_key(&trip.key) {
                continue;
            }
            let update = updates
                .trips
                .get(&trip.key)
                .filter(|_| fresh)
                .and_then(|p| p.at(self.platform.id));
            let (mut arrival, mut departure) = match update {
                Some(Update::Cancelled) => continue,
                Some(Update::Passed) => {
                    passed.insert(trip.key.clone(), trip.arrival);
                    continue;
                }
                Some(&Update::Expected { arrival, departure }) => (arrival, departure),
                None => (trip.arrival, trip.arrival + DWELL_SECONDS),
            };
            let mut realtime = update.is_some();
            if arrival <= now + 45 {
                if let Some(pos) = self.positions.data.get(&trip.key).filter(|p| {
                    (0..=10).contains(&(now - p.timestamp))
                        && (p.stop == self.platform.id || p.stop == trip.next_stop)
                }) {
                    if pos.stop == trip.next_stop {
                        passed.insert(trip.key.clone(), trip.arrival);
                        continue;
                    }
                    realtime = true;
                    if pos.stopped {
                        arrival = arrival.min(now);
                    }
                    departure = departure.max(pos.timestamp + 10);
                }
                near |= departure >= now - 60;
            }
            if departure <= now {
                continue;
            }
            // Predictions can change the order of the scheduled calls.
            let index = next.partition_point(|t: &Train| t.arrival <= arrival);
            if index < 2 {
                next.truncate(1);
                next.insert(
                    index,
                    Train {
                        destination: trip.destination.clone(),
                        arrival,
                        realtime,
                    },
                );
            }
        }
        (next, near)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn cache_path() -> Option<std::path::PathBuf> {
    Some(
        dirs::cache_dir()?
            .join(env!("CARGO_PKG_NAME"))
            .join("metro.json"),
    )
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use realtime::Prediction;

    fn prediction(update: Update) -> Prediction {
        Prediction::Stops(vec![(DEFAULT.id, update)])
    }

    // The 19 December 2026 23:14 M1 TripUpdate captured by platform-display.
    const TRIP: &[u8] = b"\x0a\x06\x18\xcc\xe7\x9b\xd9\x06\x12\x3f\x1a\x3d\
        \x0a\x1e\x12\x0823:14:00\x1a\x0820261219\x20\x00\x2a\x0431M1\x30\x01\
        \x12\x1b\x12\x06\x10\xa4\xe8\x9b\xd9\x06\x1a\x06\x10\xb8\xe8\x9b\xd9\x06\x22\x071473602\x28\x00";

    fn example() -> Feed {
        let mut feed = Feed::default();
        feed.timetable.data = serde_json::from_value(serde_json::json!({
            "saved": 1797714892,
            "services": [
                {
                    "days": [{"date": "20261219", "start": 1797631200}],
                    "patterns": [{
                        "route": "31M1", "direction": 1, "start": "23:14:00",
                        "destination": "Kivenlahti",
                        "calls": [[1473602, 83760, 1454602], [1454602, 83880, 1453602]]
                    }]
                },
                {
                    "days": [{"date": "20261220", "start": 1797717600}],
                    "patterns": [{
                        "route": "31M2", "direction": 1, "start": "06:14:00",
                        "destination": "Tapiola",
                        "calls": [[1473602, 22560, 1454602]]
                    }]
                }
            ]
        }))
        .unwrap();
        feed.select(DEFAULT);
        feed.updates.data = realtime::updates(TRIP).unwrap();
        feed
    }

    #[test]
    fn scheduled_trains_match_desktop_without_predictions() {
        let mut feed = example();
        feed.updates = Download::default();
        let first = feed.trips[0].arrival;
        let second = feed.trips[1].arrival;
        for now in [
            first - DAY,
            second - DAY,
            first + 29,
            first + 30,
            second + 30,
        ] {
            let trains = scheduled(&feed.trips, now);
            assert_eq!(trains, feed.next(now).0);
        }
    }

    #[test]
    fn failed_refresh_keeps_the_cache_and_retries_in_a_minute() {
        let mut schedule = Download {
            data: 1,
            ..Default::default()
        };
        let receive = |job: &mut Download<i32>, now| {
            while job.pending.is_some() {
                job.receive(now);
                thread::yield_now();
            }
        };
        schedule.request(0, DAY, || Err("offline".into()));
        receive(&mut schedule, 5);
        assert_eq!(schedule.data, 1);
        assert_eq!(schedule.error.as_deref(), Some("offline"));
        schedule.request(64, DAY, || Ok(2));
        assert!(schedule.pending.is_none());
        schedule.request(65, DAY, || Ok(2));
        receive(&mut schedule, 70);
        assert_eq!(schedule.data, 2);
        assert!(schedule.error.is_none());
        assert_eq!(schedule.due, 65 + DAY);
    }

    #[test]
    fn refresh_uses_the_platform_selected_while_downloading() {
        let table = example().timetable.data;
        let mut feed = Feed::default();
        let now = table.saved;
        feed.updates.due = now + DAY;
        feed.positions.due = now + DAY;
        feed.timetable.request(now, DAY, move || Ok(table));
        feed.select("Myllypuro 2".parse().unwrap());
        while feed.timetable.pending.is_some() {
            feed.poll(now);
            thread::yield_now();
        }
        assert_eq!(feed.trains.len(), 1);
        assert_eq!(feed.trains[0].arrival, 1797715080);
        feed.select(DEFAULT);
        feed.poll(now);
        assert_eq!(feed.trains.len(), 2);
        assert_eq!(feed.trains[0].arrival, 1797714960);
    }

    #[test]
    fn replay_kontula_through_the_modem() {
        use crate::{live::Station, machine::Machine};
        let mut feed = example();
        let mut station = Station::new();
        let mut rom = Machine::boot();
        let now = feed.updates.data.timestamp;
        feed.timetable.due = now + DAY;
        feed.updates.due = now + DAY;
        feed.positions.due = now + DAY;

        feed.poll(now);
        station.update(0., now, &feed.trains);
        station.update(4.5, now + 4, &feed.trains);
        let lines = station.display().lines;
        assert_eq!(lines[0], rom.text(0, "    Kivenlahteen", '0', 'l'));
        assert_eq!(station.display().info, rom.departure(0, 1, 4).info);

        feed.poll(now + 29);
        station.update(24.5, now + 29, &feed.trains);
        station.update(2.1, now + 31, &feed.trains);
        assert_eq!(station.display().info, rom.departure(0, 0, 4).info);
        station.update(1.5, now + 32, &feed.trains);
        assert_eq!(station.display().lines, lines);
        assert_eq!(station.display().info, [0; 48]);

        feed.updates.data.timestamp = now + 99;
        feed.poll(now + 107);
        station.update(74.4, now + 107, &feed.trains);
        assert_eq!(station.display().lines, lines);
        feed.poll(now + 108);
        station.update(1., now + 108, &feed.trains);
        station.update(4., now + 112, &feed.trains);
        assert_eq!(
            station.display().lines[1],
            rom.text(1, "  Till Hagalund", '0', 'l')
        );
        assert_eq!(station.display().info, [0; 48]);
    }

    #[test]
    fn predictions_expire_and_the_timetable_survives_a_restart() -> Result<()> {
        let mut feed = example();
        let now = 1797714892;
        assert_eq!(
            feed.next(now),
            (
                vec![
                    Train {
                        destination: "Kivenlahti".into(),
                        arrival: 1797714980,
                        realtime: true,
                    },
                    Train {
                        destination: "Tapiola".into(),
                        arrival: 1797740160,
                        realtime: false,
                    }
                ],
                false
            )
        );
        assert!(feed.next(now + 43).1);
        let scheduled = feed.next(now + 60).0.remove(0);
        assert_eq!(scheduled.arrival, 1797714960);
        assert!(!scheduled.realtime);
        let cache = tempfile::tempdir()?;
        let path = cache.path().join("metro.json");
        feed.timetable.data.write(&path)?;
        let mut offline = Feed::default();
        offline.timetable.data = Timetable::read(&path)?;
        offline.select(DEFAULT);
        assert_eq!(offline.next(scheduled.arrival + 29).0[0], scheduled);
        assert_eq!(
            offline.next(scheduled.arrival + 30).0[0].destination,
            "Tapiola"
        );
        Ok(())
    }

    #[test]
    fn a_late_train_stays_until_its_position_moves_to_myllypuro() -> Result<()> {
        let mut feed = example();
        let now = 1797715001;
        feed.updates.data.timestamp = now - 4;
        let position = |status, stop: &str| {
            let mut bytes = b"\x12\x33\x22\x31\
                \x0a\x1e\x12\x0823:14:00\x1a\x0820261219\x20\x00\x2a\x0431M1\x30\x01\x20"
                .to_vec();
            bytes.push(status);
            bytes.extend(b"\x28\xb9\xe8\x9b\xd9\x06\x3a\x07");
            bytes.extend(stop.as_bytes());
            realtime::positions(&bytes)
        };
        feed.positions.data = position(1, "1473602")?;
        assert_eq!(feed.next(now).0[0].destination, "Kivenlahti");
        assert_eq!(feed.next(now + 11).0[0].destination, "Tapiola");
        let key = feed.trips[0].key.clone();
        feed.updates.data.trips.insert(
            key,
            prediction(Update::Expected {
                arrival: now - 20,
                departure: now + 20,
            }),
        );
        feed.positions.data = position(2, "1454602")?;
        assert_eq!(feed.next(now).0[0].destination, "Tapiola");
        feed.positions.data.clear();
        assert_eq!(feed.next(now + 1).0[0].destination, "Tapiola");
        Ok(())
    }

    #[test]
    fn switching_platforms_keeps_predictions_and_passed_trains_local() {
        let mut feed = example();
        let now = feed.updates.data.timestamp;
        let next: Platform = "Myllypuro 2".parse().unwrap();
        let key = feed.trips[0].key.clone();
        let stops = vec![
            (DEFAULT.id, Update::Passed),
            (
                next.id,
                Update::Expected {
                    arrival: now + 140,
                    departure: now + 160,
                },
            ),
        ];
        feed.updates
            .data
            .trips
            .insert(key, Prediction::Stops(stops));
        feed.trains = feed.next(now).0;
        assert_eq!(feed.trains[0].destination, "Tapiola");
        feed.select(next);
        assert!(feed.trains.is_empty());
        let train = feed.next(now).0.remove(0);
        assert_eq!(train.destination, "Kivenlahti");
        assert_eq!(train.arrival, now + 140);
        assert!(train.realtime);
        feed.updates.data.trips.clear();
        feed.select(DEFAULT);
        assert_eq!(feed.next(now).0[0].destination, "Tapiola");
    }

    #[test]
    fn the_earliest_prediction_wins_and_cancelled_trips_are_skipped() {
        let mut feed = example();
        let key = feed.trips[0].key.clone();
        let following = feed.trips[1].key.clone();
        let now = 1797714892;
        feed.updates.data.trips.insert(
            following,
            prediction(Update::Expected {
                arrival: now + 77,
                departure: now + 97,
            }),
        );
        let third = Key {
            start: "06:24:00".into(),
            ..feed.trips[1].key.clone()
        };
        feed.trips.push(Trip {
            key: third.clone(),
            destination: "Matinkylä".into(),
            arrival: 1797740760,
            next_stop: 1454602,
        });
        let destinations = |feed: &mut Feed| {
            feed.next(now)
                .0
                .into_iter()
                .map(|t| t.destination)
                .collect::<Vec<_>>()
        };
        assert_eq!(destinations(&mut feed), ["Tapiola", "Kivenlahti"]);
        feed.updates.data.trips.insert(key, Prediction::Cancelled);
        assert_eq!(destinations(&mut feed), ["Tapiola", "Matinkylä"]);
        feed.updates
            .data
            .trips
            .insert(third, prediction(Update::Passed));
        assert_eq!(destinations(&mut feed), ["Tapiola"]);
    }

    #[test]
    #[ignore = "downloads the complete HSL timetable and both real-time feeds"]
    fn hsl_feeds() -> Result<()> {
        let agent = ureq::Agent::new_with_defaults();
        let table = timetable::parse(
            &download(&agent, SCHEDULE, 90)?,
            chrono::Utc::now().timestamp(),
        )?;
        let updates = realtime::updates(&download(&agent, UPDATES, 5)?)?;
        let positions = realtime::positions(&download(&agent, POSITIONS, 3)?)?;
        let now = chrono::Utc::now().timestamp();
        assert_eq!(table.stops(), PLATFORMS.iter().map(|p| p.id).collect());
        let mut feed = Feed::default();
        feed.timetable.data = table;
        feed.updates.data = updates;
        feed.positions.data = positions;
        for &p in PLATFORMS {
            feed.select(p);
            assert!(
                feed.trips
                    .iter()
                    .all(|t| t.key.direction + 1 == u32::from(p.number)),
                "{p:?}"
            );
            let trains = feed.next(now).0;
            assert_eq!(trains.len(), 2, "{p:?}");
            assert!(trains[0].arrival <= trains[1].arrival);
            assert!(trains.iter().all(|train| !train.destination.is_empty()));
        }
        assert!((now - feed.updates.data.timestamp).abs() < 60);
        Ok(())
    }
}
