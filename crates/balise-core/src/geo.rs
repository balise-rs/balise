//! `Point` and `Polygon`: places and areas on Earth, in WGS84, as a model stores them (a
//! `geography` column of PostGIS) and as a map library reads them (GeoJSON).
//!
//! GeoJSON writes a position as `[longitude, latitude]`; Balise's own API never takes two bare
//! numbers: `Point::lat_lon(48.85, 2.35)` says which is which.

use crate::error::Error;
use crate::error_codes::VAL0009;
use crate::input::{InputValue, Problem};
use crate::json::{self, Number, Value};
use crate::output::OutputValue;
use crate::shape::{Shape, Shaped, Stored};

/// The mean radius of the Earth, in metres: what the distances computed here assume. The
/// database measures on the spheroid, which differs by less than half a percent.
const EARTH_RADIUS: f64 = 6_371_008.8;

/// Where the factories and the dev seed draw fake points and polygons around when a factory is
/// not given a reference point with `.around(center, metres)`: Null Island, 0°N 0°E.
pub const FAKE_CENTER: Point = Point { lat: 0.0, lon: 0.0 };

/// The radius around [`FAKE_CENTER`] the factories draw in, in metres.
pub const FAKE_RADIUS: f64 = 10_000.0;

fn invalid(reason: impl AsRef<str>) -> Error {
    Error::coded(422, VAL0009, &[("reason", reason.as_ref())])
}

/// A place on Earth in WGS84: latitude and longitude in degrees. Stored as a PostGIS
/// `geography(Point,4326)` with a spatial index; read and written as GeoJSON. The dev database
/// needs the PostGIS image: `balise add postgis` switches it.
///
/// ```ignore
/// let here = Point::lat_lon(48.8566, 2.3522)?;
/// let near = Sale::query().filter(|s| s.location.within(here, 1_000.0));
/// ```
#[doc(alias(
    "geo",
    "gis",
    "geojson",
    "location",
    "coordinates",
    "latitude",
    "longitude",
    "lat",
    "lon",
    "lng",
    "wgs84",
    "postgis",
    "geography",
    "map",
    "spatial",
    "point"
))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    lat: f64,
    lon: f64,
}

impl Point {
    /// A point from its latitude (-90 to 90) and its longitude (-180 to 180), in degrees.
    /// Anything else, or a number that is not finite, is a `422` (`VAL0009`).
    pub fn lat_lon(lat: f64, lon: f64) -> Result<Point, Error> {
        Point::checked(lat, lon).map_err(invalid)
    }

    fn checked(lat: f64, lon: f64) -> Result<Point, String> {
        if !lat.is_finite() || !(-90.0..=90.0).contains(&lat) {
            return Err(format!("latitude {lat} is not between -90 and 90"));
        }
        if !lon.is_finite() || !(-180.0..=180.0).contains(&lon) {
            return Err(format!("longitude {lon} is not between -180 and 180"));
        }
        Ok(Point { lat, lon })
    }

    /// A point from GeoJSON text: `{"type":"Point","coordinates":[2.35,48.85]}`.
    pub fn from_geojson(text: &str) -> Result<Point, Error> {
        let value = json::parse(text.as_bytes()).map_err(invalid)?;
        Point::from_value(&value).map_err(invalid)
    }

    /// Its latitude, in degrees.
    pub fn lat(&self) -> f64 {
        self.lat
    }

    /// Its longitude, in degrees.
    pub fn lon(&self) -> f64 {
        self.lon
    }

    /// The point `metres` away from this one on the bearing `radians` (0 is north, clockwise).
    #[doc(hidden)]
    pub fn destination(&self, radians: f64, metres: f64) -> Point {
        let angular = metres / EARTH_RADIUS;
        let lat = self.lat.to_radians();
        let lon = self.lon.to_radians();
        let lat2 = (lat.sin() * angular.cos() + lat.cos() * angular.sin() * radians.cos())
            .clamp(-1.0, 1.0)
            .asin();
        let lon2 = lon
            + (radians.sin() * angular.sin() * lat.cos())
                .atan2(angular.cos() - lat.sin() * lat2.sin());
        let mut lon2 = lon2.to_degrees();
        while lon2 > 180.0 {
            lon2 -= 360.0;
        }
        while lon2 < -180.0 {
            lon2 += 360.0;
        }
        Point {
            lat: lat2.to_degrees().clamp(-90.0, 90.0),
            lon: lon2,
        }
    }

