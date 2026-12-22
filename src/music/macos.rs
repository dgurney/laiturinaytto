use super::Track;
use serde::Deserialize;
use std::{
    collections::HashMap,
    io::{self, BufRead, BufReader},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Child, Command, Stdio},
};

pub fn player_name(value: &str) -> Option<&str> {
    value
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
        .then_some(value)
}

#[derive(Deserialize)]
struct Metadata {
    state: u32,
    observed: i64,
    title: Option<String>,
    artist: Option<String>,
    position: Option<f64>,
    timestamp: Option<i64>,
    paused_at: Option<i64>,
    duration: Option<f64>,
    rate: Option<f64>,
}

struct Player {
    info: Metadata,
    rate: f64,
    // Playback since the reported position, as of info.observed.
    elapsed: f64,
}

impl Player {
    fn update(info: Metadata, previous: Option<&Self>) -> Option<Self> {
        let rate = match info.state {
            1 => info.rate.filter(|&r| r != 0.).unwrap_or(1.),
            2 => 0.,
            _ => return None,
        };
        // Some players keep the old position, timestamp, and rate on pause.
        // The player's last playing date ends that interval even on first read.
        let until = info.paused_at.unwrap_or(info.observed);
        let elapsed = if let Some(old) = previous
            && old.info.timestamp == info.timestamp
            && old.info.position == info.position
            && old.info.title == info.title
            && old.info.artist == info.artist
        {
            // Keep earlier pauses out of the elapsed time on resume.
            old.elapsed_at(until)
        } else if let Some(timestamp) = info.timestamp {
            let prior_rate = if info.paused_at.is_some() {
                info.rate.unwrap_or(0.)
            } else {
                rate
            };
            prior_rate * seconds_since(until, timestamp)
        } else {
            0.
        };
        Some(Self {
            info,
            rate,
            elapsed,
        })
    }

    fn elapsed_at(&self, now_ms: i64) -> f64 {
        self.elapsed + self.rate * seconds_since(now_ms, self.info.observed)
    }

    fn track(&self, player: &str, now_ms: i64) -> Track {
        let mut track = Track::new(
            player,
            [
                self.info.title.clone().unwrap_or_default(),
                self.info.artist.clone().unwrap_or_default(),
            ],
            self.info.position,
            self.info.duration,
            self.rate,
        );
        if let Some(position) = &mut track.position {
            *position += self.elapsed_at(now_ms);
            // Round the reconstructed pause for the panel, keeping the
            // fractional position in the player clock for resume.
            if self.info.paused_at.is_some() && self.elapsed != 0. {
                *position = position.round();
            }
        }
        track
    }
}

fn seconds_since(now: i64, then: i64) -> f64 {
    (now - then).max(0) as f64 / 1000.
}

#[derive(Default)]
struct Updates {
    line: Vec<u8>,
    players: HashMap<String, Option<Player>>,
}

impl Updates {
    // Wait for one update, then consume any complete snapshots already buffered.
    fn read(&mut self, stream: &mut BufReader<UnixStream>) -> io::Result<()> {
        loop {
            match stream.read_until(b'\n', &mut self.line) {
                Ok(0) => return Err(io::Error::other("MediaRemote reader exited")),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) => return Err(e),
            }
            let snapshot: HashMap<String, Option<Metadata>> = serde_json::from_slice(&self.line)?;
            self.players = snapshot
                .into_iter()
                .map(|(name, info)| {
                    let previous = self.players.get(&name).and_then(Option::as_ref);
                    (name, info.and_then(|m| Player::update(m, previous)))
                })
                .collect();
            self.line.clear();
            if !stream.buffer().contains(&b'\n') {
                return Ok(());
            }
        }
    }
}

pub(super) struct Reader {
    child: Child,
    stream: BufReader<UnixStream>,
    updates: Updates,
}

impl Reader {
    pub(super) fn connect() -> Result<Self, String> {
        Self::start().map_err(|e| format!("Cannot start Now Playing · {e}"))
    }

