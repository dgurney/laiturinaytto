//! HSL GTFS Realtime. Decode just the fields we use with prost, without
//! requiring protoc at build time or allocating the rest of the regional feed.
use super::{Key, Result};
use prost::Message;
use std::collections::HashMap;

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
    fn metro(self) -> Option<Key> {
        self.route.starts_with("31M").then_some(Key {
            day: self.day,
            route: self.route,
            direction: self.direction,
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
    pub trips: HashMap<Key, Prediction>,
}

pub enum Prediction {
    Cancelled,
    Stops(Vec<(u32, Update)>),
}

impl Prediction {
    pub fn at(&self, stop: u32) -> Option<&Update> {
        match self {
            Self::Cancelled => Some(&Update::Cancelled),
            Self::Stops(stops) => stops
                .iter()
                .find_map(|(id, update)| (*id == stop).then_some(update)),
        }
    }
}

impl Stop {
    fn prediction(self) -> Option<(u32, Update)> {
        let departure = self.departure.unwrap_or_default();
        let status = if self.relationship == 1 {
            Update::Cancelled
        } else if departure.uncertainty == Some(0) {
            // HSL marks a measured departure with explicit zero uncertainty.
            Update::Passed
        } else {
            let arrival = self.arrival.and_then(|e| e.time).or(departure.time)?;
            Update::Expected {
                arrival,
                departure: departure.time.unwrap_or(arrival + 30),
            }
        };
        Some((self.id.parse().ok()?, status))
    }
}

pub fn updates(bytes: &[u8]) -> Result<Updates> {
    let feed = Feed::decode(bytes)?;
    let mut trips = HashMap::new();
    for update in feed.entities.into_iter().filter_map(|e| e.update) {
        let cancelled = update.trip.relationship == 3;
        let Some(key) = update.trip.metro() else {
            continue;
        };
        let prediction = if cancelled {
            Prediction::Cancelled
        } else {
            Prediction::Stops(
                update
                    .stops
                    .into_iter()
                    .filter_map(Stop::prediction)
                    .collect(),
            )
        };
        trips.insert(key, prediction);
    }
    Ok(Updates {
        timestamp: feed.header.timestamp as i64,
        trips,
    })
}

pub struct Position {
    pub timestamp: i64,
    pub stop: u32,
    pub stopped: bool,
}

pub type Positions = HashMap<Key, Position>;

pub fn positions(bytes: &[u8]) -> Result<Positions> {
    let feed = Feed::decode(bytes)?;
    let mut positions = HashMap::new();
    for v in feed.entities.into_iter().filter_map(|e| e.vehicle) {
        if let Some(key) = v.trip.metro()
            && let Ok(stop) = v.stop.parse()
        {
            positions.insert(
                key,
                Position {
                    timestamp: v.timestamp as i64,
                    stop,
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
            ("12:10:00", 0, 3, 0, None),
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
                        id: "1473602".into(),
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
        assert_eq!(result.len(), 4);
        for (key, update) in result {
            assert_eq!(
                update.at(1473602).unwrap(),
                if key.start == "12:10:00" && key.direction == 1 {
                    &Update::Passed
                } else {
                    &Update::Cancelled
                }
            );
        }
        Ok(())
    }
}
