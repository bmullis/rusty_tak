//! Outgoing two-peer gRPC transport. No hubs, mission/blob streams or offline replay.
use crate::{encoding, federation::Peer, federation_proto::*, server::Limits, tak_proto};
use bytes::Bytes;
use prost::Message;
use std::{
    io::{self, Read, Write},
    net::{Shutdown, TcpStream},
    sync::{Arc, mpsc},
    time::Duration,
};

fn invalid(error: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

pub(crate) fn encode(xml: &[u8], group: &str, limit: usize) -> io::Result<Vec<u8>> {
    let event = encoding::event_from_xml(xml, limit)?;
    let geo = GeoEvent {
        send_time: event.send_time.try_into().map_err(invalid)?,
        start_time: event.start_time.try_into().map_err(invalid)?,
        stale_time: event.stale_time.try_into().map_err(invalid)?,
        lat: event.lat,
        lon: event.lon,
        hae: event.hae,
        ce: event.ce,
        le: event.le,
        uid: event.uid,
        r#type: event.r#type,
        how: event.how,
        other: format!(
            "<detail>{}</detail>",
            event.detail.map(|d| d.xml_detail).unwrap_or_default()
        ),
        access: event.access,
        caveat: event.caveat,
        releaseable_to: event.releaseable_to,
        ..Default::default()
    };
    frame(
        &FederatedEvent {
            event: Some(geo),
            groups: vec![group.into()],
        },
        limit,
    )
}

fn decode(payload: &[u8], group: &str, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let message = FederatedEvent::decode(payload).map_err(invalid)?;
    // Wire group labels can restrict the configured peer scope, never expand it.
    // Official static-group mode omits labels: the authenticated peer's configured
    // import channel is authoritative. Explicit nonmatching labels still deny.
    if !message.groups.is_empty() && !message.groups.iter().any(|g| g == group) {
        return Ok(None);
    }
    let Some(geo) = message.event else {
        return Ok(None);
    };
    let detail = if geo.other.is_empty() {
        "<detail/>"
    } else {
        &geo.other
    };
    let doc = roxmltree::Document::parse(detail).map_err(invalid)?;
    let root = doc.root_element();
    if !root.has_tag_name("detail") {
        return Err(invalid("expected federation detail"));
    }
    let mut detail = tak_proto::Detail {
        xml_detail: encoding::detail_fragment(root, detail, limit)?,
        ..Default::default()
    };
    detail.track = Some(tak_proto::Track {
        speed: geo.speed,
        course: geo.course,
    });
    if geo.battery >= 0 {
        detail.status = Some(tak_proto::Status {
            battery: geo.battery as u32,
        });
    }
    if !geo.ploc.is_empty() || !geo.palt.is_empty() {
        detail.precision_location = Some(tak_proto::PrecisionLocation {
            geopointsrc: geo.ploc,
            altsrc: geo.palt,
        });
    }
    encoding::to_xml(
        tak_proto::CotEvent {
            send_time: geo.send_time.try_into().map_err(invalid)?,
            start_time: geo.start_time.try_into().map_err(invalid)?,
            stale_time: geo.stale_time.try_into().map_err(invalid)?,
            lat: geo.lat,
            lon: geo.lon,
            hae: geo.hae,
            ce: geo.ce,
            le: geo.le,
            uid: geo.uid,
            r#type: geo.r#type,
            how: geo.how,
            detail: Some(detail),
            access: geo.access,
            caveat: geo.caveat,
            releaseable_to: geo.releaseable_to,
            ..Default::default()
        },
        limit,
    )
    .map(Some)
}

fn frame(message: &impl Message, limit: usize) -> io::Result<Vec<u8>> {
    let size = message.encoded_len();
    if size > limit || size > u32::MAX as usize {
        return Err(invalid("federation frame too large"));
    }
    let mut bytes = Vec::with_capacity(size + 5);
    bytes.push(0); // Compression deliberately unsupported.
    bytes.extend_from_slice(&(size as u32).to_be_bytes());
    message.encode(&mut bytes).map_err(invalid)?;
    Ok(bytes)
}

pub(crate) struct Stream {
    pub socket: TcpStream,
    incoming: mpsc::Receiver<Vec<u8>>,
    outgoing: tokio::sync::mpsc::Sender<Vec<u8>>,
    buffered: io::Cursor<Vec<u8>>,
    group: String,
    limit: usize,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Read for Stream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.buffered.position() as usize == self.buffered.get_ref().len() {
            self.buffered = io::Cursor::new(
                match self.incoming.recv_timeout(Duration::from_millis(25)) {
                    Ok(bytes) => bytes,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(0),
                },
            );
        }
        self.buffered.read(out)
    }
}
impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // Relay writers submit complete XML events. Each queue entry is one bounded gRPC record.
        let frame = encode(bytes, &self.group, self.limit)?;
        self.outgoing
            .try_send(frame)
            .map_err(|_| io::Error::other("federation queue unavailable"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(Shutdown::Both);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(crate) fn connect(
    socket: TcpStream,
    config: Arc<rustls::ClientConfig>,
    hostname: rustls::pki_types::ServerName<'static>,
    peer: Peer,
    limits: Limits,
) -> io::Result<(Stream, Vec<u8>)> {
    let control = socket.try_clone()?;
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let (incoming_tx, incoming) = mpsc::sync_channel(limits.recipient_queue);
    let (outgoing, outgoing_rx) = tokio::sync::mpsc::channel(limits.recipient_queue);
    let group = peer.channel.clone();
    let limit = limits.frame_bytes;
    let timeout = limits.handshake_timeout;
    let worker = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let result = runtime.map_err(io::Error::other).and_then(|runtime| {
            runtime.block_on(async {
                socket.set_nonblocking(true)?;
                let socket = tokio::net::TcpStream::from_std(socket)?;
                let tls = tokio::time::timeout(
                    timeout,
                    tokio_rustls::TlsConnector::from(config).connect(hostname, socket),
                )
                .await
                .map_err(io::Error::other)??;
                if tls.get_ref().1.alpn_protocol() != Some(b"h2") {
                    return Err(invalid("federation requires h2 ALPN"));
                }
                let identity = tls
                    .get_ref()
                    .1
                    .peer_certificates()
                    .and_then(|c| c.first())
                    .ok_or_else(|| invalid("missing peer certificate"))?
                    .to_vec();
                peer.verify(&identity)?;
                let (client, connection) = h2::client::Builder::new()
                    .enable_push(false)
                    .max_header_list_size(8192)
                    .initial_window_size(65535)
                    .handshake(tls)
                    .await
                    .map_err(invalid)?;
                tokio::pin!(connection);
                let exchange = exchange(
                    client,
                    incoming_tx,
                    outgoing_rx,
                    &peer.channel,
                    &limits,
                    &ready_tx,
                    identity,
                );
                tokio::pin!(exchange);
                tokio::select! {
                    result = &mut connection => result.map_err(invalid),
                    result = &mut exchange => result,
                }
            })
        });
        if let Err(error) = result {
            let _ = ready_tx.try_send(Err(error));
        }
    });
    match ready_rx.recv_timeout(timeout) {
        Ok(Ok(identity)) => Ok((
            Stream {
                socket: control,
                incoming,
                outgoing,
                buffered: io::Cursor::new(Vec::new()),
                group,
                limit,
                worker: Some(worker),
            },
            identity,
        )),
        other => {
            let _ = control.shutdown(Shutdown::Both);
            let _ = worker.join();
            Err(match other {
                Ok(Err(e)) => e,
                _ => io::Error::new(io::ErrorKind::TimedOut, "federation setup failed"),
            })
        }
    }
}