    /// The great-circle distance to another point, in metres, on a sphere.
    #[doc(hidden)]
    pub fn sphere_distance(&self, other: &Point) -> f64 {
        let (lat1, lat2) = (self.lat.to_radians(), other.lat.to_radians());
        let dlat = lat2 - lat1;
        let dlon = (other.lon - self.lon).to_radians();
        let a = (dlat / 2.0).sin().powi(2) + lat1.cos() * lat2.cos() * (dlon / 2.0).sin().powi(2);
        2.0 * EARTH_RADIUS * a.sqrt().min(1.0).asin()
    }

    fn position(&self) -> Value {
        Value::Array(vec![
            Value::Number(Number::Float(self.lon)),
            Value::Number(Number::Float(self.lat)),
        ])
    }

    fn from_position(value: &Value) -> Result<Point, String> {
        let Value::Array(numbers) = value else {
            return Err(format!("a position is a list, not {}", value.kind()));
        };
        let number = |value: &Value| match value {
            Value::Number(Number::Integer(n)) => Some(*n as f64),
            Value::Number(Number::Unsigned(n)) => Some(*n as f64),
            Value::Number(Number::Float(n)) => Some(*n),
            _ => None,
        };
        match numbers.as_slice() {
            [lon, lat, ..] => match (number(lon), number(lat)) {
                (Some(lon), Some(lat)) => Point::checked(lat, lon),
                _ => Err("a position holds numbers: [longitude, latitude]".into()),
            },
            _ => Err("a position holds two numbers: [longitude, latitude]".into()),
        }
    }

    fn from_value(value: &Value) -> Result<Point, String> {
        let coordinates = geojson(value, &["Point"])?;
        Point::from_position(coordinates)
    }

    /// As GeoJSON.
    fn to_value(self) -> Value {
        Value::Object(vec![
            ("coordinates".into(), self.position()),
            ("type".into(), Value::String("Point".into())),
        ])
    }

    /// Well-known binary, as PostGIS reads and writes it.
    fn to_wkb(self) -> Vec<u8> {
        let mut out = Vec::with_capacity(21);
        out.push(1);
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&self.lon.to_le_bytes());
        out.extend_from_slice(&self.lat.to_le_bytes());
        out
    }
}

/// The `coordinates` of a GeoJSON object of one of these types.
fn geojson<'a>(value: &'a Value, types: &[&str]) -> Result<&'a Value, String> {
    let Value::Object(entries) = value else {
        return Err(format!("GeoJSON is an object, not {}", value.kind()));
    };
    let get = |name: &str| entries.iter().find(|(key, _)| key == name).map(|(_, v)| v);
    match get("type") {
        Some(Value::String(found)) if types.contains(&found.as_str()) => {}
        Some(Value::String(found)) => {
            return Err(format!(
                "GeoJSON of type `{found}`, where {} is expected",
                types.join(" or ")
            ));
        }
        _ => return Err("GeoJSON has a `type`".into()),
    }
    get("coordinates").ok_or_else(|| "GeoJSON has `coordinates`".into())
}

/// An area on Earth in WGS84: one or more parts, each an outer ring and its holes, as GeoJSON
/// writes a `Polygon` or a `MultiPolygon`. Stored as a PostGIS `geography(MultiPolygon,4326)`
/// with a spatial index; read as GeoJSON, either type, and written as a `Polygon` when it has
/// one part, a `MultiPolygon` otherwise.
///
/// ```ignore
/// let parcel = Polygon::from_geojson(&feature_geometry)?;
/// let search_area = Polygon::circle(Point::lat_lon(45.76, 4.83)?, 800.0);
/// ```
#[doc(alias(
    "geo",
    "gis",
    "geojson",
    "multipolygon",
    "parcel",
    "boundary",
    "area",
    "shape",
    "region",
    "zone",
    "wgs84",
    "postgis",
    "geography",
    "map",
    "spatial",
    "polygon"
))]
#[derive(Debug, Clone, PartialEq)]
pub struct Polygon {
    parts: Vec<Vec<Vec<Point>>>,
}

impl Polygon {
    /// A polygon from its parts, each a list of rings, the outer one first and its holes
    /// after; each ring is closed (its last point is its first) and has at least four points.
    /// Anything else is a `422` (`VAL0009`).
    pub fn new(parts: Vec<Vec<Vec<Point>>>) -> Result<Polygon, Error> {
        Polygon::checked(parts).map_err(invalid)
    }

