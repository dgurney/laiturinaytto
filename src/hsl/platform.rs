//! Metro stops with passenger departures in HSL stops.txt and stop_times.txt.
//! HSL leaves platform_code blank, so use 1 eastbound and 2 westbound.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Platform {
    pub station: &'static str,
    pub number: u8,
    pub id: u32,
    pub code: &'static str,
}

const fn stop(station: &'static str, number: u8, id: u32, code: &'static str) -> Platform {
    Platform {
        station,
        number,
        id,
        code,
    }
}

pub const DEFAULT: Platform = stop("Kontula", 2, 1473602, "H0044");

pub const PLATFORMS: &[Platform] = &[
    stop("Aalto-yliopisto", 1, 2222603, "E0003"),
    stop("Aalto-yliopisto", 2, 2222604, "E0004"),
    stop("Espoonlahti", 1, 2411601, "E0019"),
    stop("Espoonlahti", 2, 2411602, "E0020"),
    stop("Finnoo", 1, 2441601, "E0013"),
    stop("Finnoo", 2, 2441602, "E0014"),
    stop("Hakaniemi", 1, 1111601, "H0023"),
    stop("Hakaniemi", 2, 1111602, "H0022"),
    stop("Helsingin yliopisto", 1, 1020603, "H0021"),
    stop("Helsingin yliopisto", 2, 1020604, "H0020"),
    stop("Herttoniemi", 1, 1431601, "H0031"),
    stop("Herttoniemi", 2, 1431602, "H0030"),
    stop("Itäkeskus", 1, 1453601, "H0035"),
    stop("Itäkeskus", 2, 1453602, "H0034"),
    stop("Kaitaa", 1, 2441603, "E0015"),
    stop("Kaitaa", 2, 2441604, "E0016"),
    stop("Kalasatama", 1, 1100601, "H0027"),
    stop("Kalasatama", 2, 1100602, "H0026"),
    stop("Kamppi", 1, 1040601, "H0017"),
    stop("Kamppi", 2, 1040602, "H0016"),
    stop("Keilaniemi", 1, 2222601, "E0001"),
    stop("Keilaniemi", 2, 2222602, "E0002"),
    stop("Kivenlahti", 1, 2413601, "E0021"),
    stop("Koivusaari", 1, 1310603, "H0011"),
    stop("Koivusaari", 2, 1310604, "H0010"),
    stop("Kontula", 1, 1473601, "H0045"),
    DEFAULT,
    stop("Kulosaari", 1, 1420601, "H0029"),
    stop("Kulosaari", 2, 1420602, "H0028"),
    stop("Lauttasaari", 1, 1310601, "H0013"),
    stop("Lauttasaari", 2, 1310602, "H0012"),
    stop("Matinkylä", 1, 2314601, "E0011"),
    stop("Matinkylä", 2, 2314602, "E0012"),
    stop("Mellunmäki", 2, 1473604, "H0046"),
    stop("Myllypuro", 1, 1454601, "H0043"),
    stop("Myllypuro", 2, 1454602, "H0042"),
    stop("Niittykumpu", 1, 2214603, "E0009"),
    stop("Niittykumpu", 2, 2214604, "E0010"),
    stop("Puotila", 1, 1452601, "H0037"),
    stop("Puotila", 2, 1452602, "H0036"),
    stop("Rastila", 1, 1541601, "H0039"),
    stop("Rastila", 2, 1541602, "H0038"),
    stop("Rautatientori", 1, 1020601, "H0019"),
    stop("Rautatientori", 2, 1020602, "H0018"),
    stop("Ruoholahti", 1, 1201601, "H0015"),
    stop("Ruoholahti", 2, 1201602, "H0014"),
    stop("Siilitie", 1, 1431603, "H0033"),
    stop("Siilitie", 2, 1431604, "H0032"),
    stop("Soukka", 1, 2412601, "E0017"),
    stop("Soukka", 2, 2412602, "E0018"),
    stop("Sörnäinen", 1, 1121601, "H0025"),
    stop("Sörnäinen", 2, 1121602, "H0024"),
    stop("Tapiola", 1, 2211601, "E0005"),
    stop("Tapiola", 2, 2211602, "E0006"),
    stop("Urheilupuisto", 1, 2214601, "E0007"),
    stop("Urheilupuisto", 2, 2214602, "E0008"),
    stop("Vuosaari", 2, 1541604, "H0040"),
];

impl std::str::FromStr for Platform {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, String> {
        let id = value.parse().ok();
        let name = value.to_lowercase();
        PLATFORMS
            .iter()
            .copied()
            .find(|p| {
                Some(p.id) == id
                    || p.code.eq_ignore_ascii_case(value)
                    || format!("{} {}", p.station.to_lowercase(), p.number) == name
            })
            .ok_or_else(|| format!(
                "Unknown metro platform {value:?}. Use a station and platform (e.g. Kontula 2), HSL stop code, or stop ID."
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_platform_has_three_unambiguous_names() {
        assert!(PLATFORMS.is_sorted_by_key(|p| (p.station, p.number)));
        for &p in PLATFORMS {
            for input in [
                format!("{} {}", p.station.to_uppercase(), p.number),
                p.code.to_lowercase(),
                p.id.to_string(),
            ] {
                assert_eq!(input.parse::<Platform>(), Ok(p));
            }
        }
        assert_eq!("Kontula 2".parse(), Ok(DEFAULT));
        assert_eq!(DEFAULT.id, 1473602);
    }
}
