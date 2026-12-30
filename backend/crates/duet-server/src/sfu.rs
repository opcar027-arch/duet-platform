use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::{mpsc, Mutex, Notify, RwLock};
use webrtc::api::interceptor_registry::register_default_interceptors;
use webrtc::api::media_engine::MediaEngine;
use webrtc::api::{APIBuilder, API};
use webrtc::ice_transport::ice_candidate::RTCIceCandidateInit;
use webrtc::ice_transport::ice_server::RTCIceServer;
use webrtc::interceptor::registry::Registry;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;
use webrtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication;
use webrtc::rtp_transceiver::rtp_codec::RTCRtpCodecCapability;
use webrtc::rtp_transceiver::rtp_transceiver_direction::RTCRtpTransceiverDirection;
use webrtc::rtp_transceiver::{RTCRtpTransceiver, RTCRtpTransceiverInit};
use webrtc::track::track_local::track_local_static_rtp::TrackLocalStaticRTP;
use webrtc::track::track_local::{TrackLocal, TrackLocalWriter};
use webrtc::track::track_remote::TrackRemote;

use crate::config::IceServer;

#[derive(Debug, Clone)]
pub struct PublishedTrack {
    pub publisher_peer_id: String,
    pub track_key: String, // e.g. "{peer_id}:audio", "{peer_id}:camera", "{peer_id}:screen"
    pub source: String,    // "audio" | "camera" | "screen"
    pub stream_id: String,
    pub local_track: Arc<TrackLocalStaticRTP>,
    pub remote_ssrc: u32,
}

#[derive(Clone)]
pub struct SfuPeerHandle {
    pub peer_id: String,
    pub pc: Arc<webrtc::peer_connection::RTCPeerConnection>,
    pub ws_tx: mpsc::UnboundedSender<String>,
    pub subscribed_keys:
        Arc<Mutex<HashMap<String, Arc<webrtc::rtp_transceiver::rtp_sender::RTCRtpSender>>>>,
    pub negotiate_lock: Arc<Mutex<()>>,
    pub dirty: Arc<AtomicBool>,
    pub answer_notify: Arc<Notify>,
    pub pending_ice: Arc<Mutex<Vec<RTCIceCandidateInit>>>,
    pub has_remote_desc: Arc<Mutex<bool>>,
    pub video_mid_map: Arc<RwLock<Vec<String>>>,
}

pub struct RoomSfu {
    pub meeting_id: String,
    pub peers: RwLock<HashMap<String, SfuPeerHandle>>,
    pub published: RwLock<HashMap<String, PublishedTrack>>,
}

pub struct SfuEngine {
    api: Arc<API>,
    pub rooms: RwLock<HashMap<String, Arc<RoomSfu>>>,
}

impl SfuEngine {
    pub fn new() -> Result<Self, webrtc::Error> {
        let mut m = MediaEngine::default();
        m.register_default_codecs()?;
        let mut registry = Registry::new();
        registry = register_default_interceptors(registry, &mut m)?;
        let api = APIBuilder::new()
            .with_media_engine(m)
            .with_interceptor_registry(registry)
            .build();
        Ok(Self {
            api: Arc::new(api),
            rooms: RwLock::new(HashMap::new()),
        })
    }

    pub async fn get_or_create_room(&self, meeting_id: &str) -> Arc<RoomSfu> {
        {
            let rooms = self.rooms.read().await;
            if let Some(r) = rooms.get(meeting_id) {
                return r.clone();
            }
        }
        let mut rooms = self.rooms.write().await;
        rooms
            .entry(meeting_id.to_string())
            .or_insert_with(|| {
                Arc::new(RoomSfu {
                    meeting_id: meeting_id.to_string(),
                    peers: RwLock::new(HashMap::new()),
                    published: RwLock::new(HashMap::new()),
                })
            })
            .clone()
    }