    fn checked(parts: Vec<Vec<Vec<Point>>>) -> Result<Polygon, String> {
        if parts.is_empty() {
            return Err("a polygon has at least one part".into());
        }
        for part in &parts {
            if part.is_empty() {
                return Err("a part of a polygon has an outer ring".into());
            }
            for ring in part {
                if ring.len() < 4 {
                    return Err(
                        "a ring has at least four points, the last one being the first".into(),
                    );
                }
                if ring.first() != ring.last() {
                    return Err("a ring is closed: its last point is its first".into());
                }
            }
        }
        Ok(Polygon { parts })
    }

    /// A polygon from GeoJSON text, a `Polygon` or a `MultiPolygon` (a `geometry`, not a
    /// `Feature`).
    pub fn from_geojson(text: &str) -> Result<Polygon, Error> {
        let value = json::parse(text.as_bytes()).map_err(invalid)?;
        Polygon::from_value(&value).map_err(invalid)
    }

    /// The disc of `metres` around `center`, as a polygon of 64 sides: a search area drawn as
    /// a point and a radius. A radius that is not positive and finite is a `422` (`VAL0009`).
    pub fn circle(center: Point, metres: f64) -> Result<Polygon, Error> {
        if !metres.is_finite() || metres <= 0.0 {
            return Err(invalid(format!(
                "a radius of {metres} metres is not positive"
            )));
        }
        const SIDES: usize = 64;
        let mut ring: Vec<Point> = (0..SIDES)
            .map(|i| {
                // Counter-clockwise, as GeoJSON writes an outer ring.
                let bearing = -(i as f64) * std::f64::consts::TAU / SIDES as f64;
                center.destination(bearing, metres)
            })
            .collect();
        ring.push(ring[0]);
        Ok(Polygon {
            parts: vec![vec![ring]],
        })
    }

    /// Its parts: each a list of rings, the outer one first, then its holes.
    pub fn parts(&self) -> &[Vec<Vec<Point>>] {
        &self.parts
    }

    fn from_value(value: &Value) -> Result<Polygon, String> {
        let coordinates = geojson(value, &["Polygon", "MultiPolygon"])?;
        let multi = matches!(value, Value::Object(e) if e.iter().any(|(k, v)| k == "type" && *v == Value::String("MultiPolygon".into())));
        let list = |value: &Value, what: &str| -> Result<Vec<Value>, String> {
            match value {
                Value::Array(items) => Ok(items.clone()),
                other => Err(format!("{what} is a list, not {}", other.kind())),
            }
        };
        let polygon = |value: &Value| -> Result<Vec<Vec<Point>>, String> {
            list(value, "a polygon's rings")?
                .iter()
                .map(|ring| {
                    list(ring, "a ring")?
                        .iter()
                        .map(Point::from_position)
                        .collect::<Result<Vec<_>, _>>()
                })
                .collect()
        };
        let parts = match multi {
            true => list(coordinates, "a multipolygon's polygons")?
                .iter()
                .map(polygon)
                .collect::<Result<Vec<_>, _>>()?,
            false => vec![polygon(coordinates)?],
        };
        Polygon::checked(parts)
    }

    fn to_value(&self) -> Value {
        let ring = |ring: &Vec<Point>| Value::Array(ring.iter().map(Point::position).collect());
        let part = |part: &Vec<Vec<Point>>| Value::Array(part.iter().map(ring).collect());
        let (kind, coordinates) = match self.parts.as_slice() {
            [one] => ("Polygon", part(one)),
            many => (
                "MultiPolygon",
                Value::Array(many.iter().map(part).collect()),
            ),
        };
        Value::Object(vec![
            ("coordinates".into(), coordinates),
            ("type".into(), Value::String(kind.into())),
        ])
    }

    fn to_wkb(&self) -> Vec<u8> {
        let mut out = vec![1];
        out.extend_from_slice(&6u32.to_le_bytes());
        out.extend_from_slice(&(self.parts.len() as u32).to_le_bytes());
        for part in &self.parts {
            out.push(1);
            out.extend_from_slice(&3u32.to_le_bytes());
            out.extend_from_slice(&(part.len() as u32).to_le_bytes());
            for ring in part {
                out.extend_from_slice(&(ring.len() as u32).to_le_bytes());
                for point in ring {
                    out.extend_from_slice(&point.lon.to_le_bytes());
                    out.extend_from_slice(&point.lat.to_le_bytes());
                }
            }
        }
        out
    }
}

