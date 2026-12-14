use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{io::Read, time::Duration};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

fn encode_varint(mut value: u32, bytes: &mut Vec<u8>) {
    loop {
        if value < 128 {
            bytes.push(value as u8);
            return;
        }
        bytes.push((value as u8 & 127) | 128);
        value >>= 7;
    }
}
async fn varint(stream: &mut (impl AsyncRead + Unpin)) -> Result<u32> {
    let mut value = 0;
    for shift in (0..35).step_by(7) {
        let byte = stream.read_u8().await?;
        ensure!(shift < 28 || byte <= 15, "Неверная длина Minecraft-пакета");
        value |= u32::from(byte & 127) << shift;
        if byte < 128 {
            return Ok(value);
        }
    }
    anyhow::bail!("Неверная длина Minecraft-пакета")
}
async fn ping(address: &str) -> Result<Value> {
    query(address, crate::auth::open_peer(address).await?).await
}
async fn query(address: &str, mut socket: impl AsyncRead + tokio::io::AsyncWrite + Unpin) -> Result<Value> {
    let (host, port) = address.rsplit_once(':').context("Неверный адрес LiWo")?;
    let port = port.parse::<u16>()?;
    let host = host.trim_matches(['[', ']']);
    ensure!(!host.is_empty() && host.len() <= 255, "Неверный адрес LiWo");

    let mut handshake = vec![0];
    encode_varint(767, &mut handshake);
    encode_varint(host.len() as u32, &mut handshake);
    handshake.extend_from_slice(host.as_bytes());
    handshake.extend_from_slice(&port.to_be_bytes());
    handshake.push(1);
    let mut wire = Vec::new();
    encode_varint(handshake.len() as u32, &mut wire);
    wire.extend(handshake);
    wire.extend([1, 0]);
    socket.write_all(&wire).await?;
    let size = varint(&mut socket).await? as usize;
    ensure!((3..=262144).contains(&size), "Размер статуса Minecraft");
    let mut reply = vec![0; size];
    socket.read_exact(&mut reply).await?;
    let mut slice = reply.as_slice();
    ensure!(varint(&mut slice).await? == 0, "Формат статуса Minecraft");
    let announced = varint(&mut slice).await? as usize;
    ensure!(announced == slice.len(), "Неверный размер ответа Minecraft");
    let answer: Value = serde_json::from_slice(slice)?;
    ensure!(answer["version"].is_object(), "Неверный ответ Minecraft");
    Ok(
        json!({"state":"online","online":answer["players"]["online"],"max":answer["players"]["max"]}),
    )
}
pub fn studio_status() -> Result<Value> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut body=Vec::new();
    client.get("https://glg-studio.com/liwo-status.php").send()?.error_for_status()?
        .take(2049).read_to_end(&mut body)?;
    ensure!(body.len()<=2048,"Слишком большой ответ LiWo");
    let v:Value=serde_json::from_slice(&body)?;
    ensure!(matches!(v["state"].as_str(),Some("maintenance"|"online"|"starting"|"offline"|"restarting")),"Неизвестный статус");
    Ok(v)
}
pub fn state(address: &str) -> Result<Value> {
    let (host, _) = address.rsplit_once(':').context("Адрес сервера LiWo")?;
    ensure!(
        host.chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c)),
        "Адрес сервера LiWo"
    );
    if address == crate::common::SERVER {
        if let Ok(v)=studio_status(){return Ok(v)}
        return tokio::runtime::Builder::new_current_thread()
            .enable_all().build()?
            .block_on(async { tokio::time::timeout(Duration::from_secs(8), ping(address)).await? });
    }
    let http = (|| -> Result<Value> {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()?;
        let mut bytes = Vec::new();
        client
            .get(format!("http://{host}:24454/status.json"))
            .send()?
            .error_for_status()?
            .take(2049)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 2048, "Слишком большой статус LiWo");
        let status: Value = serde_json::from_slice(&bytes)?;
        ensure!(
            matches!(
                status["state"].as_str(),
                Some("online" | "offline" | "starting" | "restarting" | "maintenance")
            ),
            "Неизвестный статус LiWo"
        );
        Ok(status)
    })();
    match http {
        Ok(status) => Ok(status),
        Err(_) => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async { tokio::time::timeout(Duration::from_secs(6), ping(address)).await? }),
    }
}

#[cfg(test)]
#[test]
fn live_multiplayer_list() {
    if std::env::var_os("LIWO_TEST_SERVER").is_none() {return}
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let tunnel = crate::auth::tunnel(crate::common::SERVER).await.unwrap();
        for n in 1..=6 {
            let start = std::time::Instant::now();
            let result = tokio::time::timeout(Duration::from_secs(8), async {
                let mut stream = tokio::net::TcpStream::connect(("127.0.0.1",tunnel.port)).await?;
                let status = query(crate::common::SERVER, &mut stream).await?;
                let packet = [9,1,1,2,3,4,5,6,7,8];
                stream.write_all(&packet).await?;
                let mut reply = [0;10];
                stream.read_exact(&mut reply).await?;
                ensure!(reply==packet, "Pong");
                Ok::<_,anyhow::Error>(status)
            }).await;
            println!("ping {n} {:?} {result:?}", start.elapsed());
            result.unwrap().unwrap();
            tokio::time::sleep(Duration::from_millis(650)).await;
        }
    })
}
