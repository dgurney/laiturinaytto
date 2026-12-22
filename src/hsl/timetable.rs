//! Cache recurring metro trips with their calendars. Expand only the selected platform.
#[cfg(not(target_arch = "wasm32"))]
use super::Key;
use super::{Result, Trip};
use chrono::{Datelike, NaiveDate};
use chrono_tz::Europe::Helsinki;
use csv::{ByteRecord, Reader};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap},
    io::{Cursor, Read},
};
#[cfg(not(target_arch = "wasm32"))]
use std::{fs, io::Write, path::Path};
use zip::ZipArchive;

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Timetable {
    pub saved: i64,
    services: Vec<Service>,
}

#[derive(Serialize, Deserialize)]
struct Service {
    days: Vec<Day>,
    patterns: Vec<Pattern>,
}

#[derive(Serialize, Deserialize)]
struct Day {
    date: String,
    start: i64,
}

#[derive(Hash, PartialEq, Eq, Serialize, Deserialize)]
struct Pattern {
    route: String,
    direction: u32,
    start: String,
    destination: String,
    // Stop ID, arrival in service seconds, and the next stop on this branch.
    calls: Vec<(u32, i64, u32)>,
}

impl Timetable {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read(path: &Path) -> Result<Self> {
        Ok(serde_json::from_slice(&fs::read(path)?)?)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn write(&self, path: &Path) -> Result<()> {
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(&serde_json::to_vec(self)?)?;
        file.persist(path)?;
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.services.is_empty()
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub fn stops(&self) -> BTreeSet<u32> {
        self.services
            .iter()
            .flat_map(|s| &s.patterns)
            .flat_map(|p| &p.calls)
            .map(|call| call.0)
            .collect()
    }

    pub fn trips(&self, stop: u32) -> Vec<Trip> {
        let mut trips = Vec::new();
        for service in &self.services {
            for pattern in &service.patterns {
                for &(id, arrival, _next_stop) in &pattern.calls {
                    if id != stop {
                        continue;
                    }
                    for day in &service.days {
                        trips.push(Trip {
                            #[cfg(not(target_arch = "wasm32"))]
                            key: Key {
                                day: day.date.clone(),
                                route: pattern.route.clone(),
                                direction: pattern.direction,
                                start: pattern.start.clone(),
                            },
                            destination: pattern.destination.clone(),
                            arrival: day.start + arrival,
                            #[cfg(not(target_arch = "wasm32"))]
                            next_stop: _next_stop,
                        });
                    }
                }
            }
        }
        trips.sort_unstable_by_key(|t| t.arrival);
        trips
    }
}

#[derive(Deserialize)]
struct Route {
    route_id: String,
    service_id: String,
    trip_id: String,
    trip_headsign: String,
    direction_id: u32,
    #[serde(skip)]
    stops: Vec<Stop>,
    #[serde(skip)]
    origin: Option<(u32, String)>,
}

struct Stop {
    sequence: u32,
    id: u32,
    arrival: i64,
    pickup: bool,
}

fn seconds(time: &str) -> Result<i64> {
    let mut parts = time.split(':');
    let mut part =
        || -> Result<i64> { Ok(parts.next().ok_or("Missing GTFS time field")?.parse()?) };
    Ok(part()? * 3600 + part()? * 60 + part()?)
}

// stop_times.txt exceeds 1 GB. Reuse a single row and retain only metro trips.
fn times(reader: impl Read, routes: &mut HashMap<Vec<u8>, Route>) -> Result<()> {
    let mut rows = Reader::from_reader(reader);
    let headers = rows.headers()?;
    let column = |name| {
        headers
            .iter()
            .position(|v| v == name)
            .ok_or("Missing stop_times column")
    };
    let trip = column("trip_id")?;
    let stop = column("stop_id")?;
    let sequence = column("stop_sequence")?;
    let arrival = column("arrival_time")?;
    let departure = column("departure_time")?;
    let pickup = column("pickup_type")?;
    let mut row = ByteRecord::new();
    while rows.read_byte_record(&mut row)? {
        let Some(route) = routes.get_mut(&row[trip]) else {
            continue;
        };
        let field = |i: usize| std::str::from_utf8(&row[i]);
        let sequence = field(sequence)?.parse()?;
        if route
            .origin
            .as_ref()
            .is_none_or(|(first, _)| sequence < *first)
        {
            route.origin = Some((sequence, field(departure)?.into()));
        }
        route.stops.push(Stop {
            sequence,
            id: field(stop)?.parse()?,
            arrival: seconds(field(arrival)?)?,
            pickup: &row[pickup] != b"1",
        });
    }
    Ok(())
}

type Calendar = HashMap<String, BTreeSet<NaiveDate>>;

fn date(s: &str) -> Result<NaiveDate> {
    Ok(NaiveDate::parse_from_str(s, "%Y%m%d")?)
}

fn calendar(regular: impl Read, exceptions: impl Read) -> Result<Calendar> {
    let mut services = Calendar::new();
    for row in Reader::from_reader(regular).records() {
        let row = row?;
        let end = date(row.get(9).ok_or("Missing calendar fields")?)?;
        let days = services.entry(row[0].to_owned()).or_default();
        let start = date(&row[8])?;
        for day in start.iter_days().take_while(|d| *d <= end) {
            if &row[1 + day.weekday().num_days_from_monday() as usize] == "1" {
                days.insert(day);
            }
        }
    }
    for row in Reader::from_reader(exceptions).deserialize::<(String, String, u8)>() {
        let (service, day, kind) = row?;
        let days = services.entry(service).or_default();
        let day = date(&day)?;
        if kind == 1 {
            days.insert(day);
        } else {
            days.remove(&day);
        }
    }
    Ok(services)
}

fn service_start(day: NaiveDate) -> i64 {
    // GTFS time is elapsed time from local noon minus 12 hours, even on DST Sundays.
    let noon = day.and_hms_opt(12, 0, 0).unwrap();
    noon.and_local_timezone(Helsinki).unwrap().timestamp() - 12 * 3600
}

pub fn parse(bytes: &[u8], saved: i64) -> Result<Timetable> {
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    let mut routes = HashMap::new();
    for row in Reader::from_reader(zip.by_name("trips.txt")?).deserialize::<Route>() {
        let route = row?;
        if route.route_id.starts_with("31M") {
            routes.insert(route.trip_id.as_bytes().to_vec(), route);
        }
    }
    times(zip.by_name("stop_times.txt")?, &mut routes)?;
    let mut exceptions = Vec::new();
    zip.by_name("calendar_dates.txt")?
        .read_to_end(&mut exceptions)?;
    let services = calendar(zip.by_name("calendar.txt")?, exceptions.as_slice())?;
    // HSL gives identical journeys different trip IDs on different service days.
    let mut patterns = HashMap::<Pattern, BTreeSet<NaiveDate>>::new();
    for mut route in routes.into_values() {
        let Some(days) = services
            .get(&route.service_id)
            .filter(|days| !days.is_empty())
        else {
            continue;
        };
        let Some((_, start)) = route.origin else {
            continue;
        };
        route.stops.sort_unstable_by_key(|s| s.sequence);
        let calls: Vec<_> = route
            .stops
            .windows(2)
            .filter(|pair| pair[0].pickup)
            .map(|pair| (pair[0].id, pair[0].arrival, pair[1].id))
            .collect();
        if calls.is_empty() {
            continue;
        }
        let pattern = Pattern {
            route: route.route_id,
            direction: route.direction_id,
            start,
            destination: route.trip_headsign,
            calls,
        };
        patterns.entry(pattern).or_default().extend(days);
    }
    if patterns.is_empty() {
        return Err("No metro service in HSL timetable".into());
    }
    let mut calendars = HashMap::<_, Vec<Pattern>>::new();
    for (pattern, days) in patterns {
        calendars.entry(days).or_default().push(pattern);
    }
    let services = calendars
        .into_iter()
        .map(|(days, patterns)| Service {
            days: days
                .into_iter()
                .map(|day| Day {
                    date: day.format("%Y%m%d").to_string(),
                    start: service_start(day),
                })
                .collect(),
            patterns,
        })
        .collect();
    Ok(Timetable { saved, services })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use zip::{ZipWriter, write::SimpleFileOptions};

    #[test]
    fn recurring_trips_keep_service_dates_and_origin_times_across_cache_reload() -> Result<()> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (file, rows) in [
            ("trips.txt", "route_id,service_id,trip_id,trip_headsign,direction_id
31M1,regular,west,\"Kivenlahti\",1
31M2,special,extra,Tapiola,1
31M2,regular,east,Mellunmäki,0
31M2,special,holiday,Mellunmäki,0
31M2,regular,terminates,Kontula,1
1234,regular,bus,Bus,1"),
            ("stop_times.txt", "\u{feff}trip_id,arrival_time,departure_time,stop_id,stop_sequence,pickup_type
west,24:58:50,24:59:00,1473604,1,0
west,25:03:00,25:03:00,1454602,3,1
west,25:01:00,25:01:00,1473602,2,0
extra,09:00:00,09:00:00,1473604,1,0
extra,09:02:00,09:02:00,1473602,2,0
extra,09:04:00,09:04:00,1454602,3,1
east,09:00:00,09:00:00,1454601,1,0
east,09:02:00,09:02:00,1473601,2,0
east,09:04:00,09:04:00,1473603,3,1
holiday,09:02:00,09:02:00,1473601,2,0
holiday,09:00:00,09:00:00,1454601,1,0
holiday,09:04:00,09:04:00,1473603,3,1
terminates,09:28:00,09:28:00,1473604,1,0
terminates,09:30:00,09:30:00,1473602,2,1
bus,09:30:00,09:30:00,1473602,1,0
bus,09:32:00,09:32:00,1454602,2,1"),
            ("calendar.txt", "service_id,monday,tuesday,wednesday,thursday,friday,saturday,sunday,start_date,end_date
regular,1,1,1,1,1,0,0,20261231,20270103"),
            ("calendar_dates.txt", "service_id,date,exception_type
regular,20270101,2
special,20270101,1"),
        ] {
            zip.start_file(file, SimpleFileOptions::default())?;
            zip.write_all(rows.as_bytes())?;
        }
        let table = parse(&zip.finish()?.into_inner(), 0)?;
        let cache = tempfile::tempdir()?;
        let path = cache.path().join("metro.json");
        table.write(&path)?;
        let table = Timetable::read(&path)?;
        let east = table.trips(1473601);
        assert_eq!(
            table
                .services
                .iter()
                .map(|s| s.patterns.len())
                .sum::<usize>(),
            4
        );
        assert_eq!(east.len(), 2);
        assert_eq!(east[0].key.day, "20261231");
        assert_eq!(east[1].key.day, "20270101");
        assert_eq!(east[1].key.start, "09:00:00");
        assert_eq!(east[0].next_stop, 1473603);
        assert_eq!(east[0].key.direction, 0);
        assert_eq!(east[0].destination, "Mellunmäki");
        assert!(table.trips(1473603).is_empty());
        assert_eq!(table.trips(1473604).len(), 3);
        let trips = table.trips(1473602);
        assert_eq!(trips[0].next_stop, 1454602);
        assert_eq!(trips.len(), 2);
        assert_eq!(trips[0].destination, "Kivenlahti");
        assert_eq!(trips[0].key.day, "20261231");
        assert_eq!(trips[0].key.start, "24:59:00");
        assert_eq!(
            trips[0].arrival,
            "2027-01-01T01:01:00+02:00"
                .parse::<chrono::DateTime<chrono::Utc>>()?
                .timestamp()
        );
        assert_eq!(trips[1].key.day, "20270101");
        assert_eq!(trips[1].destination, "Tapiola");
        Ok(())
    }

    #[test]
    fn service_seconds_use_the_helsinki_noon_offset() -> Result<()> {
        for (day, offset) in [("20260329", 3), ("20261025", 2)] {
            let day = date(day)?;
            assert_eq!(
                service_start(day),
                day.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp() - offset * 3600
            );
        }
        Ok(())
    }
}
