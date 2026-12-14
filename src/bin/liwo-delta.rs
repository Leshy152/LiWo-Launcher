use anyhow::{ensure,Result};
fn main()->Result<()>{
    let args:Vec<_>=std::env::args_os().skip(1).map(std::path::PathBuf::from).collect();
    ensure!(args.len()==4,"liwo-delta previous.zip states-client.zip states-update.json output_directory");
    let mut pack=liwo::common::read(&args[2])?;
    liwo::pack::validate(&pack)?;
    ensure!(pack["sha256"]==liwo::common::hash(&args[1])? && pack["size"]==args[1].metadata()?.len(),"ZIP не соответствует манифесту");
    std::fs::create_dir_all(&args[3])?;
    pack["delta"]=liwo::delta::create(&args[0],&args[1],&args[3])?;
    liwo::common::save(&args[3].join("pack.json"),&pack)?;
    println!("{}",pack["delta"]);
    Ok(())
}