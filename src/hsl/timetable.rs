//! Reduce the HSL GTFS archive to dated westbound calls at Kontula.
use super::{KONTULA, Key, Result, Trip};
use chrono::{Datelike, NaiveDate};
use chrono_tz::Europe::Helsinki;
use csv::{ByteRecord, Reader};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    io::{Cursor, Read},
};
use zip::ZipArchive;

const MELLUNMAKI: &str = "1473604";

#[derive(Deserialize)]
struct Route {
    route_id: String,
    service_id: String,
    trip_id: String,
    trip_headsign: String,
    direction_id: u8,
}

#[derive(Default)]
struct Times {
    start: String,
    arrival: Option<i64>,
}

fn seconds(time: &str) -> Result<i64> {
    let mut parts = time.split(':');
    let mut part =
        || -> Result<i64> { Ok(parts.next().ok_or("Missing GTFS time field")?.parse()?) };
    Ok(part()? * 3600 + part()? * 60 + part()?)
}

// stop_times.txt alone exceeds 1 GB. Reuse a single row and allocate strings
// only for Mellunmäki and Kontula. Trip IDs are opaque and change daily.
fn times(reader: impl Read) -> Result<HashMap<String, Times>> {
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
    let mut result = HashMap::<String, Times>::new();
    let mut row = ByteRecord::new();
    while rows.read_byte_record(&mut row)? {
        let kontula = &row[stop] == KONTULA.as_bytes();
        if !kontula && &row[stop] != MELLUNMAKI.as_bytes() {
            continue;
        }
        let field = |i: usize| std::str::from_utf8(&row[i]);
        if &row[sequence] == b"1" {
            result.entry(field(trip)?.into()).or_default().start = field(departure)?.into();
        }
        if kontula && &row[pickup] != b"1" {
            result.entry(field(trip)?.into()).or_default().arrival =
                Some(seconds(field(arrival)?)?);
        }
    }
    Ok(result)
}

type Calendar = HashMap<String, HashSet<NaiveDate>>;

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

pub fn parse(bytes: &[u8]) -> Result<Vec<Trip>> {
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    let stops = times(zip.by_name("stop_times.txt")?)?;
    let mut exceptions = Vec::new();
    zip.by_name("calendar_dates.txt")?
        .read_to_end(&mut exceptions)?;
    let services = calendar(zip.by_name("calendar.txt")?, exceptions.as_slice())?;
    let mut trips = Vec::new();
    let mut routes = Reader::from_reader(zip.by_name("trips.txt")?);
    for route in routes.deserialize::<Route>() {
        let route = route?;
        if route.direction_id != 1 || !route.route_id.starts_with("31M") {
            continue;
        }
        let Some(Times {
            start,
            arrival: Some(arrival),
        }) = stops.get(&route.trip_id)
        else {
            continue;
        };
        let Some(days) = services.get(&route.service_id) else {
            continue;
        };
        for &day in days {
            trips.push(Trip {
                key: Key {
                    day: day.format("%Y%m%d").to_string(),
                    route: route.route_id.clone(),
                    start: start.clone(),
                },
                arrival: service_start(day) + arrival,
                destination: route.trip_headsign.clone(),
            });
        }
    }
    if trips.is_empty() {
        return Err("No westbound Kontula service in HSL timetable".into());
    }
    trips.sort_unstable_by_key(|trip| trip.arrival);
    Ok(trips)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::{ZipWriter, write::SimpleFileOptions};

    #[test]
    fn westbound_calls_follow_exceptions_and_the_origin_service_day() -> Result<()> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (file, rows) in [
            ("trips.txt", "route_id,service_id,trip_id,trip_headsign,direction_id
31M1,regular,west,\"Kivenlahti\",1
31M2,special,extra,Tapiola,1
31M2,regular,east,Mellunmäki,0
31M1,regular,other,Vuosaari,1
31M2,regular,terminates,Kontula,1
1234,regular,bus,Bus,1"),
            ("stop_times.txt", "\u{feff}trip_id,arrival_time,departure_time,stop_id,stop_sequence,pickup_type
west,24:58:50,24:59:00,1473604,1,0
west,25:01:00,25:01:00,1473602,2,0
extra,09:00:00,09:00:00,1473604,1,0
extra,09:02:00,09:02:00,1473602,2,0
east,09:30:00,09:30:00,1473602,2,0
other,09:30:00,09:30:00,1473601,2,0
terminates,09:30:00,09:30:00,1473602,2,1
bus,09:30:00,09:30:00,1473602,2,0"),
            ("calendar.txt", "service_id,monday,tuesday,wednesday,thursday,friday,saturday,sunday,start_date,end_date
regular,1,1,1,1,1,0,0,20261231,20270103"),
            ("calendar_dates.txt", "service_id,date,exception_type
regular,20270101,2
special,20270101,1"),
        ] {
            zip.start_file(file, SimpleFileOptions::default())?;
            zip.write_all(rows.as_bytes())?;
        }
        let trips = parse(&zip.finish()?.into_inner())?;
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