async fn request(
    client: &mut h2::client::SendRequest<Bytes>,
    method: &str,
) -> io::Result<(h2::client::ResponseFuture, h2::SendStream<Bytes>)> {
    std::future::poll_fn(|cx| client.poll_ready(cx))
        .await
        .map_err(invalid)?;
    let request = http::Request::builder()
        .method("POST")
        .uri(format!(
            "https://federation/com.atakmap.FederatedChannel/{method}"
        ))
        .header("content-type", "application/grpc")
        .header("te", "trailers")
        .body(())
        .map_err(invalid)?;
    client.send_request(request, false).map_err(invalid)
}

async fn send(stream: &mut h2::SendStream<Bytes>, bytes: Vec<u8>, end: bool) -> io::Result<()> {
    let mut bytes = Bytes::from(bytes);
    while !bytes.is_empty() {
        stream.reserve_capacity(bytes.len());
        let capacity = std::future::poll_fn(|cx| stream.poll_capacity(cx))
            .await
            .ok_or_else(|| invalid("closed federation request"))?
            .map_err(invalid)?;
        let count = capacity.min(bytes.len());
        if count == 0 {
            continue;
        }
        let part = bytes.split_to(count);
        stream
            .send_data(part, end && bytes.is_empty())
            .map_err(invalid)?;
    }
    Ok(())
}

async fn response(response: h2::client::ResponseFuture) -> io::Result<h2::RecvStream> {
    let response = response.await.map_err(invalid)?;
    if response.status() != 200
        || response
            .headers()
            .get("content-type")
            .and_then(|s| s.to_str().ok())
            .is_none_or(|s| !s.starts_with("application/grpc"))
        || response.headers().contains_key("grpc-status")
    {
        return Err(invalid("federation RPC rejected"));
    }
    Ok(response.into_body())
}

