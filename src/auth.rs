use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use native_tls::{Certificate, Protocol, TlsConnector};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{io::Write, path::Path, time::Duration};
use tokio::{
    net::{TcpListener, TcpStream},
    task::JoinHandle,
    time::timeout,
};
use tokio_native_tls::TlsConnector as AsyncTls;
use zeroize::Zeroizing;

const CERTIFICATE: &[u8] = include_bytes!("../assets/auth-certificate.pem");
pub fn legacy_identity() -> String {
    // SAN offset in this exact certificate, pinned by SHA-256 in build.rs.
    let der=Certificate::from_pem(CERTIFICATE).unwrap().to_der().unwrap();
    let octets:[u8;4]=der[658..662].try_into().unwrap();
    std::net::Ipv4Addr::from(octets).to_string()
}
pub struct Tunnel {
    pub port: u16,
    task: JoinHandle<()>,
}
impl Drop for Tunnel {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn connect(
    address: &str,
    hostname: &str,
    tls: &AsyncTls,
    expected: &[u8],
) -> Result<tokio_native_tls::TlsStream<TcpStream>> {
    // Retry only before handing out a verified connection. Never replay a login.
    for _ in 0..2 {
        match timeout(Duration::from_millis(1900), connect_once(address, hostname, tls, expected)).await {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(err)) if !err.is::<std::io::Error>() => return Err(err),
            _ => tokio::time::sleep(Duration::from_millis(80)).await,
        }
    }
    connect_once(address, hostname, tls, expected).await
}
async fn connect_once(
    address: &str,
    hostname: &str,
    tls: &AsyncTls,
    expected: &[u8],
) -> Result<tokio_native_tls::TlsStream<TcpStream>> {
    let tcp = timeout(Duration::from_secs(10), TcpStream::connect(address)).await??;
    // The pinned certificate still has the original IP SAN. Only use it
    // for certificate validation. TCP always goes to the configured endpoint.
    let original=legacy_identity();
    let identity = if address == crate::common::SERVER { &original[..] } else { hostname };
    let stream = timeout(Duration::from_secs(10), tls.connect(identity, tcp)).await??;
    let peer = stream
        .get_ref()
        .peer_certificate()?
        .context("Сертификат отсутствует")?
        .to_der()?;
    ensure!(peer == expected, "Сертификат сервера изменился");
    Ok(stream)
}
fn trust() -> Result<(AsyncTls, Vec<u8>)> {
    let cert = Certificate::from_pem(CERTIFICATE)?;
    let expected = cert.to_der()?;
    let tls = AsyncTls::from(
        TlsConnector::builder()
            .disable_built_in_roots(true)
            .min_protocol_version(Some(Protocol::Tlsv12))
            .add_root_certificate(cert)
            .build()?,
    );
    Ok((tls, expected))
}
pub async fn open_peer(address: &str) -> Result<tokio_native_tls::TlsStream<TcpStream>> {
    let (host, _) = address.rsplit_once(':').context("Не задан порт сервера")?;
    let (tls, expected) = trust()?;
    connect(address, host.trim_matches(['[', ']']), &tls, &expected).await
}
pub async fn tunnel(address: &str) -> Result<Tunnel> {
    let (host, _) = address.rsplit_once(':').context("Не задан порт сервера")?;
    let host = host.trim_matches(['[', ']']).to_owned();
    let (tls, expected) = trust()?;
    connect(address, &host, &tls, &expected)
        .await
        .context("Не удалось установить защищённое соединение с сервером LiWo")?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let address = address.to_owned();
    let task = tokio::spawn(async move {
        let mut clients = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                accepted=listener.accept() => {
                    let Ok((mut local,_))=accepted else {break};
                    if clients.len()>=8 {continue}
                    let (address,host,tls,expected)=(address.clone(),host.clone(),tls.clone(),expected.clone());
                    clients.spawn(async move {
                        if let Ok(mut remote)=connect(&address,&host,&tls,&expected).await {
                            let _=tokio::io::copy_bidirectional(&mut local,&mut remote).await;
                        }
                    });
                }
                _=clients.join_next(), if !clients.is_empty()=>{}
            }
        }
    });
    Ok(Tunnel { port, task })
}
pub fn send_secret(mut stdin: impl Write, password: &[u8]) -> Result<()> {
    ensure!(
        (1..=256).contains(&password.len()),
        "Введи пароль длиной до 256 байт"
    );
    stdin.write_all(&[2])?;
    stdin.write_all(&(password.len() as u16).to_be_bytes())?;
    stdin.write_all(password)?;
    Ok(())
}

