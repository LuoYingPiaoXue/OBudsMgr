//! Diagnostic CLI. Without an address it only lists paired devices.
use buds_session::{Command, Level, Phase, System, start};
use std::{env, error::Error, time::Duration};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let requested = env::args().nth(1);
    let (commands, mut states) = start(System);
    loop {
        tokio::time::timeout(Duration::from_secs(25), states.changed()).await??;
        let state = states.borrow_and_update().clone();
        match state.phase {
            Phase::Idle => {
                let Some(ref address) = requested else {
                    println!("{} paired device(s)", state.devices.len());
                    for device in state.devices {
                        let status = if device.connected { "online" } else { "paired" };
                        println!("{}  {status:<6}  {}", device.address_text(), device.name);
                    }
                    break;
                };
                let device = state
                    .devices
                    .iter()
                    .find(|d| d.address_text().eq_ignore_ascii_case(address))
                    .ok_or("device not found, check the address and pairing")?;
                commands.send(Command::Connect(device.address)).await?;
            }
            Phase::Connecting | Phase::Scanning => {}
            Phase::Connected => {
                let format = |part: Option<Level>| match part {
                    Some(value) => format!(
                        "{}%{}",
                        value.percent,
                        if value.charging { " (charging)" } else { "" }
                    ),
                    None => "unknown".into(),
                };
                let b = state.battery;
                println!(
                    "L {}   R {}   Case {}",
                    format(b.left),
                    format(b.right),
                    format(b.case)
                );
                break;
            }
            Phase::Error => return Err(state.detail.into()),
        }
    }
    let _ = commands.send(Command::Shutdown).await;
    Ok(())
}
