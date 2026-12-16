use anyhow::{anyhow, ensure, Context, Result};
use reqwest::blocking::Client;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::NamedTempFile;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const MSIX_BUILD: bool = option_env!("LIWO_MSIX_BUILD").is_some();
pub const CHANNEL: &str = "https://glg-studio.com/liwo-updates/";
pub const PACK_FEED: &str = "https://github.com/Leshy152/States-Server-minecraft-Public/releases/latest/download/states-update.json";
pub const SERVER: &str = "liwo.glg-studio.com:25565";
pub(crate) const GITHUB_RELEASES: &str =
    "https://api.github.com/repos/Leshy152/States-Server-minecraft-Public/releases";
pub(crate) const BINARY_MEDIA: &str = "application/octet-stream";

pub(crate) fn release_asset(release: &Value, name: &str) -> Result<String> {
    let id = release["assets"]
        .as_array()
        .context("Список файлов выпуска")?
        .iter()
        .find(|asset| asset["name"] == name)
        .and_then(|asset| asset["id"].as_u64())
        .context("Файл выпуска отсутствует в GitHub API")?;
    Ok(format!("{GITHUB_RELEASES}/assets/{id}"))
}

pub(crate) fn release_json_asset(release: &Value, name: &str) -> Result<Value> {
    json_request(
        client()?
            .get(release_asset(release, name)?)
            .header(reqwest::header::ACCEPT, BINARY_MEDIA),
    )
}
pub fn client() -> Result<Client> {
    Ok(Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(18))
        .timeout(Duration::from_secs(1800))
        .user_agent(concat!("LiWo/", env!("CARGO_PKG_VERSION")))
        .build()?)
}
pub fn json_url(url: &str) -> Result<Value> {
    json_request(client()?.get(url))
}
pub(crate) fn json_request(request: reqwest::blocking::RequestBuilder) -> Result<Value> {
    json_with_timeout(request,18)
}
pub(crate) fn json_with_timeout(request:reqwest::blocking::RequestBuilder,seconds:u64)->Result<Value>{
    let data = request
        .timeout(Duration::from_secs(seconds))
        .send()?
        .error_for_status()?;
    let mut bytes = Vec::new();
    data.take(1048577).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 1048576, "Слишком большой манифест");
    Ok(serde_json::from_slice(&bytes)?)
}
pub fn read(path: &Path) -> Result<Value> {
    Ok(serde_json::from_reader(fs::File::open(path)?)?)
}
pub fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().context("Недопустимый путь")?;
    fs::create_dir_all(dir)?;
    let mut f = NamedTempFile::new_in(dir)?;
    f.write_all(bytes)?;
    f.as_file().sync_all()?;
    f.persist(path)?;
    Ok(())
}
pub fn save(path: &Path, data: &Value) -> Result<()> {
    write(path, &serde_json::to_vec_pretty(data)?)
}
pub fn version(s: &str) -> Result<[u32; 3]> {
    let parts = s
        .split('.')
        .map(str::parse)
        .collect::<std::result::Result<Vec<u32>, _>>()?;
    parts.try_into().map_err(|_| anyhow!("Неверная версия {s}"))
}
pub fn hash(path: &Path) -> Result<String> {
    let mut h = Sha256::new();
    std::io::copy(&mut fs::File::open(path)?, &mut h)?;
    Ok(hex::encode(h.finalize()))
}
pub const MIRROR:&str="https://github.com/Leshy152/States-Server-minecraft-Public/releases/download/";
pub fn mirrored(primary:&str,backup:&str,path:&Path,size:u64,sha:&str,mut progress:impl FnMut(u64)->Result<()>)->Result<()>{
    ensure!(primary.starts_with(CHANNEL) && backup.starts_with(MIRROR),"Источник LiWo");
    let mut cancelled=false;
    let mut notify=|n|{
        let result=progress(n);
        cancelled=result.is_err();
        result
    };
    let primary_result=download(primary,path,size,sha,&mut notify);
    if primary_result.is_ok() || cancelled {return primary_result;}
    progress(fs::metadata(path.with_file_name(format!("{}.part",path.file_name().unwrap().to_string_lossy()))).map_or(0,|m|m.len()))?;
    download(backup,path,size,sha,&mut progress)
}
pub fn download(
    url: &str,
    path: &Path,
    size: u64,
    sha: &str,
    progress: impl FnMut(u64) -> Result<()>,
) -> Result<()> {
    download_with_accept(url, None, path, size, sha, progress)
}
pub(crate) fn download_with_accept(
    url: &str,
    accept: Option<&str>,
    path: &Path,
    size: u64,
    sha: &str,
    mut progress: impl FnMut(u64) -> Result<()>,
) -> Result<()> {
    if path.is_file() && fs::metadata(path)?.len() == size && hash(path)? == sha {
        return Ok(());
    }
    ensure!(
        url.starts_with("https://") && size > 0 && size <= 2_147_483_648 && sha.len() == 64,
        "Неверные сведения о скачивании"
    );
    let dir = path.parent().context("Папка загрузок")?;
    fs::create_dir_all(dir)?;
    use reqwest::{
        header::{ACCEPT, CONTENT_RANGE, RANGE},
        StatusCode,
    };

    let name = path
        .file_name()
        .context("Имя файла загрузки")?
        .to_string_lossy();
    let partial = dir.join(format!("{name}.part"));
    for p in [&partial, path] {
        if let Ok(meta) = fs::symlink_metadata(p) {
            ensure!(
                !is_link(&meta) && meta.is_file(),
                "Недопустимый файл загрузки"
            );
        }
    }
    let client = client()?;
    let mut last = anyhow!("Скачивание прервано");
    let _transfer=crate::session::time(if path.extension().is_some_and(|s|s.eq_ignore_ascii_case("exe")){crate::session::Stage::Launcher}else{crate::session::Stage::Pack});
    let vds=url.starts_with(CHANNEL);
    for delay in [0, 1, 3] {
        if vds && delay > 1 { break; }
        let mut count = fs::metadata(&partial).map(|m| m.len()).unwrap_or(0);
        if count >= size {
            if count == size && hash(&partial)? == sha {
                fs::rename(&partial, path)?;
                return Ok(());
            }
            fs::remove_file(&partial)?;
            count = 0;
        }
        progress(count)?;
        if delay > 0 {
            std::thread::sleep(Duration::from_secs(delay));
        }
        let mut request = client.get(url);
        if vds { request=request.timeout(Duration::from_secs(45+size/262144)); }
        if let Some(media_type) = accept {
            request = request.header(ACCEPT, media_type);
        }
        let request = if count > 0 {
            request.header(RANGE, format!("bytes={count}-"))
        } else {
            request
        };
        let mut response = match request.send().and_then(|r| r.error_for_status()) {
            Ok(r) => r,
            Err(e) => {
                last = e.into();
                continue;
            }
        };
        if count > 0 && response.status() == StatusCode::PARTIAL_CONTENT {
            let expected = format!("bytes {count}-{}/{size}", size - 1);
            ensure!(
                response
                    .headers()
                    .get(CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    == Some(&expected),
                "Сервер прислал неправильный диапазон загрузки"
            );
        } else {
            ensure!(
                response.status() == StatusCode::OK,
                "Неполный ответ сервера"
            );
            if count!=0 {progress(0)?;}
            count = 0;
        }
        let mut temp = fs::OpenOptions::new()
            .create(true)
            .append(count > 0)
            .write(true)
            .truncate(count == 0)
            .open(&partial)?;
        let initial=count;
        let at=std::time::Instant::now();
        let mut buffer = [0; 65536];
        while count < size {
            let received = match response.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => {
                    last = e.into();
                    break;
                }
            };
            count += received as u64;
            ensure!(count <= size, "Превышен размер файла");
            temp.write_all(&buffer[..received])?;
            if vds {std::thread::sleep(Duration::from_secs_f64((count-initial) as f64/8388608.0).saturating_sub(at.elapsed()));}
            progress(count)?;
        }
        if count != size {
            continue;
        }
        temp.sync_all()?;
        drop(temp);
        if hash(&partial)? == sha {
            fs::rename(&partial, path)?;
            return Ok(());
        }
        fs::remove_file(&partial)?;
        last = anyhow!("SHA-256 файла не совпала");
    }
    Err(last.context("Не удалось закончить скачивание"))
}
pub fn relative(name: &str) -> Result<PathBuf> {
    ensure!(!name.is_empty() && name.len() <= 240, "Некорректный путь");
    for part in name.split('/') {
        let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
        ensure!(
            !part.is_empty()
                && part != "."
                && part != ".."
                && !part.ends_with(['.', ' '])
                && !part
                    .chars()
                    .any(|c| c.is_control() || "\\:*?\"<>|".contains(c))
                && !matches!(
                    stem.as_str(),
                    "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                )
                && !((stem.starts_with("COM") || stem.starts_with("LPT"))
                    && stem.len() == 4
                    && stem.as_bytes()[3].is_ascii_digit()),
            "Некорректный компонент пути"
        );
    }
    Ok(PathBuf::from(name))
}

pub(crate) fn parallel_check<T:Sync>(items:&[T],check:impl Fn(&T)->Result<bool>+Sync)->Result<bool>{
    use std::sync::atomic::{AtomicUsize,Ordering};
    let index=AtomicUsize::new(0);
    let n=std::thread::available_parallelism().map_or(2,usize::from).min(4).min(items.len());
    std::thread::scope(|scope|{
        let mut jobs=Vec::new();
        for _ in 0..n {
            jobs.push(scope.spawn(||->Result<bool>{
                while let Some(item)=items.get(index.fetch_add(1,Ordering::Relaxed)) {
                    if !check(item)? {index.store(items.len(),Ordering::Relaxed);return Ok(false);}
                }
                Ok(true)
            }));
        }
        let mut ok=true;
        for job in jobs {ok &= job.join().map_err(|_|anyhow!("Проверка прервана"))??;}
        Ok(ok)
    })
}

#[derive(Default)]
pub(crate) struct Rate {last:u64, start:Option<(std::time::Instant,u64)>}
impl Rate {
    pub fn label(&mut self, name:&str,n:u64,size:u64)->String{
        if n<self.last {self.start=None;}
        self.last=n;
        let (start,offset)=*self.start.get_or_insert_with(||(std::time::Instant::now(),n));
        let elapsed=start.elapsed().as_secs_f64();
        if elapsed<0.2 || n<=offset || n>=size {return name.into();}
        let speed=(n-offset) as f64/elapsed;
        let sec=((size-n) as f64/speed).ceil() as u64;
        format!("{name} · {:.1} МБ/с · ≈{}:{:02}",speed/1048576.,sec/60,sec%60)
    }
}
#[test]
fn parallel_and_rate(){
    assert!(!parallel_check(&[1,2,0,4],|n|Ok(*n>0)).unwrap());
    assert!(parallel_check(&[1,2,3],|n|Ok(*n>0)).unwrap());
    let mut r=Rate::default();
    r.label("zip",1000000,4000000);
    r.start.as_mut().unwrap().0-=Duration::from_secs(1);
    assert!(r.label("zip",2000000,4000000).contains("1.0 МБ/с"));
    assert_eq!(r.label("zip",0,4000000),"zip");
}

#[test]
fn mirror_resume_and_stop(){
    if std::env::var_os("LIWO_MIRROR_TEST").is_none(){return;}
    let temp=tempfile::tempdir().unwrap();
    let m:Value=serde_json::from_str(include_str!("../assets/test-signed-release.json")).unwrap();
    let m=crate::updater::verify(m).unwrap();
    let v=m["version"].as_str().unwrap();
    let path=temp.path().join("test.exe");
    let backup=format!("{MIRROR}liwo-v{v}/LiWo-Rust-{v}.exe");
    let sha=m["sha256"].as_str().unwrap();
    let size=m["size"].as_u64().unwrap();
    let stop=mirrored(m["url"].as_str().unwrap(),&backup,&path,size,sha,|n|{ensure!(n<1500000,"cancel");Ok(())});
    assert!(stop.is_err() && !path.exists());
    let partial=temp.path().join("test.exe.part").metadata().unwrap().len();
    assert!(partial>=1500000 && partial<size);
    mirrored(&format!("{CHANNEL}test-unavailable-57.exe"),&backup,&path,size,sha,|n|{ensure!(n>=partial,"lost progress");Ok(())}).unwrap();
    assert_eq!(hash(&path).unwrap(),sha);
}

pub fn is_link(m:&std::fs::Metadata)->bool{#[cfg(windows)] {use std::os::windows::fs::MetadataExt;m.file_attributes()&0x400!=0} #[cfg(unix)] {m.file_type().is_symlink()}}
