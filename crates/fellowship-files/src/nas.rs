//! Finding FellowshipNAS machines on the local network, so Network lists
//! them first (Chris, 2026-11-19). A NAS says what it is with an Avahi
//! advert, `_fellowship-nas._tcp` (fellowship-nas-smb ships it); this asks
//! the system's Avahi daemon over D-Bus for those adverts and where each one
//! lives.

use iced::futures::{SinkExt, Stream, StreamExt};

pub const SERVICE: &str = "_fellowship-nas._tcp";

/// One advert, as Avahi reports it: the same NAS shows up once for each
/// network interface and protocol (IPv4, IPv6) it was seen on.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Seen {
    pub interface: i32,
    pub protocol: i32,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct Nas {
    pub name: String,
    /// `nas.local`
    pub host: String,
}

impl Nas {
    /// Where its shares are listed.
    pub fn uri(&self) -> String {
        format!("smb://{}/", self.host)
    }
}

#[derive(Debug, Clone)]
pub enum Event {
    Found(Seen, Nas),
    Lost(Seen),
    /// Avahi can't be asked; why.
    Unavailable(String),
}

/// Every advert as it comes and goes, for as long as the window is open.
pub fn browse() -> impl Stream<Item = Event> {
    iced::stream::channel(32, async |mut out: iced::futures::channel::mpsc::Sender<Event>| {
        if let Err(e) = run(&mut out).await {
            tracing::info!("FellowshipNAS discovery: {e}");
            let _ = out.send(Event::Unavailable(e.to_string())).await;
        }
    })
}

type Resolved = (i32, i32, String, String, String, String, i32, String, u16, Vec<Vec<u8>>, u32);

async fn run(out: &mut iced::futures::channel::mpsc::Sender<Event>) -> zbus::Result<()> {
    let conn = zbus::Connection::system().await?;
    let server2 = zbus::Proxy::new(&conn, "org.freedesktop.Avahi", "/", "org.freedesktop.Avahi.Server2").await?;
    let server = zbus::Proxy::new(&conn, "org.freedesktop.Avahi", "/", "org.freedesktop.Avahi.Server").await?;
    // Prepare, listen, then Start: nothing found in between is missed.
    let path: zbus::zvariant::OwnedObjectPath = server2.call("ServiceBrowserPrepare", &(-1i32, -1i32, SERVICE, "", 0u32)).await?;
    let browser = zbus::Proxy::new(&conn, "org.freedesktop.Avahi", path, "org.freedesktop.Avahi.ServiceBrowser").await?;
    let mut signals = browser.receive_all_signals().await?;
    browser.call_method("Start", &()).await?;
    while let Some(msg) = signals.next().await {
        let header = msg.header();
        let Some(member) = header.member() else { continue };
        match member.as_str() {
            "ItemNew" => {
                let Ok((interface, protocol, name, kind, domain, _flags)) = msg.body().deserialize::<(i32, i32, String, String, String, u32)>() else { continue };
                let resolved: zbus::Result<Resolved> = server.call("ResolveService", &(interface, protocol, &name, &kind, &domain, -1i32, 0u32)).await;
                match resolved {
                    Ok(r) => {
                        let seen = Seen { interface, protocol, name: name.clone() };
                        let _ = out.send(Event::Found(seen, Nas { name, host: r.5 })).await;
                    }
                    Err(e) => tracing::info!("FellowshipNAS {name} found but not resolved: {e}"),
                }
            }
            "ItemRemove" => {
                let Ok((interface, protocol, name, _kind, _domain, _flags)) = msg.body().deserialize::<(i32, i32, String, String, String, u32)>() else { continue };
                let _ = out.send(Event::Lost(Seen { interface, protocol, name })).await;
            }
            "Failure" => {
                let why = msg.body().deserialize::<String>().unwrap_or_default();
                let _ = out.send(Event::Unavailable(why)).await;
            }
            _ => {}
        }
    }
    Ok(())
}