    pub async fn remove_room(&self, meeting_id: &str) {
        let room = {
            let mut rooms = self.rooms.write().await;
            rooms.remove(meeting_id)
        };
        if let Some(room) = room {
            let peers: Vec<SfuPeerHandle> = {
                let mut guard = room.peers.write().await;
                guard.drain().map(|(_, v)| v).collect()
            };
            room.published.write().await.clear();
            for p in peers {
                p.answer_notify.notify_waiters();
                let _ = p.pc.close().await;
            }
        }
    }

    pub async fn create_peer(
        &self,
        room: Arc<RoomSfu>,
        peer_id: String,
        ws_tx: mpsc::UnboundedSender<String>,
        ice_servers: Vec<IceServer>,
    ) -> Result<SfuPeerHandle, webrtc::Error> {
        let rtc_ice: Vec<RTCIceServer> = ice_servers
            .into_iter()
            .map(|s| RTCIceServer {
                urls: s.urls,
                username: s.username.unwrap_or_default(),
                credential: s.credential.unwrap_or_default(),
                ..Default::default()
            })
            .collect();

        let config = RTCConfiguration {
            ice_servers: rtc_ice,
            ..Default::default()
        };

        let pc = Arc::new(self.api.new_peer_connection(config).await?);

        let handle = SfuPeerHandle {
            peer_id: peer_id.clone(),
            pc: pc.clone(),
            ws_tx: ws_tx.clone(),
            subscribed_keys: Arc::new(Mutex::new(HashMap::new())),
            negotiate_lock: Arc::new(Mutex::new(())),
            dirty: Arc::new(AtomicBool::new(false)),
            answer_notify: Arc::new(Notify::new()),
            pending_ice: Arc::new(Mutex::new(Vec::new())),
            has_remote_desc: Arc::new(Mutex::new(false)),
            video_mid_map: Arc::new(RwLock::new(Vec::new())),
        };

        // Trickle ICE candidates to client
        {
            let ws_tx_ice = ws_tx.clone();
            pc.on_ice_candidate(Box::new(move |cand| {
                let tx = ws_tx_ice.clone();
                Box::pin(async move {
                    if let Some(c) = cand {
                        if let Ok(json_init) = c.to_json() {
                            let msg = serde_json::json!({
                                "type": "ice_candidate",
                                "candidate": json_init,
                            });
                            let _ = tx.send(msg.to_string());
                        }
                    }
                })
            }));
        }

        // Observe connection state
        {
            let ws_tx_state = ws_tx.clone();
            pc.on_peer_connection_state_change(Box::new(move |st: RTCPeerConnectionState| {
                let tx = ws_tx_state.clone();
                Box::pin(async move {
                    let msg = serde_json::json!({
                        "type": "rtc_state",
                        "state": format!("{st:?}").to_lowercase(),
                    });
                    let _ = tx.send(msg.to_string());
                })
            }));
        }

        // Incoming tracks from this publisher -> forward RTP to all other peers in room
        {
            let room_clone = room.clone();
            let publisher_id = peer_id.clone();
            let handle_clone = handle.clone();
            let pc_for_pli = Arc::downgrade(&pc);

            pc.on_track(Box::new(
                move |track: Arc<TrackRemote>,
                      _receiver,
                      transceiver: Arc<RTCRtpTransceiver>| {
                    let room = room_clone.clone();
                    let pub_id = publisher_id.clone();
                    let h = handle_clone.clone();
                    let pc_weak = pc_for_pli.clone();

                    Box::pin(async move {
                        let codec = track.codec();
                        let kind_str = track.kind().to_string();
                        let mid = transceiver.mid();
                        let source = if kind_str == "audio" {
                            "audio".to_string()
                        } else {
                            let mids = h.video_mid_map.read().await;
                            let is_screen = mid.as_ref().is_some_and(|mid_s| {
                                mids.get(1).is_some_and(|m| m.as_str() == mid_s.as_str())
                            });
                            if is_screen {
                                "screen".to_string()
                            } else {
                                "camera".to_string()
                            }
                        };

                        let stream_id = if source == "screen" {
                            format!("duet-screen-{pub_id}")
                        } else {
                            format!("duet-{pub_id}")
                        };
                        let track_id = format!("{source}-{pub_id}");
                        let track_key = format!("{pub_id}:{source}");

                        let local_track = Arc::new(TrackLocalStaticRTP::new(
                            RTCRtpCodecCapability {
                                mime_type: codec.capability.mime_type.clone(),
                                clock_rate: codec.capability.clock_rate,
                                channels: codec.capability.channels,
                                sdp_fmtp_line: codec.capability.sdp_fmtp_line.clone(),
                                rtcp_feedback: codec.capability.rtcp_feedback.clone(),
                            },
                            track_id,
                            stream_id.clone(),
                        ));

                        let remote_ssrc = track.ssrc();
                        let pub_track = PublishedTrack {
                            publisher_peer_id: pub_id.clone(),
                            track_key: track_key.clone(),
                            source: source.clone(),
                            stream_id,
                            local_track: local_track.clone(),
                            remote_ssrc,
                        };

                        tracing::info!(
                            "SFU on_track: peer={} kind={} source={} mid={:?} codec={} ssrc={}",
                            pub_id,
                            kind_str,
                            source,
                            mid,
                            codec.capability.mime_type,
                            track.ssrc()
                        );

                        {
                            let mut published = room.published.write().await;
                            published.insert(track_key.clone(), pub_track);
                        }

                        // Trigger serialized sync on all other peers in room
                        let other_peers: Vec<SfuPeerHandle> = {
                            let peers = room.peers.read().await;
                            peers
                                .values()
                                .filter(|p| p.peer_id != pub_id)
                                .cloned()
                                .collect()
                        };
                        for peer in other_peers {
                            let r = room.clone();
                            tokio::spawn(async move {
                                Self::trigger_peer_sync(r, peer).await;
                            });
                        }

                        // Periodic PLI for video so subscribers always get keyframes cleanly
                        if kind_str == "video" {
                            let pc_pli = pc_weak.clone();
                            tokio::spawn(async move {
                                let mut interval =
                                    tokio::time::interval(std::time::Duration::from_secs(2));
                                loop {
                                    interval.tick().await;
                                    let Some(pc_up) = pc_pli.upgrade() else {
                                        break;
                                    };
                                    if pc_up.connection_state() == RTCPeerConnectionState::Closed {
                                        break;
                                    }
                                    let _ = pc_up
                                        .write_rtcp(&[Box::new(PictureLossIndication {
                                            sender_ssrc: 0,
                                            media_ssrc: remote_ssrc,
                                        })])
                                        .await;
                                }
                            });
                        }

                        // Forward RTP packets in an independent task so on_track returns immediately
                        // and releases webrtc-rs's on_track_handler mutex for subsequent tracks.
                        tokio::spawn(async move {
                            while let Ok((rtp_packet, _)) = track.read_rtp().await {
                                if let Err(err) = local_track.write_rtp(&rtp_packet).await {
                                    tracing::trace!(
                                        "write_rtp ended for {}: {}",
                                        track_key,
                                        err
                                    );
                                }
                            }
                        });
                    })
                },
            ));
        }

        // Register peer in room
        {
            let mut peers = room.peers.write().await;
            if let Some(old) = peers.insert(peer_id.clone(), handle.clone()) {
                old.answer_notify.notify_waiters();
                let _ = old.pc.close().await;
            }
        }

        Ok(handle)
    }