/// Reads well-known binary, as PostGIS writes it (EWKB included).
struct Wkb<'a> {
    bytes: &'a [u8],
    at: usize,
    little: bool,
}

impl<'a> Wkb<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let part = self
            .bytes
            .get(self.at..self.at + n)
            .ok_or("binary geometry shorter than its header")?;
        self.at += n;
        Ok(part)
    }

    fn u32(&mut self) -> Result<u32, String> {
        let bytes: [u8; 4] = self.take(4)?.try_into().expect("four bytes");
        Ok(match self.little {
            true => u32::from_le_bytes(bytes),
            false => u32::from_be_bytes(bytes),
        })
    }

    fn f64(&mut self) -> Result<f64, String> {
        let bytes: [u8; 8] = self.take(8)?.try_into().expect("eight bytes");
        Ok(match self.little {
            true => f64::from_le_bytes(bytes),
            false => f64::from_be_bytes(bytes),
        })
    }

    /// The type of the next geometry, its byte order and SRID read.
    fn header(&mut self) -> Result<u32, String> {
        self.little = match self.take(1)?[0] {
            0 => false,
            1 => true,
            other => return Err(format!("binary geometry with byte order {other}")),
        };
        let kind = self.u32()?;
        if kind & 0x2000_0000 != 0 {
            self.u32()?;
        }
        if kind & 0xC000_0000 != 0 {
            return Err("binary geometry with more than two dimensions".into());
        }
        Ok(kind & 0xFFFF)
    }

    fn point(&mut self) -> Result<Point, String> {
        let (lon, lat) = (self.f64()?, self.f64()?);
        Point::checked(lat, lon)
    }

    fn polygon(&mut self) -> Result<Vec<Vec<Point>>, String> {
        let rings = self.u32()?;
        (0..rings)
            .map(|_| {
                let count = self.u32()?;
                (0..count).map(|_| self.point()).collect()
            })
            .collect()
    }
}

fn wkb(bytes: &[u8]) -> Wkb<'_> {
    Wkb {
        bytes,
        at: 0,
        little: true,
    }
}

impl Shaped for Point {
    fn shape() -> Shape {
        Shape::Point
    }

    fn store(&self) -> Stored {
        Stored::Bytes(self.to_wkb())
    }

    fn load(value: Stored) -> Result<Point, String> {
        let Stored::Bytes(bytes) = value else {
            return Err(crate::shape::unexpected(&value, "a point"));
        };
        let mut reader = wkb(&bytes);
        match reader.header()? {
            1 => reader.point(),
            other => Err(format!(
                "a geometry of type {other}, where a point is expected"
            )),
        }
    }
}

impl Shaped for Polygon {
    fn shape() -> Shape {
        Shape::Polygon
    }

    fn store(&self) -> Stored {
        Stored::Bytes(self.to_wkb())
    }

    fn load(value: Stored) -> Result<Polygon, String> {
        let Stored::Bytes(bytes) = value else {
            return Err(crate::shape::unexpected(&value, "an area"));
        };
        let mut reader = wkb(&bytes);
        let parts = match reader.header()? {
            3 => vec![reader.polygon()?],
            6 => {
                let count = reader.u32()?;
                let mut parts = Vec::new();
                for _ in 0..count {
                    match reader.header()? {
                        3 => parts.push(reader.polygon()?),
                        other => {
                            return Err(format!(
                                "a geometry of type {other} in an area, where a polygon is expected"
                            ));
                        }
                    }
                }
                parts
            }
            other => {
                return Err(format!(
                    "a geometry of type {other}, where a polygon or a multipolygon is expected"
                ));
            }
        };
        Polygon::checked(parts)
    }
}

macro_rules! geo_value {
    ($t:ty, $kind:literal, $expected:literal, $read:expr) => {
        impl InputValue for $t {
            fn kind() -> &'static str {
                $kind
            }

            fn expected() -> String {
                $expected.into()
            }

            fn from_json(value: Value) -> Option<$t> {
                $read(&value).ok()
            }

            fn from_text(_: &str) -> Option<$t> {
                None
            }

            fn read_nested(value: Value, _: bool) -> Result<$t, Problem> {
                match value {
                    Value::Object(_) => {
                        $read(&value).map_err(|reason: String| Problem::Invalid { reason })
                    }
                    other => Err(Problem::wrong_type(
                        Self::expected(),
                        crate::input::describe(&other),
                        Self::kind(),
                        other.token(),
                    )),
                }
            }
        }

        impl OutputValue for $t {
            fn write_json(&self, out: &mut String) {
                json::write_value(out, &self.to_value());
            }
        }
    };
}

