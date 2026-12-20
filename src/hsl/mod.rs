//! Kontula, platform 2. Only the timetable is persisted. Predictions and
//! positions have independent freshness limits and never delay the display.
mod realtime;
mod timetable;

use realtime::{Positions, Update, Updates};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::Path,
    thread::{self, JoinHandle},
    time::Duration,
};

const KONTULA: &str = "1473602";
const SCHEDULE: &str = "https://infopalvelut.storage.hsldev.com/gtfs/hsl.zip";
const UPDATES: &str = "https://realtime.hsl.fi/realtime/trip-updates/v2/hsl";
const POSITIONS: &str = "https://realtime.hsl.fi/realtime/vehicle-positions/v2/hsl";
const DAY: i64 = 86400;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
struct Key {
    day: String,
    route: String,
    start: String,
}

#[derive(Serialize, Deserialize)]
struct Trip {
    key: Key,
    destination: String,
    arrival: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct Timetable {
    saved: i64,
    trips: Vec<Trip>,
}

impl Timetable {
    fn read(path: &Path) -> Result<Self> {
        Ok(serde_json::from_slice(&fs::read(path)?)?)
    }

    fn write(&self, path: &Path) -> Result<()> {
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(&serde_json::to_vec(self)?)?;
        file.persist(path)?;
        Ok(())
    }
}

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

#[derive(Default)]
struct Download<T> {
    data: T,
    pending: Option<JoinHandle<Result<T>>>,
    due: i64,
    error: Option<String>,
}

impl<T: Send + 'static> Download<T> {
    fn receive(&mut self, now: i64) {
        if self.pending.as_ref().is_some_and(JoinHandle::is_finished) {
            match self.pending.take().unwrap().join().unwrap() {
                Ok(data) => {
                    self.data = data;
                    self.error = None;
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

pub struct Feed {
    agent: ureq::Agent,
    timetable: Download<Timetable>,
    updates: Download<Updates>,
    positions: Download<Positions>,
    passed: HashMap<Key, i64>,
    pub trains: Vec<Train>,
}

impl Default for Feed {
    fn default() -> Self {
        Self {
            agent: ureq::Agent::new_with_defaults(),
            timetable: Default::default(),
            updates: Default::default(),
            positions: Default::default(),
            passed: HashMap::new(),
            trains: Vec::new(),
        }
    }
}

impl Feed {
    pub fn new() -> Self {
        let mut feed = Self::default();
        if let Some(path) = cache_path()
            && let Ok(saved) = Timetable::read(&path)
        {
            feed.timetable.due = saved.saved + DAY;
            feed.timetable.data = saved;
        }
        feed
    }

    pub fn poll(&mut self, now: i64) {
        self.timetable.receive(now);
        self.updates.receive(now);
        self.positions.receive(now);

        let agent = self.agent.clone();
        self.timetable.request(now, DAY, move || {
            let bytes = download(&agent, SCHEDULE, 90)?;
            let times = Timetable {
                saved: now,
                trips: timetable::parse(&bytes)?,
            };
            if let Some(path) = cache_path()
                && let Err(e) = times.write(&path)
            {
                eprintln!("Could not save Kontula timetable: {e}");
            }
            Ok(times)
        });

        let trips = &self.timetable.data.trips;
        let first = trips.partition_point(|t| t.arrival < now - 3600);
        if trips.get(first).is_some_and(|t| t.arrival < now + 3600) {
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
        if self.timetable.data.trips.is_empty() {
            return if self.timetable.error.is_some() {
                "No timetable cached"
            } else {
                "Loading HSL timetable…"
            };
        }
        "No upcoming westbound service in the timetable"
    }

    fn next(&mut self, now: i64) -> (Vec<Train>, bool) {
        let updates = &self.updates.data;
        let fresh = (0..60).contains(&(now - updates.timestamp));
        let trips = &self.timetable.data.trips;
        let first = trips.partition_point(|t| t.arrival < now - 3600);
        // A train seen leaving must not reappear when it drops out of a feed.
        self.passed.retain(|_, arrival| *arrival >= now - 3600);
        let mut next = Vec::with_capacity(2);
        let mut near = false;
        for trip in trips[first..].iter().take_while(|t| t.arrival < now + DAY) {
            if self.passed.contains_key(&trip.key) {
                continue;
            }
            let update = updates.trips.get(&trip.key).filter(|_| fresh);
            let (mut arrival, mut departure) = match update {
                Some(Update::Cancelled) => continue,
                Some(Update::Passed) => {
                    self.passed.insert(trip.key.clone(), trip.arrival);
                    continue;
                }
                Some(&Update::Expected { arrival, departure }) => (arrival, departure),
                None => (trip.arrival, trip.arrival + 30),
            };
            let mut realtime = update.is_some();
            if arrival <= now + 45 {
                if let Some(pos) = self
                    .positions
                    .data
                    .get(&trip.key)
                    .filter(|p| (0..=10).contains(&(now - p.timestamp)))
                {
                    if pos.passed {
                        self.passed.insert(trip.key.clone(), trip.arrival);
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

fn cache_path() -> Option<std::path::PathBuf> {
    Some(
        dirs::cache_dir()?
            .join(env!("CARGO_PKG_NAME"))
            .join("kontula.json"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // The 19 December 2026 23:14 M1 TripUpdate captured by platform-display.
    const TRIP: &[u8] = b"\x0a\x06\x18\xcc\xe7\x9b\xd9\x06\x12\x3f\x1a\x3d\
        \x0a\x1e\x12\x0823:14:00\x1a\x0820261219\x20\x00\x2a\x0431M1\x30\x01\
        \x12\x1b\x12\x06\x10\xa4\xe8\x9b\xd9\x06\x1a\x06\x10\xb8\xe8\x9b\xd9\x06\x22\x071473602\x28\x00";

    fn example() -> Feed {
        let mut feed = Feed::default();
        feed.timetable.data.trips = vec![
            Trip {
                key: Key {
                    day: "20261219".into(),
                    route: "31M1".into(),
                    start: "23:14:00".into(),
                },
                destination: "Kivenlahti".into(),
                arrival: 1797714960,
            },
            Trip {
                key: Key {
                    day: "20261220".into(),
                    route: "31M2".into(),
                    start: "06:14:00".into(),
                },
                destination: "Tapiola".into(),
                arrival: 1797740160,
            },
        ];
        feed.updates.data = realtime::updates(TRIP).unwrap();
        feed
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
        let path = cache.path().join("kontula.json");
        feed.timetable.data.write(&path)?;
        let mut offline = Feed::default();
        offline.timetable.data = Timetable::read(&path)?;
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
        feed.positions.data = position(1, KONTULA)?;
        assert_eq!(feed.next(now).0[0].destination, "Kivenlahti");
        assert_eq!(feed.next(now + 11).0[0].destination, "Tapiola");
        let key = feed.timetable.data.trips[0].key.clone();
        feed.updates.data.trips.insert(
            key,
            Update::Expected {
                arrival: now - 20,
                departure: now + 20,
            },
        );
        feed.positions.data = position(2, "1454602")?;
        assert_eq!(feed.next(now).0[0].destination, "Tapiola");
        feed.positions.data.clear();
        assert_eq!(feed.next(now + 1).0[0].destination, "Tapiola");
        Ok(())
    }

    #[test]
    fn the_earliest_prediction_wins_and_cancelled_trips_are_skipped() {
        let mut feed = example();
        let key = feed.timetable.data.trips[0].key.clone();
        let following = feed.timetable.data.trips[1].key.clone();
        let now = 1797714892;
        feed.updates.data.trips.insert(
            following,
            Update::Expected {
                arrival: now + 77,
                departure: now + 97,
            },
        );
        let third = Key {
            start: "06:24:00".into(),
            ..feed.timetable.data.trips[1].key.clone()
        };
        feed.timetable.data.trips.push(Trip {
            key: third.clone(),
            destination: "Matinkylä".into(),
            arrival: 1797740760,
        });
        let destinations = |feed: &mut Feed| {
            feed.next(now)
                .0
                .into_iter()
                .map(|t| t.destination)
                .collect::<Vec<_>>()
        };
        assert_eq!(destinations(&mut feed), ["Tapiola", "Kivenlahti"]);
        feed.updates.data.trips.insert(key, Update::Cancelled);
        assert_eq!(destinations(&mut feed), ["Tapiola", "Matinkylä"]);
        feed.updates.data.trips.insert(third, Update::Passed);
        assert_eq!(destinations(&mut feed), ["Tapiola"]);
    }

    #[test]
    #[ignore = "downloads the complete HSL timetable and both real-time feeds"]
    fn hsl_feeds() -> Result<()> {
        let agent = ureq::Agent::new_with_defaults();
        let trips = timetable::parse(&download(&agent, SCHEDULE, 90)?)?;
        let updates = realtime::updates(&download(&agent, UPDATES, 5)?)?;
        let positions = realtime::positions(&download(&agent, POSITIONS, 3)?)?;
        let now = chrono::Utc::now().timestamp();
        let mut feed = Feed::default();
        feed.timetable.data.trips = trips;
        feed.updates.data = updates;
        feed.positions.data = positions;
        let trains = feed.next(now).0;
        eprintln!("{} trips, next {trains:?}", feed.timetable.data.trips.len());
        assert_eq!(trains.len(), 2);
        assert!(trains[0].arrival <= trains[1].arrival);
        assert!(trains.iter().all(|train| !train.destination.is_empty()));
        assert!((now - feed.updates.data.timestamp).abs() < 60);
        Ok(())
    }
}