    pub async fn handle_client_offer(
        room: &Arc<RoomSfu>,
        peer: &SfuPeerHandle,
        sdp: String,
        video_mids: Vec<String>,
    ) -> Result<(), String> {
        if !video_mids.is_empty() {
            let mut map = peer.video_mid_map.write().await;
            *map = video_mids;
        }

        {
            let _guard = peer.negotiate_lock.lock().await;
            let offer = RTCSessionDescription::offer(sdp).map_err(|e| e.to_string())?;
            peer.pc
                .set_remote_description(offer)
                .await
                .map_err(|e| e.to_string())?;
            *peer.has_remote_desc.lock().await = true;

            // Flush queued remote ICE candidates
            let queued: Vec<RTCIceCandidateInit> = {
                let mut q = peer.pending_ice.lock().await;
                q.drain(..).collect()
            };
            for c in queued {
                let _ = peer.pc.add_ice_candidate(c).await;
            }

            let answer = peer
                .pc
                .create_answer(None)
                .await
                .map_err(|e| e.to_string())?;
            let answer_sdp = answer.sdp.clone();
            peer.pc
                .set_local_description(answer)
                .await
                .map_err(|e| e.to_string())?;

            let _ = peer.ws_tx.send(
                serde_json::json!({
                    "type": "rtc_answer",
                    "sdp": answer_sdp,
                })
                .to_string(),
            );
        }

        // Now push all existing room tracks via clean server-initiated rtc_offer
        let r = room.clone();
        let p = peer.clone();
        tokio::spawn(async move {
            Self::trigger_peer_sync(r, p).await;
        });

        Ok(())
    }