    fn start() -> io::Result<Self> {
        let (rx, tx) = UnixStream::pair()?;
        // Wake immediately on a playback change, and periodically for player
        // selection changes and shutdown when the helper is quiet.
        rx.set_read_timeout(Some(super::POLL_INTERVAL))?;
        let child = Command::new("/usr/bin/osascript")
            .args(["-l", "JavaScript", "-e", include_str!("now_playing.js")])
            .stdin(Stdio::piped())
            .stdout(OwnedFd::from(tx))
            .spawn()?;
        Ok(Self {
            child,
            stream: BufReader::new(rx),
            updates: Updates::default(),
        })
    }

    pub(super) fn players(&mut self) -> Result<Vec<String>, String> {
        self.updates
            .read(&mut self.stream)
            .map_err(|e| format!("Cannot read Now Playing · {e}"))?;
        Ok(self.updates.players.keys().cloned().collect())
    }

    pub(super) fn track(&self, name: &str) -> Option<Track> {
        let player = self.updates.players.get(name)?.as_ref()?;
        Some(player.track(name, chrono::Utc::now().timestamp_millis()))
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        // A final notification may still be writing to the socket.
        let _ = self.stream.get_ref().shutdown(std::net::Shutdown::Read);
        self.child.stdin.take();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn only_complete_snapshots_replace_the_player_list() {
        let (rx, mut tx) = UnixStream::pair().unwrap();
        rx.set_nonblocking(true).unwrap();
        let mut stream = BufReader::new(rx);
        let mut updates = Updates::default();
        tx.write_all(b"{\"first\":null}\n{\"second\":").unwrap();
        updates.read(&mut stream).unwrap();
        assert!(updates.players["first"].is_none());
        tx.write_all(b"{\"state\":2,\"observed\":1000}}\n").unwrap();
        updates.read(&mut stream).unwrap();
        assert!(!updates.players.contains_key("first"));
        assert_eq!(updates.players["second"].as_ref().unwrap().rate, 0.);
        tx.write_all(b"{}\n").unwrap();
        updates.read(&mut stream).unwrap();
        assert!(updates.players.is_empty());
        drop(tx);
        assert!(updates.read(&mut stream).is_err());
    }

    #[test]
    fn playing_position_advances_from_the_media_timestamp_until_paused() {
        let info: Metadata = serde_json::from_str(
            r#"{"state":1,"title":"Lähtö","artist":"Åke, Örjan","position":74.8,
                "duration":375.6,"rate":1.5,"timestamp":10000,"observed":11000}"#,
        )
        .unwrap();
        let player = Player::update(info, None).unwrap();
        let track = player.track("com.apple.Music", 12_500);
        assert_eq!(track.lines, ["Lähtö", "Åke, Örjan"]);
        assert_eq!(track.status, "Playing · com.apple.Music");
        assert_eq!(track.times(0.1), [Some(80), Some(375)]);
        assert_eq!(track.times(400.), [Some(375), Some(375)]);

        let info = serde_json::from_str(
            r#"{"state":2,"title":"Lähtö","artist":"Åke, Örjan","position":191.5,
                "duration":375.6,"timestamp":10000,"observed":19000}"#,
        )
        .unwrap();
        let paused = Player::update(info, Some(&player))
            .unwrap()
            .track("com.apple.Music", 20_000);
        assert_eq!(paused.status, "Paused · com.apple.Music");
        assert_eq!(paused.times(30.), [Some(191), Some(375)]);
        let stopped = serde_json::from_str(r#"{"state":3,"observed":21000}"#).unwrap();
        assert!(Player::update(stopped, Some(&player)).is_none());
    }

    #[test]
    fn connecting_to_paused_roon_recovers_the_time_and_resumes_without_rounding() {
        let report = |state: u32, observed: i64, paused_at: Option<i64>| {
            serde_json::from_value(serde_json::json!({
                "state": state, "observed": observed, "paused_at": paused_at,
                "position": 49.25, "timestamp": 17_408, "rate": 1, "duration": 299
            }))
            .unwrap()
        };
        let paused = Player::update(report(2, 32_909, Some(23_819)), None).unwrap();
        let track = paused.track("com.roon.Roon", 40_000);
        assert_eq!(track.times(3600.), [Some(56), Some(299)]);
        assert_eq!(track.rate, 0.);

        let playing = Player::update(report(1, 50_000, None), Some(&paused)).unwrap();
        let position = playing.track("com.roon.Roon", 51_000).position.unwrap();
        assert!((position - 56.661).abs() < 1e-6);

        // A second pause before new metadata must exclude the first pause.
        let again = Player::update(report(2, 55_000, Some(52_000)), Some(&playing)).unwrap();
        assert_eq!(again.track("com.roon.Roon", 60_000).times(0.)[0], Some(58));
    }

