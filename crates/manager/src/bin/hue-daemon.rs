//! Headless HUE Download+ (servers, NAS, or testing the UI in a browser).
//! Prints the API address and token, then runs until Ctrl+C.

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let data_dir = std::env::args()
        .nth(1)
        .map(std::path::PathBuf::from)
        .unwrap_or_else(hue_manager::default_data_dir);
    let mgr = hue_manager::Manager::start(data_dir.clone())?;
    let (addr, _server) = hue_manager::api::serve_local(mgr.clone()).await?;
    mgr.write_api_info(addr.port(), None)?;
    tokio::spawn(hue_manager::api::remote_watcher(mgr.clone()));
    println!("HUE Download+ daemon");
    println!("data:  {}", data_dir.display());
    println!("api:   http://{addr}");
    println!("token: {}", mgr.0.token);
    tokio::signal::ctrl_c().await?;
    Ok(())
}