    pub async fn handle_client_answer(peer: &SfuPeerHandle, sdp: String) -> Result<(), String> {
        let answer = RTCSessionDescription::answer(sdp).map_err(|e| e.to_string())?;
        let res = peer
            .pc
            .set_remote_description(answer)
            .await
            .map_err(|e| e.to_string());
        *peer.has_remote_desc.lock().await = true;

        let queued: Vec<RTCIceCandidateInit> = {
            let mut q = peer.pending_ice.lock().await;
            q.drain(..).collect()
        };
        for c in queued {
            let _ = peer.pc.add_ice_candidate(c).await;
        }
        peer.answer_notify.notify_one();
        res
    }

    pub async fn handle_client_ice(
        peer: &SfuPeerHandle,
        cand: RTCIceCandidateInit,
    ) -> Result<(), String> {
        if *peer.has_remote_desc.lock().await {
            peer.pc
                .add_ice_candidate(cand)
                .await
                .map_err(|e| e.to_string())
        } else {
            peer.pending_ice.lock().await.push(cand);
            Ok(())
        }
    }

    /// Serialized, batched track synchronization for a single peer.
    /// Guarantees only one server-initiated offer is in flight at a time and waits for `rtc_answer`.
    pub async fn trigger_peer_sync(room: Arc<RoomSfu>, peer: SfuPeerHandle) {
        let was_dirty = peer.dirty.swap(true, Ordering::AcqRel);
        if was_dirty {
            // A sync loop is already scheduled or waiting for the lock and will pick up changes.
            return;
        }

        let _guard = peer.negotiate_lock.lock().await;
        loop {
            peer.dirty.store(false, Ordering::Release);

            if !*peer.has_remote_desc.lock().await {
                break;
            }
            if peer.pc.connection_state() == RTCPeerConnectionState::Closed {
                break;
            }

            let desired: HashMap<String, PublishedTrack> = {
                let published = room.published.read().await;
                published
                    .iter()
                    .filter(|(_, t)| t.publisher_peer_id != peer.peer_id)
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            };

            let mut changed = false;
            let mut added_tracks = Vec::new();
            {
                let mut subs = peer.subscribed_keys.lock().await;

                // Remove stale tracks
                let to_remove: Vec<String> = subs
                    .keys()
                    .filter(|k| !desired.contains_key(*k))
                    .cloned()
                    .collect();
                for k in to_remove {
                    if let Some(sender) = subs.remove(&k) {
                        if peer.pc.remove_track(&sender).await.is_ok() {
                            changed = true;
                        }
                    }
                }

                // Add missing tracks
                for (k, pt) in &desired {
                    if !subs.contains_key(k) {
                        let track_trait =
                            Arc::clone(&pt.local_track) as Arc<dyn TrackLocal + Send + Sync>;
                        let add_res = match peer.pc.add_track(Arc::clone(&track_trait)).await {
                            Ok(sender) => Ok(sender),
                            Err(_) => {
                                match peer
                                    .pc
                                    .add_transceiver_from_track(
                                        track_trait,
                                        Some(RTCRtpTransceiverInit {
                                            direction: RTCRtpTransceiverDirection::Sendonly,
                                            send_encodings: vec![],
                                        }),
                                    )
                                    .await
                                {
                                    Ok(tr) => Ok(tr.sender().await),
                                    Err(e) => Err(e),
                                }
                            }
                        };
                        match add_res {
                            Ok(sender) => {
                                tracing::info!(
                                    "SFU add_track ok: to_peer={} track_key={} mime={}",
                                    peer.peer_id,
                                    k,
                                    pt.local_track.codec().mime_type
                                );
                                subs.insert(k.clone(), sender);
                                changed = true;
                                added_tracks.push(pt.clone());
                                let _ = peer.ws_tx.send(
                                    serde_json::json!({
                                        "type": "track_map",
                                        "stream_id": pt.stream_id,
                                        "peer_id": pt.publisher_peer_id,
                                        "source": pt.source,
                                    })
                                    .to_string(),
                                );
                            }
                            Err(err) => {
                                tracing::warn!(
                                    "SFU add_track FAILED: to_peer={} track_key={} err={}",
                                    peer.peer_id,
                                    k,
                                    err
                                );
                            }
                        }
                    }
                }
            }

            if changed {
                match peer.pc.create_offer(None).await {
                    Ok(offer) => {
                        let sdp = offer.sdp.clone();
                        if let Err(err) = peer.pc.set_local_description(offer).await {
                            tracing::warn!(
                                "SFU set_local_description FAILED: peer={} err={}",
                                peer.peer_id,
                                err
                            );
                        } else {
                            let _ = peer.ws_tx.send(
                                serde_json::json!({
                                    "type": "rtc_offer",
                                    "sdp": sdp,
                                })
                                .to_string(),
                            );
                            // Wait for client's rtc_answer before sending any subsequent offer
                            let _ = tokio::time::timeout(
                                std::time::Duration::from_secs(5),
                                peer.answer_notify.notified(),
                            )
                            .await;
                        }
                    }
                    Err(err) => {
                        tracing::warn!(
                            "SFU create_offer FAILED: peer={} err={}",
                            peer.peer_id,
                            err
                        );
                    }
                }

                // Request keyframes for newly attached video tracks
                if !added_tracks.is_empty() {
                    let peers_read = room.peers.read().await;
                    for pt in &added_tracks {
                        if pt.source != "audio" {
                            if let Some(pub_peer) = peers_read.get(&pt.publisher_peer_id) {
                                let _ = pub_peer
                                    .pc
                                    .write_rtcp(&[Box::new(PictureLossIndication {
                                        sender_ssrc: 0,
                                        media_ssrc: pt.remote_ssrc,
                                    })])
                                    .await;
                            }
                        }
                    }
                }
            }

            if !peer.dirty.load(Ordering::Acquire) {
                break;
            }
        }
    }

    pub async fn remove_peer(&self, meeting_id: &str, peer_id: &str) {
        let Some(room) = self.rooms.read().await.get(meeting_id).cloned() else {
            return;
        };

        let removed_peer = {
            let mut peers = room.peers.write().await;
            peers.remove(peer_id)
        };
        if let Some(p) = removed_peer {
            p.answer_notify.notify_waiters();
            let _ = p.pc.close().await;
        }

        {
            let mut published = room.published.write().await;
            published.retain(|_, t| t.publisher_peer_id != peer_id);
        }

        let remaining: Vec<SfuPeerHandle> = room.peers.read().await.values().cloned().collect();
        for p in remaining {
            let r = room.clone();
            tokio::spawn(async move {
                Self::trigger_peer_sync(r, p).await;
            });
        }
    }
}
