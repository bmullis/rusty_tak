//! Geometry accepted from the browser and its native CoT representation.
use crate::shared_point::Refusal;
use serde_json::{Value, json};
use std::fmt::Write;

pub(crate) const UID_PREFIX: &str = "rt-map-object-";
const MAX_VERTICES: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Polygon,
    Route,
    Location,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Geometry {
    kind: Kind,
    vertices: Vec<Vertex>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Vertex {
    latitude: f64,
    longitude: f64,
}

impl Vertex {
    fn parse(value: &Value) -> Option<Self> {
        let fields = value.as_object()?;
        if fields.len() != 2 {
            return None;
        }
        let coordinate = |key: &str, limit: f64| {
            let value = fields.get(key)?.as_f64()?;
            (value.is_finite() && value.abs() <= limit)
                .then(|| (value * 1_000_000.0).round() / 1_000_000.0)
        };
        Some(Self {
            latitude: coordinate("latitude", 85.051_129)?,
            longitude: coordinate("longitude", 180.0)?,
        })
    }

    fn json(self) -> Value {
        json!({ "latitude": self.latitude, "longitude": self.longitude })
    }
}

impl Geometry {
    pub(crate) fn parse(value: &Value) -> Result<Self, Refusal> {
        let (kind, minimum, maximum, size_error) = match value.get("kind").and_then(Value::as_str) {
            Some("polygon") => (
                Kind::Polygon,
                3,
                MAX_VERTICES,
                "A polygon needs 3 to 32 vertices.",
            ),
            Some("route") => (
                Kind::Route,
                2,
                MAX_VERTICES,
                "A route needs 2 to 32 waypoints.",
            ),
            Some("location") => (
                Kind::Location,
                1,
                1,
                "A location needs exactly one coordinate.",
            ),
            _ => return Err(Refusal::Invalid("Choose a supported map item type.")),
        };
        let vertices = value
            .get("vertices")
            .and_then(Value::as_array)
            .filter(|vertices| (minimum..=maximum).contains(&vertices.len()))
            .ok_or(Refusal::Invalid(size_error))?
            .iter()
            .map(Vertex::parse)
            .collect::<Option<Vec<_>>>()
            .ok_or(Refusal::Invalid(
                "Give valid map coordinates for every vertex.",
            ))?;
        let geometry = Self { kind, vertices };
        match kind {
            Kind::Polygon => geometry.check_polygon()?,
            Kind::Route => geometry.check_route()?,
            Kind::Location => (),
        }
        Ok(geometry)
    }

    fn check_route(&self) -> Result<(), Refusal> {
        if self.vertices.first() == self.vertices.last()
            || self.vertices.windows(2).any(|edge| edge[0] == edge[1])
        {
            return Err(Refusal::Invalid(
                "A route needs distinct start and end locations and distinct adjacent waypoints.",
            ));
        }
        check_edges(self.vertices.windows(2).map(|edge| (edge[0], edge[1])))
    }

    fn check_polygon(&self) -> Result<(), Refusal> {
        if self
            .vertices
            .iter()
            .enumerate()
            .any(|(index, vertex)| self.vertices[..index].contains(vertex))
        {
            return Err(Refusal::Invalid("Polygon vertices must be distinct."));
        }
        let edges: Vec<_> = self
            .vertices
            .iter()
            .copied()
            .zip(self.vertices.iter().copied().cycle().skip(1))
            .collect();
        check_edges(edges.iter().copied())?;
        let first = self.vertices[0];
        let area: f64 = edges.iter().map(|&(a, b)| turn(first, a, b)).sum();
        if area.abs() < 1e-13
            || edges.iter().enumerate().any(|(index, &(a, b))| {
                edges
                    .iter()
                    .skip(index + 2)
                    .any(|&(c, d)| a != d && intersects(a, b, c, d))
            })
        {
            return Err(Refusal::Invalid(
                "Draw a polygon with an interior and no crossing edges.",
            ));
        }
        Ok(())
    }

    pub(crate) fn anchor(&self) -> (f64, f64) {
        if self.kind != Kind::Polygon {
            let first = self.vertices[0];
            return (first.latitude, first.longitude);
        }
        let count = self.vertices.len() as f64;
        (
            self.vertices.iter().map(|v| v.latitude).sum::<f64>() / count,
            self.vertices.iter().map(|v| v.longitude).sum::<f64>() / count,
        )
    }

    pub(crate) fn cot_type(&self) -> &'static str {
        match self.kind {
            Kind::Polygon => "u-d-f",
            Kind::Route => "b-m-r",
            Kind::Location => "b-m-p-s-p-loc",
        }
    }

    pub(crate) fn json(&self) -> Value {
        json!({
            "kind": match self.kind {
                Kind::Polygon => "polygon",
                Kind::Route => "route",
                Kind::Location => "location",
            },
            "vertices": self.vertices.iter().copied().map(Vertex::json).collect::<Vec<_>>()
        })
    }

    pub(crate) fn append_cot_detail(&self, detail: &mut String, uid: &str) {
        match self.kind {
            Kind::Polygon => self.append_polygon(detail),
            Kind::Route => self.append_route(detail, uid),
            Kind::Location => detail.push_str(r#"<precisionlocation altsrc="???"/>"#),
        }
    }

    fn append_polygon(&self, detail: &mut String) {
        // ATAK's EditablePolyline importer closes the ring when the first
        // and last CoT links carry the same point.
        for vertex in self.vertices.iter().chain(self.vertices.first()) {
            write!(
                detail,
                r#"<link point="{:.6},{:.6}"/>"#,
                vertex.latitude, vertex.longitude
            )
            .expect("writing to String");
        }
        detail.push_str(concat!(
            r#"<strokeColor value="-13447937"/><fillColor value="1077079295"/>"#,
            r#"<strokeWeight value="3.0"/><__shapeExtras editable="false" cpvis="true"/>"#,
        ));
    }

    fn append_route(&self, detail: &mut String, uid: &str) {
        for (index, vertex) in self.vertices.iter().enumerate() {
            let number = index + 1;
            write!(
                detail,
                r#"<link point="{:.6},{:.6}" uid="{uid}.{number}" type="b-m-p-w" relation="c" callsign="WP {number}" remarks=""/>"#,
                vertex.latitude, vertex.longitude
            ).expect("writing to String");
        }
        detail.push_str(r#"<link_attr color="-12090369" type="On Foot" method="Walking" stroke="3" prefix="WP"/>"#);
    }
}

fn check_edges(mut edges: impl Iterator<Item = (Vertex, Vertex)>) -> Result<(), Refusal> {
    if edges.any(|(a, b)| (a.longitude - b.longitude).abs() >= 180.0) {
        return Err(Refusal::Invalid(
            "Map item edges must stay on one side of the date line.",
        ));
    }
    Ok(())
}

fn turn(a: Vertex, b: Vertex, c: Vertex) -> f64 {
    (b.longitude - a.longitude) * (c.latitude - a.latitude)
        - (b.latitude - a.latitude) * (c.longitude - a.longitude)
}

fn intersects(a: Vertex, b: Vertex, c: Vertex, d: Vertex) -> bool {
    let overlaps = |a: f64, b: f64, c: f64, d: f64| a.min(b) <= c.max(d) && c.min(d) <= a.max(b);
    overlaps(a.longitude, b.longitude, c.longitude, d.longitude)
        && overlaps(a.latitude, b.latitude, c.latitude, d.latitude)
        && turn(a, b, c) * turn(a, b, d) <= 0.0
        && turn(c, d, a) * turn(c, d, b) <= 0.0
}

/// Detect writes to server-managed UIDs from ordinary client sessions.
/// Other event types can refer to these UIDs without changing their objects.
pub(crate) fn reserved_event(
    frame: &[u8],
    mut protected: impl FnMut(&str) -> std::io::Result<bool>,
) -> std::io::Result<bool> {
    use quick_xml::{
        Reader,
        encoding::Decoder,
        events::{BytesStart, Event},
    };
    use std::io::Error;

    let mut reader = Reader::from_reader(frame);
    let decoder: Decoder = reader.decoder();
    let mut protected_uid = |tag: &BytesStart<'_>| {
        let Some(uid) = tag.try_get_attribute("uid").map_err(Error::other)? else {
            return Ok(false);
        };
        let uid = uid
            .decoded_and_normalized_value(Default::default(), decoder)
            .map_err(Error::other)?;
        if uid.starts_with(UID_PREFIX) {
            protected(&uid)
        } else {
            Ok(false)
        }
    };
    let root = loop {
        match reader.read_event().map_err(Error::other)? {
            Event::Start(tag) => break tag,
            Event::Empty(tag) => return protected_uid(&tag),
            Event::Eof => return Ok(false),
            _ => (),
        }
    };
    if protected_uid(&root)? {
        return Ok(true);
    }
    let Some(kind) = root.try_get_attribute("type").map_err(Error::other)? else {
        return Ok(false);
    };
    let kind = kind
        .decoded_and_normalized_value(Default::default(), reader.decoder())
        .map_err(Error::other)?;
    let delete = kind == "t-x-d-d";
    if !delete && kind != "b-m-r" {
        return Ok(false);
    }

    let mut depth = 1;
    let mut in_detail = false;
    loop {
        let event = reader.read_event().map_err(Error::other)?;
        match event {
            Event::Start(ref tag) | Event::Empty(ref tag) => {
                if depth == 1 {
                    in_detail = tag.local_name().as_ref() == b"detail";
                }
                // ATAK consumes direct detail links as delete targets, and
                // route links with a position can update existing waypoints.
                if depth == 2
                    && in_detail
                    && tag.local_name().as_ref() == b"link"
                    && (delete
                        || tag
                            .try_get_attribute("point")
                            .map_err(Error::other)?
                            .is_some())
                    && protected_uid(tag)?
                {
                    return Ok(true);
                }
                depth += usize::from(matches!(event, Event::Start(_)));
            }
            Event::End(_) if depth == 1 => return Ok(false),
            Event::End(_) => depth -= 1,
            Event::Eof => return Ok(false),
            _ => (),
        }
    }
}