geo_value!(Point, "point", "a GeoJSON Point", Point::from_value);
geo_value!(
    Polygon,
    "polygon",
    "a GeoJSON Polygon or MultiPolygon",
    Polygon::from_value
);

#[cfg(test)]
mod tests {
    use super::*;

    fn paris() -> Point {
        Point::lat_lon(48.8566, 2.3522).unwrap()
    }

    #[test]
    fn a_point_is_checked() {
        assert!(Point::lat_lon(91.0, 0.0).is_err());
        assert!(Point::lat_lon(0.0, 181.0).is_err());
        assert!(Point::lat_lon(f64::NAN, 0.0).is_err());
        assert_eq!(paris().lat(), 48.8566);
    }

    #[test]
    fn a_point_is_geojson_with_longitude_first() {
        let mut out = String::new();
        OutputValue::write_json(&paris(), &mut out);
        assert_eq!(out, r#"{"coordinates":[2.3522,48.8566],"type":"Point"}"#);
        assert_eq!(Point::from_geojson(&out).unwrap(), paris());
        assert!(Point::from_geojson(r#"{"type":"Polygon","coordinates":[]}"#).is_err());
        assert!(Point::from_geojson(r#"{"type":"Point","coordinates":[2.3]}"#).is_err());
    }

    #[test]
    fn a_point_round_trips_through_binary() {
        let stored = paris().store();
        assert_eq!(Point::load(stored).unwrap(), paris());
        assert!(Point::load(Stored::Text("x".into())).is_err());
    }

    fn square(lat: f64, lon: f64, side: f64) -> Vec<Point> {
        let p = |a, b| Point::lat_lon(a, b).unwrap();
        vec![
            p(lat, lon),
            p(lat, lon + side),
            p(lat + side, lon + side),
            p(lat + side, lon),
            p(lat, lon),
        ]
    }

    #[test]
    fn a_polygon_round_trips_as_geojson_and_binary() {
        let hole = square(0.2, 0.2, 0.1);
        let one = Polygon::new(vec![vec![square(0.0, 0.0, 1.0), hole]]).unwrap();
        let two = Polygon::new(vec![
            vec![square(0.0, 0.0, 1.0)],
            vec![square(5.0, 5.0, 1.0)],
        ])
        .unwrap();
        for polygon in [one, two] {
            let mut text = String::new();
            OutputValue::write_json(&polygon, &mut text);
            assert_eq!(Polygon::from_geojson(&text).unwrap(), polygon);
            assert_eq!(Polygon::load(polygon.store()).unwrap(), polygon);
        }
        let mut text = String::new();
        OutputValue::write_json(
            &Polygon::new(vec![vec![square(0.0, 0.0, 1.0)]]).unwrap(),
            &mut text,
        );
        assert!(text.contains(r#""type":"Polygon""#), "{text}");
    }

    #[test]
    fn a_polygon_is_checked() {
        let open = vec![vec![square(0.0, 0.0, 1.0)[..4].to_vec()]];
        assert!(Polygon::new(open).is_err());
        assert!(Polygon::new(vec![]).is_err());
        assert!(Polygon::new(vec![vec![]]).is_err());
        assert!(Polygon::from_geojson("[1]").is_err());
        assert!(Polygon::circle(paris(), 0.0).is_err());
    }

    #[test]
    fn a_circle_is_a_ring_at_its_radius() {
        let circle = Polygon::circle(paris(), 500.0).unwrap();
        let ring = &circle.parts()[0][0];
        assert_eq!(ring.first(), ring.last());
        for point in ring {
            let away = paris().sphere_distance(point);
            assert!((away - 500.0).abs() < 0.5, "{away}");
        }
    }

    #[test]
    fn a_destination_is_at_its_distance_across_the_antimeridian() {
        let edge = Point::lat_lon(10.0, 179.99).unwrap();
        for bearing in [0.0, 1.0, 2.0, 3.0, 4.0, 5.0] {
            let there = edge.destination(bearing, 5_000.0);
            assert!((edge.sphere_distance(&there) - 5_000.0).abs() < 0.5);
        }
    }
}
