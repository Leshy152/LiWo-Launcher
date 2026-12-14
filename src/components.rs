//! Separate game dependencies. Never execute the distribution container.
use anyhow::{ensure,Context,Result};
use std::{path::Path,io::Read,fs,time::Duration};
use sha2::{Digest,Sha256};
use crate::{pack::ensure_plain,common::{client,write}};

pub(crate) const HELPERS:[(&str,usize,usize,&str);4]=[
    ("liwo-client-performance.jar", 21069853, 6757, "23829bfd47c78e688da6a4e58524c7d88537804895f7c8d9b9032d64c6bfd532"),
    ("liwo-cosmetics-timeout-1.0.0.jar", 21076642, 3631, "6bf0ef3bda9c860cef28b67b62c5b6d7ea29100bf7b71e0aabaa36cb2d29efee"),
    ("liwo-performance-0.3.0.jar", 21083297, 29881, "6fd290ce302778c8acb2df02eee6f7c764cbfa6f09e1e46097a813a2bb29ce22"),
    ("states-launcher-auth.jar", 21052555, 17267, "290678ba3f33dc9583c6c63d91425b206a308e152df0e04fdf121f94e0573e00"),
];
pub fn valid(name:&str,data:&[u8])->bool{
    HELPERS.iter().any(|(n,_,len,sha)|*n==name && data.len()==*len && hex::encode(Sha256::digest(data))==*sha)
}
pub fn load(root:&Path,name:&str)->Result<Vec<u8>>{
    let (_,start,len,_)=HELPERS.iter().find(|(n,..)|*n==name).context("Unknown component")?;
    let dir=root.join("game/mods");
    let installed=dir.join(name);
    for path in [root.join("game"),dir,installed.clone()] {ensure_plain(&path)?;}
    if installed.is_file() && installed.metadata()?.len()==*len as u64 {
        let data=fs::read(&installed)?;
        if valid(name,&data){return Ok(data)}
    }
    let cache=root.join("liwo-components");
    ensure_plain(&cache)?;
    let file=cache.join(name);
    ensure_plain(&file)?;
    if file.is_file() && file.metadata()?.len()==*len as u64 {
        let data=fs::read(&file)?;
        if valid(name,&data){return Ok(data)}
    }
    let data=fetch(*start,*len)?;
    ensure!(valid(name,&data),"Invalid LiWo component hash: {name}");
    write(&file,&data)?;
    Ok(data)
}
pub fn fetch(start:usize,len:usize)->Result<Vec<u8>>{
    let end=start+len-1;
    let response=client()?.get("https://glg-studio.com/liwo-updates/LiWo-Rust-1.4.64.exe")
        .timeout(Duration::from_secs(45))
        .header("Range",format!("bytes={start}-{end}")).send()?;
    ensure!(response.status().as_u16()==206 &&
        response.headers().get("Content-Range").and_then(|v|v.to_str().ok())==Some(format!("bytes {start}-{end}/29245952").as_str()),
        "Unexpected component response");
    let mut bytes=Vec::new();
    response.take((len+1) as u64).read_to_end(&mut bytes)?;
    ensure!(bytes.len()==len,"Incomplete component");
    Ok(bytes)
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn reject_unknown_and_corrupt(){
        assert!(!valid("unknown",&[]));
        for (name,_,len,_) in HELPERS {assert!(!valid(name,&vec![0;len]));}
    }
    #[test]
    #[ignore="requires access to official LiWo downloads"]
    fn live_components()->Result<()>{
        let tmp=tempfile::tempdir()?;
        for (name,..) in HELPERS {
            let data=load(tmp.path(),name)?;
            assert!(valid(name,&data));
            assert_eq!(data,load(tmp.path(),name)?);
        }
        Ok(())
    }
}
