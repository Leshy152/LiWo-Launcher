use crate::common::*;
use anyhow::{ensure,Context,Result};
use std::{io::{Read,Write,Seek,SeekFrom},fs::File,path::Path,collections::HashMap};
use sha2::{Digest,Sha256};
use serde_json::{Value,json};
use tempfile::NamedTempFile;

fn entries(path:&Path)->Result<Vec<(u64,u64,String)>>{
    let mut zip=zip::ZipArchive::new(File::open(path)?)?;
    ensure!(zip.len()<=60000,"Слишком много файлов");
    let mut out=vec![];
    for i in 0..zip.len(){
        let mut f=zip.by_index_raw(i)?;
        if f.compressed_size()<1024 {continue;}
        let mut digest=Sha256::new();
        std::io::copy(&mut f,&mut digest)?;
        out.push((f.data_start().context("Не найдено начало данных ZIP")?,f.compressed_size(),hex::encode(digest.finalize())));
    }
    out.sort_unstable();
    Ok(out)
}

fn copy(src:&mut File,offset:u64,len:u64,out:&mut File)->Result<()> {
    src.seek(SeekFrom::Start(offset))?;
    ensure!(std::io::copy(&mut src.take(len),out)?==len,"Неполный блок");
    Ok(())
}

pub fn create(old:&Path,new:&Path,dir:&Path)->Result<Value>{
    let baseline:HashMap<_,_>=entries(old)?.into_iter().map(|(start,len,sha)|((sha,len),start)).collect();
    let mut ranges=vec![];
    let mut end=0;
    for (pos,len,sha) in entries(new)? {
        if let Some(&offset)=baseline.get(&(sha,len)){
            ensure!(pos>=end,"Пересечение блоков");
            ranges.push((pos,offset,len));
            end=pos+len;
        }
    }
    let mut input=File::open(new)?;
    let size=input.metadata()?.len();
    ensure!(size<=2147483648 && end<=size,"Размер архива");
    let mut out=NamedTempFile::new_in(dir)?;
    let header=serde_json::to_vec(&ranges)?;
    out.write_all(&(header.len() as u32).to_le_bytes())?;
    out.write_all(&header)?;
    let mut pos=0;
    for (start,_,len) in ranges {
        copy(&mut input,pos,start-pos,out.as_file_mut())?;
        pos=start+len;
    }
    copy(&mut input,pos,size-pos,out.as_file_mut())?;
    out.flush()?;
    let sha=hash(out.path())?;
    let bytes=out.as_file().metadata()?.len();
    ensure!(bytes<size,"Выгоднее полный архив");
    let path=dir.join(format!("{sha}.delta"));
    let mut check=NamedTempFile::new_in(dir)?;
    assemble(old,out.path(),size,check.as_file_mut())?;
    ensure!(hash(check.path())?==hash(new)?,"Ошибка сборки ZIP");
    out.persist(path)?;
    Ok(json!({"from":hash(old)?,"sha256":sha,"size":bytes}))
}

fn assemble(old:&Path,delta:&Path,size:u64,out:&mut File)->Result<()>{
    let mut src=File::open(old)?;
    let mut data=File::open(delta)?;
    let mut len=[0;4];data.read_exact(&mut len)?;
    let n=u32::from_le_bytes(len);
    ensure!(n<=4_000_000,"Размер индекса");
    let mut header=vec![0;n as usize];data.read_exact(&mut header)?;
    let ranges:Vec<(u64,u64,u64)>=serde_json::from_slice(&header)?;
    ensure!(ranges.len()<=60000 && size<=2147483648,"Размер обновления");
    let mut pos=0;
    let mut literal=4+n as u64;
    for (start,offset,len) in ranges{
        ensure!(start>=pos && start<=size && len<=size-start && offset<=2147483648,"Неверный диапазон");
        copy(&mut data,literal,start-pos,out)?;
        literal+=start-pos;
        copy(&mut src,offset,len,out)?;
        pos=start+len;
    }
    ensure!(literal+size-pos==data.metadata()?.len(),"Размер данных");
    copy(&mut data,literal,size-pos,out)?;
    out.sync_all()?;
    Ok(())
}
pub fn apply(old:&Path,delta:&Path,target:&Path,size:u64,sha:&str)->Result<()>{
    let mut tmp=NamedTempFile::new_in(target.parent().context("Папка ZIP")?)?;
    assemble(old,delta,size,tmp.as_file_mut())?;
    ensure!(hash(tmp.path())?==sha,"Повреждён исходный ZIP или обновление");
    tmp.persist(target)?;
    Ok(())
}
#[test]
fn patch_roundtrip_and_reject_corruption(){
    let dir=tempfile::tempdir().unwrap();
    let base=dir.path();
    let old=base.join("old.zip");let new=base.join("new.zip");
    for (path,name) in [(&old,"old"),(&new,"new")]{
        let mut w=zip::ZipWriter::new(File::create(path).unwrap());
        let opts=zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        w.start_file("mods/stable.jar",opts).unwrap();w.write_all(&[7;32000]).unwrap();
        w.start_file(format!("mods/{name}.jar"),opts).unwrap();w.write_all(name.as_bytes()).unwrap();
        w.finish().unwrap();
    }
    let d=create(&old,&new,base).unwrap();
    assert!(d["size"].as_u64().unwrap()<1000);
    let delta=base.join(format!("{}.delta",d["sha256"].as_str().unwrap()));
    let output=base.join("output.zip");
    let run=||apply(&old,&delta,&output,new.metadata().unwrap().len(),&hash(&new).unwrap());
    run().unwrap();
    std::fs::write(&old,b"broken").unwrap();
    assert!(run().is_err());
    assert_eq!(hash(&output).unwrap(),hash(&new).unwrap());
}
