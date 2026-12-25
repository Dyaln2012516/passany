// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::{Arc, Once, RwLock};
use std::time::Duration;

use crate::proto::{decode, encode, encode_cached, Msg};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::DigitallySignedStruct;
use sha2::{Digest, Sha256};

static CRYPTO: Once = Once::new();

fn install_crypto() {
    CRYPTO.call_once(|| {
        // ring has no post-quantum KEX. It is enough for TLS 1.3 on every target
        // and keeps the idle process smaller than aws-lc.
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let _ = provider.install_default();
    });
}

#[allow(deprecated)]
fn ring_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

pub fn hex_fp(fp: &[u8]) -> String {
    const HEX: &[u8] = b"0123456789abcdef";
    let mut s = String::with_capacity(fp.len() * 2);
    for b in fp {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0xf) as usize] as char);
    }
    s
}

pub fn parse_fp(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

#[derive(Clone, Debug)]
pub struct Identity {
    pub cert_der: Vec<u8>,
    pub key_der: Vec<u8>,
    pub fingerprint: [u8; 32],
}

impl Identity {
    pub fn generate() -> Result<Self, String> {
        let key = rcgen::KeyPair::generate().map_err(|e| e.to_string())?;
        let params =
            rcgen::CertificateParams::new(vec!["passany".into()]).map_err(|e| e.to_string())?;
        let cert = params.self_signed(&key).map_err(|e| e.to_string())?;
        let cert_der = cert.der().to_vec();
        let key_der = key.serialize_der();
        Ok(Self::from_parts(cert_der, key_der))
    }

    pub fn from_parts(cert_der: Vec<u8>, key_der: Vec<u8>) -> Self {
        let fingerprint = sha256(&cert_der);
        Self {
            cert_der,
            key_der,
            fingerprint,
        }
    }
}

#[derive(Debug)]
struct TrustInner {
    pinned: HashSet<[u8; 32]>,
    pairing: bool,
}

#[derive(Clone, Debug)]
struct Trust {
    inner: Arc<RwLock<TrustInner>>,
}

impl Trust {
    fn allows(&self, fp: [u8; 32]) -> bool {
        let g = self.inner.read().expect("trust");
        g.pairing || g.pinned.contains(&fp)
    }
}

#[derive(Debug)]
struct PinVerifier {
    trust: Trust,
}

impl PinVerifier {
    fn decide(&self, cert: &CertificateDer<'_>) -> Result<(), rustls::Error> {
        let fp = sha256(cert.as_ref());
        if self.trust.allows(fp) {
            Ok(())
        } else {
            Err(rustls::Error::General("untrusted peer".into()))
        }
    }

    fn verify13(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &ring_provider().signature_verification_algorithms,
        )
    }

    fn verify12(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &ring_provider().signature_verification_algorithms,
        )
    }

    fn schemes(&self) -> Vec<rustls::SignatureScheme> {
        ring_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

impl rustls::client::danger::ServerCertVerifier for PinVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        self.decide(end_entity)?;
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.verify12(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.verify13(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.schemes()
    }
}

impl rustls::server::danger::ClientCertVerifier for PinVerifier {
    fn root_hint_subjects(&self) -> &[rustls::DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::server::danger::ClientCertVerified, rustls::Error> {
        self.decide(end_entity)?;
        Ok(rustls::server::danger::ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.verify12(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.verify13(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.schemes()
    }
}

fn transport() -> Arc<quinn::TransportConfig> {
    let mut t = quinn::TransportConfig::default();
    // Mouse/key datagrams are tiny but bursty; a larger send buffer avoids
    // ExtremelyLimited drops under Wi-Fi spikes (absolute coords recover next packet).
    t.datagram_receive_buffer_size(Some(512 * 1024));
    t.datagram_send_buffer_size(512 * 1024);
    t.max_concurrent_uni_streams(64u32.into());
    t.max_concurrent_bidi_streams(8u32.into());
    // Wi-Fi roaming and Windows adapter handoff can pause packets for several
    // seconds while the endpoint remains usable. Four seconds caused a live
    // control session to be torn down during a short, recoverable pause. Keep
    // the keep-alive at one second, but give the path enough time to recover
    // before declaring the connection dead.
    if let Ok(idle) = Duration::from_secs(15).try_into() {
        t.max_idle_timeout(Some(idle));
    }
    t.keep_alive_interval(Some(Duration::from_secs(1)));
    // Cap what one stream may have in flight, so a file stream can't pile up
    // much data ahead of input. The sender also paces by delay (net.rs).
    t.stream_receive_window((512 * 1024u32).into());
    Arc::new(t)
}

#[derive(Clone)]
pub struct Node {
    endpoint: quinn::Endpoint,
    identity: Identity,
    trust: Trust,
}

impl Node {
    pub fn bind(addr: SocketAddr, identity: Identity) -> Result<Self, String> {
        install_crypto();
        let trust = Trust {
            inner: Arc::new(RwLock::new(TrustInner {
                pinned: HashSet::new(),
                pairing: false,
            })),
        };
        let verifier = Arc::new(PinVerifier {
            trust: trust.clone(),
        });
        let provider = Arc::new(ring_provider());
        let cert = CertificateDer::from(identity.cert_der.clone());
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(identity.key_der.clone()));

        let mut server_crypto = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| e.to_string())?
            .with_client_cert_verifier(verifier.clone())
            .with_single_cert(vec![cert.clone()], key.clone_key())
            .map_err(|e| e.to_string())?;
        server_crypto.alpn_protocols = vec![b"passany".to_vec()];

        let mut server = quinn::ServerConfig::with_crypto(Arc::new(
            quinn::crypto::rustls::QuicServerConfig::try_from(server_crypto)
                .map_err(|e| e.to_string())?,
        ));
        let transport = transport();
        server.transport_config(transport.clone());

        let mut client_crypto = rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| e.to_string())?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_client_auth_cert(vec![cert], key)
            .map_err(|e| e.to_string())?;
        client_crypto.alpn_protocols = vec![b"passany".to_vec()];

        let mut client = quinn::ClientConfig::new(Arc::new(
            quinn::crypto::rustls::QuicClientConfig::try_from(client_crypto)
                .map_err(|e| e.to_string())?,
        ));
        client.transport_config(transport);

        let mut endpoint = quinn::Endpoint::server(server, addr).map_err(|e| e.to_string())?;
        endpoint.set_default_client_config(client);
        Ok(Self {
            endpoint,
            identity,
            trust,
        })
    }

    pub fn fingerprint(&self) -> [u8; 32] {
        self.identity.fingerprint
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    pub fn local_addr(&self) -> Result<SocketAddr, String> {
        self.endpoint.local_addr().map_err(|e| e.to_string())
    }

    pub fn trust(&self, fp: [u8; 32]) {
        self.trust.inner.write().expect("trust").pinned.insert(fp);
    }

    pub fn is_trusted(&self, fp: [u8; 32]) -> bool {
        self.trust.inner.read().expect("trust").pinned.contains(&fp)
    }

    pub fn set_pairing(&self, on: bool) {
        self.trust.inner.write().expect("trust").pairing = on;
    }

    pub async fn connect(&self, addr: SocketAddr) -> Result<quinn::Connection, String> {
        self.endpoint
            .connect(addr, "passany")
            .map_err(|e| e.to_string())?
            .await
            .map_err(|e| e.to_string())
    }

    /// Next incoming connection attempt, before its handshake. Cancel-safe, so
    /// it can sit in a select! loop; finish the handshake in its own task.
    pub async fn accept_incoming(&self) -> Option<quinn::Incoming> {
        self.endpoint.accept().await
    }

    pub async fn accept(&self) -> Result<quinn::Connection, String> {
        let incoming = self
            .endpoint
            .accept()
            .await
            .ok_or_else(|| "endpoint closed".to_string())?;
        incoming.await.map_err(|e| e.to_string())
    }
}

pub async fn send_msg(conn: &quinn::Connection, msg: &Msg) -> Result<(), String> {
    let mut send = conn.open_uni().await.map_err(|e| e.to_string())?;
    let body = encode(msg)?;
    send.write_all(&body).await.map_err(|e| e.to_string())?;
    send.finish().map_err(|e| e.to_string())?;
    Ok(())
}

pub async fn recv_msg(conn: &quinn::Connection) -> Result<Msg, String> {
    let mut recv = conn.accept_uni().await.map_err(|e| e.to_string())?;
    let body = recv
        .read_to_end(16 * 1024 * 1024)
        .await
        .map_err(|e| e.to_string())?;
    decode(&body)
}

pub fn send_dgram(conn: &quinn::Connection, msg: &Msg) -> Result<(), String> {
    conn.send_datagram(encode_cached(msg)?.into())
        .map_err(|e| e.to_string())
}

pub async fn recv_dgram(conn: &quinn::Connection) -> Result<Msg, String> {
    let body = conn.read_datagram().await.map_err(|e| e.to_string())?;
    decode(&body)
}

pub async fn write_frame(send: &mut quinn::SendStream, msg: &Msg) -> Result<(), String> {
    let body = encode(msg)?;
    if body.len() > 8 * 1024 * 1024 {
        return Err("frame too large".into());
    }
    let len = (body.len() as u32).to_be_bytes();
    send.write_all(&len).await.map_err(|e| e.to_string())?;
    send.write_all(&body).await.map_err(|e| e.to_string())?;
    Ok(())
}

pub async fn read_frame(recv: &mut quinn::RecvStream) -> Result<Msg, String> {
    let mut len_buf = [0u8; 4];
    recv.read_exact(&mut len_buf)
        .await
        .map_err(|e| e.to_string())?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > 8 * 1024 * 1024 {
        return Err("frame too large".into());
    }
    let mut body = vec![0u8; len];
    recv.read_exact(&mut body)
        .await
        .map_err(|e| e.to_string())?;
    decode(&body)
}

pub fn peer_fingerprint(conn: &quinn::Connection) -> Option<[u8; 32]> {
    let id = conn.peer_identity()?;
    let chain = id.downcast_ref::<Vec<CertificateDer<'static>>>()?;
    Some(sha256(chain.first()?.as_ref()))
}

pub fn codes_match(expected: &str, presented: &str) -> bool {
    !expected.is_empty() && crate::pairing::ct_eq(expected.as_bytes(), presented.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{Hello, KeyEv, Mouse, OsKind, VERSION};
    use std::time::Duration;
    use tokio::time::timeout;

    fn hello(name: &str, code: &str) -> Hello {
        Hello {
            version: VERSION,
            name: name.into(),
            os: OsKind::Linux,
            code: code.into(),
            proof: Vec::new(),
            screens: vec![],
        }
    }

    async fn pair(a: &Node, b: &Node) -> (quinn::Connection, quinn::Connection) {
        let addr = b.local_addr().unwrap();
        let b = b.clone();
        let accept = tokio::spawn(async move { b.accept().await });
        let client = a.connect(addr).await.expect("connect");
        let server = accept.await.unwrap().expect("accept");
        (client, server)
    }

    #[tokio::test]
    async fn loopback_quic_datagram_and_stream() {
        let a = Node::bind(
            "127.0.0.1:0".parse().unwrap(),
            Identity::generate().unwrap(),
        )
        .unwrap();
        let b = Node::bind(
            "127.0.0.1:0".parse().unwrap(),
            Identity::generate().unwrap(),
        )
        .unwrap();
        a.trust(b.fingerprint());
        b.trust(a.fingerprint());
        let (client, server) = pair(&a, &b).await;

        let mouse = Msg::Mouse(Mouse {
            seq: 0,
            screen: 0,
            nx: 0.5,
            ny: 0.25,
            x: 10.0,
            y: 20.0,
            buttons: 0,
            wheel: 0,
            wheel_h: 0,
        });
        // Warm one round-trip then time many datagram encode/send/recv/decode cycles.
        send_dgram(&client, &mouse).unwrap();
        let got = timeout(Duration::from_secs(3), recv_dgram(&server))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got, mouse);
        let rounds = 2_000usize;
        let start = std::time::Instant::now();
        for _ in 0..rounds {
            send_dgram(&client, &mouse).unwrap();
            let got = timeout(Duration::from_secs(3), recv_dgram(&server))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(got, mouse);
        }
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "BENCH quic_datagram_loopback {rounds}: {ms:.3}ms avg_us={:.1}",
            ms * 1000.0 / rounds as f64
        );

        let key = Msg::Key(KeyEv {
            hid: 4,
            down: true,
            mods: 0,
        });
        let server2 = server.clone();
        let reading = tokio::spawn(async move { recv_msg(&server2).await });
        send_msg(&client, &key).await.unwrap();
        let got = timeout(Duration::from_secs(3), reading)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(got, key);

        let remote = hello("b", "");
        let local = hello("a", "");
        let sb = server.clone();
        let hb = remote.clone();
        let exchange_b = tokio::spawn(async move {
            let got = recv_msg(&sb).await.unwrap();
            send_msg(&sb, &Msg::Hello(hb)).await.unwrap();
            got
        });
        send_msg(&client, &Msg::Hello(local.clone())).await.unwrap();
        let peer = timeout(Duration::from_secs(3), recv_msg(&client))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(peer, Msg::Hello(remote));
        assert_eq!(exchange_b.await.unwrap(), Msg::Hello(local));
    }

    #[tokio::test]
    async fn rejects_untrusted_peer() {
        let a = Node::bind(
            "127.0.0.1:0".parse().unwrap(),
            Identity::generate().unwrap(),
        )
        .unwrap();
        let b = Node::bind(
            "127.0.0.1:0".parse().unwrap(),
            Identity::generate().unwrap(),
        )
        .unwrap();
        let addr = b.local_addr().unwrap();
        let accept = tokio::spawn(async move { timeout(Duration::from_secs(3), b.accept()).await });
        let result = timeout(Duration::from_secs(3), a.connect(addr)).await;
        match result {
            Ok(Err(err)) => assert!(err.contains("untrusted") || !err.is_empty(), "{err}"),
            Ok(Ok(_)) => panic!("untrusted peer was accepted"),
            Err(_) => panic!("handshake timed out instead of rejecting"),
        }
        accept.abort();
    }

    #[tokio::test]
    async fn pairing_code_pins_fingerprint() {
        let a = Node::bind(
            "127.0.0.1:0".parse().unwrap(),
            Identity::generate().unwrap(),
        )
        .unwrap();
        let b = Node::bind(
            "127.0.0.1:0".parse().unwrap(),
            Identity::generate().unwrap(),
        )
        .unwrap();
        a.set_pairing(true);
        b.set_pairing(true);
        let (client, server) = pair(&a, &b).await;
        let ha = hello("a", "482913");
        let hb = hello("b", "482913");
        let sb = server.clone();
        let hb2 = hb.clone();
        let bg = tokio::spawn(async move {
            let Msg::Hello(got) = recv_msg(&sb).await.unwrap() else {
                panic!("hello")
            };
            assert!(codes_match("482913", &got.code));
            send_msg(&sb, &Msg::Hello(hb2)).await.unwrap();
        });
        send_msg(&client, &Msg::Hello(ha)).await.unwrap();
        let Msg::Hello(got) = timeout(Duration::from_secs(3), recv_msg(&client))
            .await
            .unwrap()
            .unwrap()
        else {
            panic!("hello");
        };
        assert!(codes_match("482913", &got.code));
        bg.await.unwrap();
        a.trust(b.fingerprint());
        b.trust(a.fingerprint());
        a.set_pairing(false);
        b.set_pairing(false);
        let _ = pair(&a, &b).await;

        assert!(!codes_match("482913", "000000"));
        assert!(!codes_match("", "482913"));
    }
}
