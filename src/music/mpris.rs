use super::Track;
use dbus::{
    arg::{PropMap, prop_cast},
    blocking::{Connection, stdintf::org_freedesktop_dbus::Properties},
};
use std::time::Duration;

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const TIMEOUT: Duration = Duration::from_millis(500);

pub fn player_name(value: &str) -> Option<&str> {
    let name = value.strip_prefix(PREFIX).unwrap_or(value);
    dbus::strings::BusName::new(format!("{PREFIX}{name}")).ok()?;
    Some(name)
}

fn bus_error(error: dbus::Error) -> String {
    format!("Cannot read the session bus · {error}")
}

pub(super) struct Reader(Connection);

impl Reader {
    pub(super) fn connect() -> Result<Self, String> {
        Connection::new_session().map(Self).map_err(bus_error)
    }

    pub(super) fn players(&self) -> Result<Vec<String>, String> {
        let daemon = self
            .0
            .with_proxy("org.freedesktop.DBus", "/org/freedesktop/DBus", TIMEOUT);
        let (names,): (Vec<String>,) = daemon
            .method_call("org.freedesktop.DBus", "ListNames", ())
            .map_err(bus_error)?;
        Ok(names
            .iter()
            .filter_map(|name| name.strip_prefix(PREFIX).map(str::to_owned))
            .collect())
    }

    pub(super) fn track(&self, name: &str) -> Option<Track> {
        let player = self.0.with_proxy(
            format!("{PREFIX}{name}"),
            "/org/mpris/MediaPlayer2",
            TIMEOUT,
        );
        let props = player.get_all("org.mpris.MediaPlayer2.Player").ok()?;
        Track::read(name, &props)
    }
}

fn seconds(properties: &PropMap, key: &str) -> Option<f64> {
    let micros = *prop_cast::<i64>(properties, key)?;
    Some(micros as f64 / 1_000_000.)
}

impl Track {
    fn read(player: &str, properties: &PropMap) -> Option<Self> {
        let state = prop_cast::<String>(properties, "PlaybackStatus")?;
        let rate = match state.as_str() {
            "Playing" => prop_cast::<f64>(properties, "Rate").copied().unwrap_or(1.),
            "Paused" => 0.,
            _ => return None,
        };
        let metadata = prop_cast::<PropMap>(properties, "Metadata")?;
        let title = prop_cast::<String>(metadata, "xesam:title")
            .cloned()
            .unwrap_or_default();
        let artists = prop_cast::<Vec<String>>(metadata, "xesam:artist")
            .map(|names| names.join(", "))
            .unwrap_or_default();
        Some(Self::new(
            player,
            [title, artists],
            seconds(properties, "Position"),
            seconds(metadata, "mpris:length"),
            rate,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbus::arg::{RefArg, Variant};

    fn property(value: impl RefArg + 'static) -> Variant<Box<dyn RefArg>> {
        Variant(Box::new(value))
    }

    #[test]
    fn metadata_and_position_at_latch() {
        let metadata = PropMap::from([
            ("xesam:title".into(), property("Lähtö".to_owned())),
            (
                "xesam:artist".into(),
                property(vec!["Åke".to_owned(), "Örjan".to_owned()]),
            ),
            ("mpris:length".into(), property(375_600_000_i64)),
        ]);
        let mut properties = PropMap::from([
            ("PlaybackStatus".into(), property("Playing".to_owned())),
            ("Metadata".into(), property(metadata)),
            ("Position".into(), property(74_800_000_i64)),
        ]);
        let read = |props: &PropMap| Track::read("test", props).unwrap();
        let track = read(&properties);
        assert_eq!(track.lines, ["Lähtö", "Åke, Örjan"]);
        assert_eq!(track.times(0.1), [Some(76), Some(375)]);
        assert_eq!(track.times(400.), [Some(375), Some(375)]);
        properties.insert("Rate".into(), property(2.0_f64));
        assert_eq!(read(&properties).times(0.1), [Some(77), Some(375)]);
        properties.insert("PlaybackStatus".into(), property("Paused".to_owned()));
        assert_eq!(read(&properties).times(30.), [Some(74), Some(375)]);
        properties.remove("Position");
        assert_eq!(read(&properties).times(0.), [None, Some(375)]);
        properties.insert("PlaybackStatus".into(), property("Stopped".to_owned()));
        assert!(Track::read("test", &properties).is_none());
    }
}
