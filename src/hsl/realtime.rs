//! HSL GTFS Realtime. Decode just the fields we use with prost, without
//! requiring protoc at build time or allocating the rest of the regional feed.
use super::{KONTULA, Key, Result};
use prost::Message;
use std::collections::HashMap;

const MYLLYPURO: &str = "1454602";

#[derive(Message)]
struct Feed {
    #[prost(message, required, tag = "1")]
    header: Header,
    #[prost(message, repeated, tag = "2")]
    entities: Vec<Entity>,
}

#[derive(Message)]
struct Header {
    #[prost(uint64, tag = "3")]
    timestamp: u64,
}

#[derive(Message)]
struct Entity {
    #[prost(message, optional, tag = "3")]
    update: Option<TripUpdate>,
    #[prost(message, optional, tag = "4")]
    vehicle: Option<Vehicle>,
}

#[derive(Message)]
struct Descriptor {
    #[prost(string, tag = "2")]
    start: String,
    #[prost(string, tag = "3")]
    day: String,
    #[prost(int32, tag = "4")]
    relationship: i32,
    #[prost(string, tag = "5")]
    route: String,
    #[prost(uint32, tag = "6")]
    direction: u32,
}

impl Descriptor {
    fn westbound(self) -> Option<Key> {
        (self.direction == 1 && self.route.starts_with("31M")).then_some(Key {
            day: self.day,
            route: self.route,
            start: self.start,
        })
    }
}

#[derive(Message)]
struct TripUpdate {
    #[prost(message, required, tag = "1")]
    trip: Descriptor,
    #[prost(message, repeated, tag = "2")]
    stops: Vec<Stop>,
}

#[derive(Message)]
struct Stop {
    #[prost(message, optional, tag = "2")]
    arrival: Option<Event>,
    #[prost(message, optional, tag = "3")]
    departure: Option<Event>,
    #[prost(string, tag = "4")]
    id: String,
    #[prost(int32, tag = "5")]
    relationship: i32,
}

#[derive(Message)]
struct Event {
    #[prost(int64, optional, tag = "2")]
    time: Option<i64>,
    #[prost(int32, optional, tag = "3")]
    uncertainty: Option<i32>,
}

#[derive(Message)]
struct Vehicle {
    #[prost(message, required, tag = "1")]
    trip: Descriptor,
    #[prost(int32, tag = "4")]
    status: i32,
    #[prost(uint64, tag = "5")]
    timestamp: u64,
    #[prost(string, tag = "7")]
    stop: String,
}

#[derive(Debug, PartialEq)]
pub enum Update {
    Cancelled,
    Passed,
    Expected { arrival: i64, departure: i64 },
}

#[derive(Default)]
pub struct Updates {
    pub timestamp: i64,
    pub trips: HashMap<Key, Update>,
}

pub fn updates(bytes: &[u8]) -> Result<Updates> {
    let feed = Feed::decode(bytes)?;
    let mut trips = HashMap::new();
    for update in feed.entities.into_iter().filter_map(|e| e.update) {
        let cancelled = update.trip.relationship == 3;
        let Some(key) = update.trip.westbound() else {
            continue;
        };
        if cancelled {
            trips.insert(key, Update::Cancelled);
            continue;
        }
        let Some(stop) = update.stops.into_iter().find(|s| s.id == KONTULA) else {
            continue;
        };
        let departure = stop.departure.unwrap_or_default();
        let status = if stop.relationship == 1 {
            Update::Cancelled
        } else if departure.uncertainty == Some(0) {
            // HSL marks a measured departure with explicit zero uncertainty.
            Update::Passed
        } else if let Some(arrival) = stop.arrival.and_then(|e| e.time).or(departure.time) {
            Update::Expected {
                arrival,
                departure: departure.time.unwrap_or(arrival + 30),
            }
        } else {
            continue;
        };
        trips.insert(key, status);
    }
    Ok(Updates {
        timestamp: feed.header.timestamp as i64,
        trips,
    })
}

pub struct Position {
    pub timestamp: i64,
    pub passed: bool,
    pub stopped: bool,
}

pub type Positions = HashMap<Key, Position>;

pub fn positions(bytes: &[u8]) -> Result<Positions> {
    let feed = Feed::decode(bytes)?;
    let mut positions = HashMap::new();
    for v in feed.entities.into_iter().filter_map(|e| e.vehicle) {
        if matches!(v.stop.as_str(), KONTULA | MYLLYPURO)
            && let Some(key) = v.trip.westbound()
        {
            positions.insert(
                key,
                Position {
                    timestamp: v.timestamp as i64,
                    passed: v.stop == MYLLYPURO,
                    stopped: v.status == 1,
                },
            );
        }
    }
    Ok(positions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_skipped_and_measured_departures_are_distinct() -> Result<()> {
        let mut feed = Feed::default();
        for (start, direction, relationship, skipped, uncertainty) in [
            ("12:00:00", 1, 3, 0, None),
            ("12:05:00", 1, 0, 1, None),
            ("12:10:00", 1, 0, 0, Some(0)),
            ("12:15:00", 0, 3, 0, None),
        ] {
            feed.entities.push(Entity {
                update: Some(TripUpdate {
                    trip: Descriptor {
                        day: "20261220".into(),
                        route: "31M2".into(),
                        start: start.into(),
                        direction,
                        relationship,
                    },
                    stops: vec![Stop {
                        id: KONTULA.into(),
                        relationship: skipped,
                        departure: Some(Event {
                            uncertainty,
                            time: None,
                        }),
                        ..Default::default()
                    }],
                }),
                vehicle: None,
            });
        }
        let result = updates(&feed.encode_to_vec())?.trips;
        assert_eq!(result.len(), 3);
        for (key, update) in result {
            assert_eq!(
                update,
                if key.start == "12:10:00" {
                    Update::Passed
                } else {
                    Update::Cancelled
                }
            );
        }
        Ok(())
    }
}
