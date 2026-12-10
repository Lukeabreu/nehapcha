//! Runs the mobile server with synthetic captcha frames for the WebRTC harness
//! (`tools/webrtc-loopback.html`) and for testing the mobile app.
//!
//! Usage: `cargo run --example mobile_loopback -- [host:port]` (default `0.0.0.0:8765`);
//! stop it with Ctrl+C.

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use nehapcha_lib::{
    capture::Frame,
    input::model::{InputBackend, InputError, Key, MouseButton},
    mobile::{
        devices::PairedDevices,
        server::{MobileServer, MobileServerConfig},
        webrtc::WebRtcConfig,
    },
};

const WIDTH: u32 = 250;
const HEIGHT: u32 = 270;
const FRAME_INTERVAL: Duration = Duration::from_millis(1_000 / 15);
const PHASE: Duration = Duration::from_secs(30);

struct PrintingInput;

impl PrintingInput {
    fn log(&self, action: String) -> Result<(), InputError> {
        println!("input: {action}");
        Ok(())
    }
}

impl InputBackend for PrintingInput {
    fn key_down(&mut self, key: Key) -> Result<(), InputError> {
        self.log(format!("key_down {key:?}"))
    }
    fn key_up(&mut self, key: Key) -> Result<(), InputError> {
        self.log(format!("key_up {key:?}"))
    }
    fn mouse_down(&mut self, button: MouseButton) -> Result<(), InputError> {
        self.log(format!("mouse_down {button:?}"))
    }
    fn mouse_up(&mut self, button: MouseButton) -> Result<(), InputError> {
        self.log(format!("mouse_up {button:?}"))
    }
    fn mouse_move(&mut self, x: i32, y: i32, relative: bool) -> Result<(), InputError> {
        self.log(format!("mouse_move {x},{y} relative={relative}"))
    }
    fn release_all(&mut self) -> Result<(), InputError> {
        self.log("release_all".to_owned())
    }
    fn health(&mut self) -> Result<(), InputError> {
        Ok(())
    }
    fn foreground_window_title(&mut self) -> Result<Option<String>, InputError> {
        Ok(None)
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Address other devices on the LAN can reach; connecting a UDP socket sends nothing.
fn lan_ip() -> IpAddr {
    UdpSocket::bind("0.0.0.0:0")
        .and_then(|socket| {
            socket.connect("10.255.255.255:9")?;
            socket.local_addr()
        })
        .map(|address| address.ip())
        .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST))
}

fn synthetic_frame(tick: u64) -> Frame {
    let mut gray = vec![0_u8; (WIDTH * HEIGHT) as usize];
    let bar = (tick * 4 % u64::from(WIDTH)) as u32;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let base = ((x + y) / 2 % 64) as u8 + 40;
            let on_bar =
                x.abs_diff(bar) < 12 || y.abs_diff((tick * 3 % u64::from(HEIGHT)) as u32) < 6;
            gray[(y * WIDTH + x) as usize] = if on_bar { 240 } else { base };
        }
    }
    Frame {
        width: WIDTH,
        height: HEIGHT,
        gray,
        captured_at_ms: unix_ms(),
        origin_x: 0,
        origin_y: 0,
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let address: SocketAddr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "0.0.0.0:8765".to_owned())
        .parse()?;
    let directory = std::env::temp_dir().join("nehapcha-mobile-loopback");
    std::fs::create_dir_all(&directory)?;
    let store = PairedDevices::load(&directory.join("paired_devices.json"))?;
    let server = MobileServer::bind_with_input(
        MobileServerConfig {
            host: address.ip(),
            port: address.port(),
            name: "nehapcha-loopback".to_owned(),
        },
        store,
        None,
        Some(Box::new(PrintingInput)),
    )
    .await?;
    server.set_webrtc_config(WebRtcConfig {
        include_loopback: true,
        ..WebRtcConfig::default()
    });
    server.set_foreground(true);
    server.set_interactive(true).await?;

    let qr_host = if address.ip().is_unspecified() {
        lan_ip()
    } else {
        address.ip()
    };
    let offer = server.make_pairing(&qr_host.to_string(), unix_ms() / 1_000);
    println!("pc_id: {}", offer.pc_id);
    println!("pairing QR payload: {}", offer.to_json());

    let started = Instant::now();
    let mut ticker = tokio::time::interval(FRAME_INTERVAL);
    let mut frame_id = 0_u64;
    let mut showing = false;
    let mut last_report = Instant::now();
    loop {
        ticker.tick().await;
        let want_captcha = (started.elapsed().as_secs() / PHASE.as_secs()).is_multiple_of(2);
        if want_captcha != showing {
            showing = want_captcha;
            if showing {
                frame_id += 1;
                server.publish_appeared(frame_id, &synthetic_frame(frame_id), unix_ms())?;
                println!("captcha appeared at frame {frame_id}");
            } else {
                server.publish_gone();
                println!("captcha gone after frame {frame_id}");
            }
            continue;
        }
        if showing {
            frame_id += 1;
            server.publish_live(frame_id, &synthetic_frame(frame_id))?;
        }
        if last_report.elapsed() >= Duration::from_secs(10) {
            last_report = Instant::now();
            println!(
                "connections: {:?} metrics: {:?}",
                server.connections(),
                server.metrics()
            );
        }
    }
}