    #[test]
    fn pause_time_only_advances_a_running_position_from_before_the_pause() {
        let position = |timestamp: i64, rate: f64, paused_at: Option<i64>| {
            let info = serde_json::from_value(serde_json::json!({
                "state": 2, "observed": 60_000, "paused_at": paused_at,
                "position": 12., "timestamp": timestamp, "rate": rate
            }))
            .unwrap();
            Player::update(info, None)
                .unwrap()
                .track("player", 70_000)
                .position
        };
        assert_eq!(position(1000, 1.5, Some(5000)), Some(18.));
        assert_eq!(position(1000, 0., Some(5000)), Some(12.));
        assert_eq!(position(6000, 1., Some(5000)), Some(12.));
        assert_eq!(position(1000, 1., None), Some(12.));
    }

    #[test]
    fn pause_and_resume_can_arrive_before_the_next_position() {
        let (rx, mut tx) = UnixStream::pair().unwrap();
        rx.set_nonblocking(true).unwrap();
        let mut stream = BufReader::new(rx);
        let mut updates = Updates::default();
        let mut report = |state: u32, observed: i64, position: f64, timestamp: i64| {
            let snapshot = serde_json::json!({"roon": {
                "state": state, "observed": observed, "position": position,
                "timestamp": timestamp, "rate": 1
            }});
            writeln!(tx, "{snapshot}").unwrap();
        };
        let mut read = |now| {
            updates.read(&mut stream).unwrap();
            updates.players["roon"].as_ref().unwrap().track("roon", now)
        };

        // Roon keeps the same position, timestamp, and rate throughout a pause.
        report(1, 9_501, 0.25, 9_496);
        report(2, 18_894, 0.25, 9_496);
        report(2, 23_894, 0.25, 9_496);
        let paused = read(24_000);
        assert_eq!(paused.times(60.)[0], Some(9));
        assert!((paused.position.unwrap() - 9.648).abs() < 1e-6);

        report(1, 24_332, 0.25, 9_496);
        let resumed = read(25_332);
        assert!((resumed.position.unwrap() - 10.648).abs() < 1e-6);
        report(1, 25_754, 10.25, 25_749);
        report(2, 49_219, 10.25, 25_749);
        assert_eq!(read(50_000).times(30.)[0], Some(33));

        // Seeking back to the original position while paused has a new timestamp.
        report(2, 51_000, 10.25, 51_000);
        assert_eq!(read(52_000).position, Some(10.25));
    }

    #[test]
    fn a_new_track_does_not_inherit_the_previous_pause() {
        let report = |title: &str, state: u32, observed: i64| {
            serde_json::from_value(serde_json::json!({
                "title": title, "state": state, "observed": observed,
                "position": 0, "rate": 1.5
            }))
            .unwrap()
        };
        let first = Player::update(report("First", 1, 1000), None).unwrap();
        let paused = Player::update(report("First", 2, 5000), Some(&first)).unwrap();
        assert_eq!(paused.track("player", 6000).position, Some(6.));
        let next = Player::update(report("Next", 2, 7000), Some(&paused)).unwrap();
        assert_eq!(next.track("player", 8000).position, Some(0.));
    }

    #[test]
    fn live_streams_and_missing_fields() {
        let info: Metadata = serde_json::from_str(
            r#"{"state":1,"title":"Radio","position":-1,"duration":0,"timestamp":1000,"observed":1100}"#,
        )
        .unwrap();
        let track = Player::update(info, None)
            .unwrap()
            .track("org.example.radio", 30_000);
        assert_eq!(track.lines, ["Radio", ""]);
        assert_eq!(track.times(10.), [None, None]);
        assert_eq!(track.rate, 1.);
    }
}