#[cfg(windows)] pub use vault::{remember,remembered,forget};
#[cfg(windows)] mod vault {use super::*;
#[repr(C)]
struct Blob {
    len: u32,
    data: *mut u8,
}
#[link(name = "crypt32")]
extern "system" {
    fn CryptProtectData(
        input: *const Blob,
        desc: *const u16,
        entropy: *const Blob,
        reserved: usize,
        prompt: usize,
        flags: u32,
        out: *mut Blob,
    ) -> i32;
    fn CryptUnprotectData(
        input: *const Blob,
        desc: *mut *mut u16,
        entropy: *const Blob,
        reserved: usize,
        prompt: usize,
        flags: u32,
        out: *mut Blob,
    ) -> i32;
}
#[link(name = "kernel32")]
extern "system" {
    fn LocalFree(data: *mut u8) -> usize;
}
fn protect(input: &[u8], key: &[u8], encrypt: bool) -> Result<Zeroizing<Vec<u8>>> {
    let input = Blob {
        len: input.len().try_into()?,
        data: input.as_ptr().cast_mut(),
    };
    let entropy = Blob {
        len: key.len().try_into()?,
        data: key.as_ptr().cast_mut(),
    };
    let mut output = Blob {
        len: 0,
        data: std::ptr::null_mut(),
    };
    unsafe {
        let ok = if encrypt {
            CryptProtectData(&input, std::ptr::null(), &entropy, 0, 0, 1, &mut output)
        } else {
            CryptUnprotectData(&input, std::ptr::null_mut(), &entropy, 0, 0, 1, &mut output)
        };
        ensure!(
            ok != 0 && !output.data.is_null(),
            "Windows DPAPI: {}",
            std::io::Error::last_os_error()
        );
        let result =
            Zeroizing::new(std::slice::from_raw_parts(output.data, output.len as usize).to_vec());
        use zeroize::Zeroize;
        std::slice::from_raw_parts_mut(output.data, output.len as usize).zeroize();
        LocalFree(output.data);
        Ok(result)
    }
}
fn key(nick: &str, server: &str) -> [u8; 32] {
    Sha256::digest(format!(
        "StatesLauncher/DirectAuth\0{}\0{nick}",
        server.to_lowercase()
    ))
    .into()
}
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn remember(root: &Path, nick: &str, server: &str, password: &[u8]) -> Result<()> {
    let k = key(nick, server);
    let expiry = now() + 30 * 86400;
    let mut data = Zeroizing::new(expiry.to_be_bytes().to_vec());
    data.extend_from_slice(password);
    let payload = protect(&data, &k, true)?;
    crate::common::save(
        &root
            .join("credentials")
            .join(format!("{}.json", hex::encode(k))),
        &json!({"expires":expiry,"protected":STANDARD.encode(&*payload)}),
    )
}
pub fn remembered(root: &Path, nick: &str, server: &str) -> Option<Zeroizing<Vec<u8>>> {
    let k = key(nick, server);
    let record = crate::common::read(
        &root
            .join("credentials")
            .join(format!("{}.json", hex::encode(k))),
    )
    .ok()?;
    let expiry = record["expires"].as_u64()?;
    if expiry <= now() {
        return None;
    }
    let data = protect(
        &STANDARD.decode(record["protected"].as_str()?).ok()?,
        &k,
        false,
    )
    .ok()?;
    let bound = u64::from_be_bytes(data.get(..8)?.try_into().ok()?);
    (bound == expiry && (9..=264).contains(&data.len())).then(|| Zeroizing::new(data[8..].to_vec()))
}
pub fn forget(root: &Path, nick: &str, server: &str) -> Result<()> {
    let file = root
        .join("credentials")
        .join(format!("{}.json", hex::encode(key(nick, server))));
    if file.is_file() {
        std::fs::remove_file(file)?;
    }
    Ok(())
}

}
#[cfg(unix)] pub fn remembered(_: &Path,_:&str,_:&str)->Option<Zeroizing<Vec<u8>>>{None}
#[cfg(unix)] pub fn remember(_: &Path,_:&str,_:&str,_:&[u8])->Result<()>{anyhow::bail!("На этой платформе пароль не сохраняется")}
#[cfg(unix)] pub fn forget(_: &Path,_:&str,_:&str)->Result<()>{Ok(())}
#[cfg(all(test,windows))]
mod tests {
    use super::*;
    #[test]
    fn stdin_preserves_utf8_and_punctuation() {
        let bytes = "Тест_7!@#$%&*+/-".as_bytes();
        let mut packet = vec![];
        send_secret(&mut packet, bytes).unwrap();
        assert_eq!(packet[0], 2);
        assert_eq!(u16::from_be_bytes([packet[1], packet[2]]) as usize, bytes.len());
        assert_eq!(&packet[3..], bytes);
    }
    #[test]
    fn password_is_bound_to_player_and_server() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path();
        remember(path, "LiWoCheck", "test.liwo:25565", b"fixture-only").unwrap();
        assert_eq!(
            remembered(path, "LiWoCheck", "test.liwo:25565")
                .unwrap()
                .as_slice(),
            b"fixture-only"
        );
        assert!(remembered(path, "Different", "test.liwo:25565").is_none());
        assert!(remembered(path, "LiWoCheck", "test.liwo:25566").is_none());
        forget(path, "LiWoCheck", "test.liwo:25565").unwrap();
        assert!(remembered(path, "LiWoCheck", "test.liwo:25565").is_none());
    }
    #[test]
    fn live_certificate_and_loopback_listener() {
        if std::env::var_os("LIWO_TEST_SERVER").is_none() {
            return;
        }
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let tunnel = runtime.block_on(tunnel(crate::common::SERVER)).unwrap();
        assert!(tunnel.port > 0);
    }
}
