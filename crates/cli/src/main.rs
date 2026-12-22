//! `xdm100d`: the service that owns the mic, and a command line client for it.
mod service;

use anyhow::{Context, Result, bail};
use xdm100_core::{
    gain,
    ipc::{Client, Event, Request, State},
};

const USAGE: &str = "usage: xdm100d <command>
  service          own the mic: restore its effects on plug and keep the button on mute
  status           print the mic state and settings as JSON
  set <file|->     apply and save settings from a JSON file or stdin
  mute on|off      mute or unmute the mic
  gain [dB]        print or set the input gain, 0 to 36
  meters           print the finished signal's peak in dBFS until stopped";

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["service"] => service::run(),
        ["status"] => print_state(&ask(Request::Get)?),
        ["set", path] => {
            let text = if path == "-" {
                std::io::read_to_string(std::io::stdin())?
            } else {
                std::fs::read_to_string(path)?
            };
            print_state(&ask(Request::Set(
                serde_json::from_str(&text).context("read the settings")?,
            ))?)
        }
        ["mute", on @ ("on" | "off")] => print_state(&ask(Request::Mute(on == "on"))?),
        ["gain"] => {
            println!("{:.1}", gain_source()?.gain_db);
            Ok(())
        }
        ["gain", db] => gain::set(
            &gain_source()?,
            db.parse().context("the gain is a number of dB")?,
        ),
        ["meters"] => meters(),
        _ => bail!("{USAGE}"),
    }
}

fn gain_source() -> Result<gain::Source> {
    gain::source()?.context("PipeWire has no XDM-100")
}

fn connect() -> Result<Client> {
    Client::connect().context("the xdm100 service is not running (systemctl --user start xdm100)")
}

fn ask(request: Request) -> Result<State> {
    let mut client = connect()?;
    client.send(&request)?;
    loop {
        if let Event::State(state) = client.wait()? {
            return Ok(state);
        }
    }
}

fn print_state(state: &State) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(state)?);
    if let Some(error) = &state.error {
        bail!("{error}");
    }
    Ok(())
}

fn meters() -> Result<()> {
    let mut client = connect()?;
    client.send(&Request::Meters(true))?;
    loop {
        if let Event::Meters(meters) = client.wait()? {
            println!("{:.1}", 20.0 * meters.output.max(1e-6).log10());
        }
    }
}
