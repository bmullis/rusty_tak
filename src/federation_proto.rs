//! Narrow field subset of official 5.7 fig.proto, commit 5187abd46d827d37cfc5708805eced197a837e49.
#[derive(Clone, PartialEq, prost::Message)]
pub struct FederatedEvent {
    #[prost(message, optional, tag = "1")]
    pub event: Option<GeoEvent>,
    #[prost(string, repeated, tag = "3")]
    pub groups: Vec<String>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct GeoEvent {
    #[prost(int64, tag = "1")]
    pub send_time: i64,
    #[prost(int64, tag = "2")]
    pub start_time: i64,
    #[prost(int64, tag = "3")]
    pub stale_time: i64,
    #[prost(double, tag = "4")]
    pub lat: f64,
    #[prost(double, tag = "5")]
    pub lon: f64,
    #[prost(double, tag = "6")]
    pub hae: f64,
    #[prost(double, tag = "7")]
    pub ce: f64,
    #[prost(double, tag = "8")]
    pub le: f64,
    #[prost(string, tag = "9")]
    pub uid: String,
    #[prost(string, tag = "10")]
    pub r#type: String,
    #[prost(string, tag = "11")]
    pub how: String,
    #[prost(string, tag = "12")]
    pub other: String,
    #[prost(int32, tag = "13")]
    pub battery: i32,
    #[prost(string, tag = "14")]
    pub ploc: String,
    #[prost(string, tag = "15")]
    pub palt: String,
    #[prost(double, tag = "20")]
    pub speed: f64,
    #[prost(double, tag = "21")]
    pub course: f64,
    #[prost(string, tag = "27")]
    pub access: String,
    #[prost(string, tag = "28")]
    pub caveat: String,
    #[prost(string, tag = "29")]
    pub releaseable_to: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Identity {
    #[prost(string, tag = "1")]
    pub name: String,
    #[prost(string, tag = "2")]
    pub uid: String,
    #[prost(int32, tag = "4")]
    pub kind: i32,
    #[prost(string, tag = "5")]
    pub server_id: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Subscription {
    #[prost(message, optional, tag = "1")]
    pub identity: Option<Identity>,
    #[prost(message, optional, tag = "3")]
    pub version: Option<Version>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Version {
    #[prost(int64, tag = "1")]
    pub major: i64,
    #[prost(int64, tag = "2")]
    pub minor: i64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Health {
    #[prost(int32, tag = "1")]
    pub status: i32,
}