async fn receive(
    mut body: h2::RecvStream,
    limit: usize,
    timeout: Duration,
    mut on_message: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut frame = Vec::new();
    let mut deadline = None;
    loop {
        let data = match deadline {
            Some(deadline) => tokio::time::timeout_at(deadline, body.data())
                .await
                .map_err(io::Error::other)?,
            None => body.data().await,
        };
        let Some(data) = data else {
            return Err(invalid("federation RPC ended"));
        };
        let data = data.map_err(invalid)?;
        for byte in data.iter() {
            if frame.is_empty() {
                deadline = Some(tokio::time::Instant::now() + timeout);
            }
            frame.push(*byte);
            if frame[0] != 0 {
                return Err(invalid("compressed federation record"));
            }
            if frame.len() >= 5 {
                let size = u32::from_be_bytes(frame[1..5].try_into().unwrap()) as usize;
                if size > limit {
                    return Err(invalid("federation frame too large"));
                }
                if frame.len() == size + 5 {
                    on_message(&frame[5..])?;
                    frame.clear();
                    deadline = None;
                }
            }
        }
        body.flow_control()
            .release_capacity(data.len())
            .map_err(invalid)?;
    }
}

async fn exchange(
    mut client: h2::client::SendRequest<Bytes>,
    incoming: mpsc::SyncSender<Vec<u8>>,
    mut outgoing: tokio::sync::mpsc::Receiver<Vec<u8>>,
    group: &str,
    limits: &Limits,
    ready: &mpsc::SyncSender<io::Result<Vec<u8>>>,
    identity: Vec<u8>,
) -> io::Result<()> {
    let (events, mut subscription_body) = request(&mut client, "ClientEventStream").await?;
    let subscription = Subscription {
        identity: Some(Identity {
            name: "rusty-tak".into(),
            uid: "rusty-tak".into(),
            server_id: "rusty-tak-two-peer".into(),
            kind: 3,
        }),
        // Official uses this protocol compatibility version to finish unary health RPCs.
        version: Some(Version { major: 5, minor: 7 }),
    };
    send(
        &mut subscription_body,
        frame(&subscription, limits.frame_bytes)?,
        true,
    )
    .await?;
    let (ack, mut sender) = request(&mut client, "ServerEventStream").await?;
    let read = async {
        let body = response(events).await?;
        receive(body, limits.frame_bytes, limits.frame_timeout, |payload| {
            if let Some(xml) = decode(payload, group, limits.frame_bytes)? {
                incoming
                    .try_send(xml)
                    .map_err(|_| invalid("federation recipient queue full"))?;
            }
            Ok(())
        })
        .await
    };
    let ack = async {
        let body = response(ack).await?;
        let mut announced = false;
        receive(body, limits.frame_bytes, limits.frame_timeout, |payload| {
            let subscription = Subscription::decode(payload).map_err(invalid)?;
            if subscription
                .identity
                .as_ref()
                .is_none_or(|id| id.kind != 2 || id.server_id.is_empty())
            {
                return Err(invalid("invalid federation subscription acknowledgement"));
            }
            if !announced {
                ready.try_send(Ok(identity.clone())).map_err(invalid)?;
                announced = true;
            }
            Ok(())
        })
        .await
    };
    let write = async {
        while let Some(bytes) = outgoing.recv().await {
            tokio::time::timeout(limits.write_timeout, send(&mut sender, bytes, false))
                .await
                .map_err(io::Error::other)??;
        }
        Ok(())
    };
    let health = async {
        loop {
            // The pinned reference expires event subscriptions without HealthCheck.
            tokio::time::sleep(Duration::from_secs(5)).await;
            tokio::time::timeout(limits.handshake_timeout, async {
                let (reply, mut body) = request(&mut client, "HealthCheck").await?;
                send(&mut body, frame(&Health { status: 1 }, 64)?, true).await?;
                let mut body = response(reply).await?;
                let mut bytes = Vec::new();
                while let Some(data) = body.data().await {
                    let data = data.map_err(invalid)?;
                    if bytes.len() + data.len() > 64 {
                        return Err(invalid("health response too large"));
                    }
                    bytes.extend_from_slice(&data);
                    body.flow_control()
                        .release_capacity(data.len())
                        .map_err(invalid)?;
                }
                let trailers = body
                    .trailers()
                    .await
                    .map_err(invalid)?
                    .ok_or_else(|| invalid("missing health status"))?;
                if trailers
                    .get("grpc-status")
                    .is_none_or(|status| status != "0")
                    || bytes.len() < 5
                    || bytes[0] != 0
                    || u32::from_be_bytes(bytes[1..5].try_into().unwrap()) as usize
                        != bytes.len() - 5
                    || Health::decode(&bytes[5..]).map_err(invalid)?.status != 1
                {
                    return Err(invalid("federation is not serving"));
                }
                Ok(())
            })
            .await
            .map_err(io::Error::other)??;
        }
        #[allow(unreachable_code)]
        Ok(())
    };
    tokio::select! { result = read => result, result = ack => result, result = write => result, result = health => result }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<u8> {
        br#"<event xmlns:u="urn:unknown" uid="federation-fixture" type="a-f-G" how="m-g" time="2026-12-09T00:00:00Z" start="2026-12-09T00:00:00Z" stale="2026-12-10T00:00:00Z"><point lat="35.125" lon="-110.25" hae="100" ce="10" le="10"/><detail><u:custom value="preserved"/></detail></event>"#.to_vec()
    }

    #[test]
    fn official_mapping_preserves_unknown_detail_and_scopes_static_groups() {
        let encoded = encode(&fixture(), "allowed", 4096).unwrap();
        let message = FederatedEvent::decode(&encoded[5..]).unwrap();
        let geo = message.event.as_ref().unwrap();
        assert_eq!(geo.uid, "federation-fixture");
        assert_eq!((geo.lat, geo.lon), (35.125, -110.25));
        assert!(geo.other.starts_with("<detail>"));
        assert!(decode(&encoded[5..], "denied", 4096).unwrap().is_none());
        for groups in [vec!["allowed".into()], vec![]] {
            let mut message = message.clone();
            message.groups = groups;
            let xml = decode(&message.encode_to_vec(), "allowed", 4096)
                .unwrap()
                .unwrap();
            let text = std::str::from_utf8(&xml).unwrap();
            let doc = roxmltree::Document::parse(text).unwrap();
            assert!(
                doc.descendants()
                    .any(|n| n.has_tag_name(("urn:unknown", "custom"))
                        && n.attribute("value") == Some("preserved"))
            );
        }
        assert!(encode(&fixture(), "allowed", 32).is_err());
        let mut message = message;
        message.event.as_mut().unwrap().other = "<detail/><event/>".into();
        assert!(decode(&message.encode_to_vec(), "allowed", 4096).is_err());
    }

    async fn chunks(chunks: Vec<(u64, Vec<u8>)>, limit: usize) -> (Vec<Vec<u8>>, io::Result<()>) {
        let (client_io, server_io) = tokio::io::duplex(4096);
        let server = tokio::spawn(async move {
            let mut connection = h2::server::handshake(server_io).await.unwrap();
            let mut chunks = Some(chunks);
            while let Some(request) = connection.accept().await {
                let (_, mut respond) = request.unwrap();
                let chunks = chunks.take().unwrap();
                tokio::spawn(async move {
                    let mut body = respond
                        .send_response(
                            http::Response::builder()
                                .header("content-type", "application/grpc")
                                .body(())
                                .unwrap(),
                            false,
                        )
                        .unwrap();
                    for (delay, bytes) in chunks {
                        tokio::time::sleep(Duration::from_millis(delay)).await;
                        if body.send_data(Bytes::from(bytes), false).is_err() {
                            return;
                        }
                    }
                    let _ = body.send_data(Bytes::new(), true);
                });
            }
        });
        let (mut client, connection) = h2::client::handshake(client_io).await.unwrap();
        let driver = tokio::spawn(connection);
        let (reply, _) = request(&mut client, "ClientEventStream").await.unwrap();
        let body = response(reply).await.unwrap();
        let mut records = Vec::new();
        let result = receive(body, limit, Duration::from_millis(30), |message| {
            records.push(message.to_vec());
            Ok(())
        })
        .await;
        server.abort();
        driver.abort();
        (records, result)
    }

    #[tokio::test]
    async fn h2_records_handle_fragmentation_coalescing_limits_and_deadlines() {
        let record = vec![0, 0, 0, 0, 1, 42];
        let mut tail = record[2..].to_vec();
        tail.extend_from_slice(&record);
        // Idle time exceeds frame deadline; partial record time does not.
        let (records, result) = chunks(vec![(60, record[..2].to_vec()), (1, tail)], 16).await;
        assert_eq!(records, [vec![42], vec![42]]);
        assert!(result.is_err()); // EOF ends the persistent RPC.
        let (_, error) = chunks(vec![(0, vec![0, 0, 0, 1, 0])], 16).await;
        assert!(error.unwrap_err().to_string().contains("too large"));
        let (_, error) = chunks(vec![(0, vec![1])], 16).await;
        assert!(error.unwrap_err().to_string().contains("compressed"));
        let (records, error) = chunks(
            vec![(0, record[..2].to_vec()), (100, record[2..].to_vec())],
            16,
        )
        .await;
        assert!(records.is_empty());
        assert!(error.unwrap_err().to_string().contains("deadline"));
    }
}
