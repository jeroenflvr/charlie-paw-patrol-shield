#![no_std]
#![no_main]

mod button;
mod dns;
mod http;
mod leds;
mod patterns;
mod state;
mod storage;

use core::net::Ipv4Addr;
use core::sync::atomic::Ordering;

use embassy_executor::Spawner;
use embassy_futures::select::{Either3, select3};
use embassy_net::{Ipv4Cidr, Runner, Stack, StackResources, StaticConfigV4};
use embassy_time::{Duration, Instant, Ticker, Timer, with_timeout};
use esp_backtrace as _;
use esp_hal::{
    clock::CpuClock,
    flash::Flash,
    gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull},
    ram,
    rmt::{Rmt, RmtConfig, TxConfig},
    rng::Rng,
    time::Rate,
    timer::timg::TimerGroup,
};
use esp_radio::wifi::{
    AuthenticationMethodConfig, Config, ControllerConfig, Interface, WifiController,
    ap::AccessPointConfig, sta::StationConfig,
};
use static_cell::StaticCell;

use crate::leds::Strip;
use crate::patterns::Frame;
use crate::state::{AP_ACTIVE, EST_MA, FEEDBACK, RSSI, STA_CONNECTED, STA_IP, TOGGLE_HOTSPOT};
use crate::storage::Storage;

#[cfg(not(feature = "esp32c6"))]
compile_error!("The shield firmware targets the XIAO ESP32-C6; enable the esp32c6 feature");

esp_bootloader_esp_idf::esp_app_desc!();

const WIFI_SSID: &str = env!("WIFI_SSID");
const WIFI_PASSWORD: &str = env!("WIFI_PASSWORD");
const AP_SSID: &str = env!("AP_SSID");
const AP_PASSWORD: &str = env!("AP_PASSWORD");
const HOSTNAME: &str = env!("HOSTNAME");

const AP_IP: Ipv4Addr = Ipv4Addr::new(192, 168, 4, 1);
/// Start the fallback access point when the station is not connected for this long.
const FALLBACK_AFTER: Duration = Duration::from_secs(30);
/// While the access point is up, retry the home network this often (when nobody uses the AP).
const AP_STA_RETRY: Duration = Duration::from_secs(60);
const FRAME_PERIOD: Duration = Duration::from_millis(20);
/// Save settings to flash once they have not changed for this long.
const SAVE_DELAY: Duration = Duration::from_secs(3);

/// Button feedback flashes: white at this level, on for the first part of each period.
const FEEDBACK_LEVEL: u8 = 60;
const FEEDBACK_PERIOD_MS: u64 = 250;
const FEEDBACK_ON_MS: u64 = 100;

const STA_HTTP_TASKS: usize = 3;
const AP_HTTP_TASKS: usize = 2;

macro_rules! mk_static {
    ($t:ty, $val:expr) => {{
        static STATIC_CELL: StaticCell<$t> = StaticCell::new();
        STATIC_CELL.uninit().write($val)
    }};
}

#[esp_hal::main]
async fn main(spawner: Spawner) -> ! {
    esp_println::logger::init_logger(log::LevelFilter::Info);
    let peripherals = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));

    esp_alloc::heap_allocator!(#[ram(reclaimed)] size: esp_bootloader_esp_idf::RECLAIMED_MEMORY_SIZE);
    esp_alloc::heap_allocator!(size: 64 * 1024);

    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0);

    // XIAO ESP32-C6 RF switch: GPIO3 low powers it, then GPIO14 high selects the external
    // (U.FL) antenna; low would select the onboard one. Both are kept alive by `main`, which
    // never returns.
    let _rf_switch_power = Output::new(peripherals.GPIO3, Level::Low, OutputConfig::default());
    Timer::after(Duration::from_millis(100)).await;
    let _antenna_select = Output::new(peripherals.GPIO14, Level::High, OutputConfig::default());

    // Settings from flash.
    let flash = Flash::new(peripherals.FLASH, Default::default()).unwrap();
    let mut storage = Storage::new(flash);
    if let Some(saved) = storage.as_mut().and_then(Storage::load) {
        log::info!("Loaded saved settings");
        state::SETTINGS.lock(|s| *s.borrow_mut() = saved);
    }

    // The LED chain on D2 (GPIO2). Both TX channels' memory goes to it, so the driver needs to
    // refill the channel RAM less often.
    let rmt = mk_static!(
        Rmt<'static, esp_hal::Blocking>,
        Rmt::new(peripherals.RMT, RmtConfig::default()).unwrap()
    );
    let tx_config = TxConfig::default().with_tick_rate(Rate::from_mhz(10));
    let channel = rmt
        .tx_channel((peripherals.RMT_CH0, peripherals.RMT_CH1), tx_config)
        .unwrap()
        .with_pin(peripherals.GPIO2);
    spawner.spawn(led_task(Strip::new(channel)).unwrap());
    if let Some(storage) = storage {
        spawner.spawn(save_task(storage).unwrap());
    }

    // The button on D3 (GPIO21) switches to GND.
    let button = Input::new(
        peripherals.GPIO21,
        InputConfig::default().with_pull(Pull::Up),
    );
    spawner.spawn(button_task(button).unwrap());

    // The XIAO's user LED on GPIO15 lights when driven low.
    let status_led = Output::new(peripherals.GPIO15, Level::High, OutputConfig::default());
    spawner.spawn(status_led_task(status_led).unwrap());

    // Wi-Fi.
    let station = station_config();
    let initial = match &station {
        Some(sta) => Config::Station(sta.clone()),
        None => Config::AccessPoint(access_point_config()),
    };
    let controller = WifiController::new(
        peripherals.WIFI,
        ControllerConfig::default().with_initial_config(initial),
    )
    .unwrap();

    let rng = Rng::new();
    let seed = (rng.random() as u64) << 32 | rng.random() as u64;

    let mut dhcp = embassy_net::DhcpConfig::default();
    dhcp.hostname = HOSTNAME.try_into().ok();
    let (sta_stack, sta_runner) = embassy_net::new(
        Interface::station(),
        embassy_net::Config::dhcpv4(dhcp),
        mk_static!(StackResources<6>, StackResources::new()),
        seed,
    );
    let (ap_stack, ap_runner) = embassy_net::new(
        Interface::access_point(),
        embassy_net::Config::ipv4_static(StaticConfigV4 {
            address: Ipv4Cidr::new(AP_IP, 24),
            gateway: Some(AP_IP),
            dns_servers: Default::default(),
        }),
        mk_static!(StackResources<6>, StackResources::new()),
        seed ^ 0x5a5a,
    );

    spawner.spawn(wifi_task(controller, station).unwrap());
    spawner.spawn(net_task(sta_runner).unwrap());
    spawner.spawn(net_task(ap_runner).unwrap());
    spawner.spawn(sta_ip_task(sta_stack).unwrap());
    spawner.spawn(mdns_task(sta_stack).unwrap());
    spawner.spawn(dhcp_server_task(ap_stack).unwrap());
    spawner.spawn(captive_dns_task(ap_stack).unwrap());
    for _ in 0..STA_HTTP_TASKS {
        spawner.spawn(http_task(sta_stack).unwrap());
    }
    for _ in 0..AP_HTTP_TASKS {
        spawner.spawn(http_task(ap_stack).unwrap());
    }

    loop {
        Timer::after(Duration::from_secs(3600)).await;
    }
}

fn station_config() -> Option<StationConfig> {
    if WIFI_SSID.is_empty() {
        log::warn!("No WIFI_SSID configured");
        return None;
    }
    let auth = if WIFI_PASSWORD.is_empty() {
        AuthenticationMethodConfig::Open
    } else {
        AuthenticationMethodConfig::WpaWpa2Personal(WIFI_PASSWORD.try_into().unwrap())
    };
    Some(
        StationConfig::default()
            .with_ssid(WIFI_SSID.try_into().unwrap())
            .with_authentication(auth),
    )
}

fn access_point_config() -> AccessPointConfig {
    let auth = if AP_PASSWORD.is_empty() {
        AuthenticationMethodConfig::Open
    } else {
        AuthenticationMethodConfig::Wpa2Personal(AP_PASSWORD.try_into().unwrap())
    };
    AccessPointConfig::default()
        .with_ssid(AP_SSID.try_into().unwrap())
        .with_authentication(auth)
}

#[embassy_executor::task]
async fn led_task(mut strip: Strip) {
    let mut frame: Frame = [[0; 3]; patterns::LEDS];
    let mut ticker = Ticker::every(FRAME_PERIOD);
    let mut feedback: Option<(u8, Instant)> = None;
    loop {
        let settings = state::settings();
        let now = Instant::now();
        let mut ma = patterns::render(&settings, now.as_millis(), &mut frame);
        if let Some(count) = FEEDBACK.try_take() {
            feedback = Some((count, now));
        }
        if let Some((count, start)) = feedback {
            // Button feedback: short white flashes over the pattern.
            let elapsed = (now - start).as_millis();
            if elapsed >= count as u64 * FEEDBACK_PERIOD_MS {
                feedback = None;
            } else if elapsed % FEEDBACK_PERIOD_MS < FEEDBACK_ON_MS {
                frame = [[FEEDBACK_LEVEL; 3]; patterns::LEDS];
                ma = ma.max(patterns::LEDS as u32 * FEEDBACK_LEVEL as u32 * 3 * 16 / 255);
            }
        }
        EST_MA.store(ma, Ordering::Relaxed);
        strip.write(&frame);
        ticker.next().await;
    }
}

#[embassy_executor::task]
async fn button_task(button: Input<'static>) {
    button::run(button).await
}

/// Lights the board's LED while the shield is on the home Wi-Fi (not in hotspot mode).
#[embassy_executor::task]
async fn status_led_task(mut led: Output<'static>) {
    loop {
        let wifi_mode =
            STA_CONNECTED.load(Ordering::Relaxed) && !AP_ACTIVE.load(Ordering::Relaxed);
        led.set_level(if wifi_mode { Level::Low } else { Level::High });
        Timer::after(Duration::from_millis(250)).await;
    }
}

#[embassy_executor::task]
async fn save_task(mut storage: Storage) {
    loop {
        state::SETTINGS_CHANGED.wait().await;
        // Wait until the settings stop changing (e.g. a slider being dragged).
        while with_timeout(SAVE_DELAY, state::SETTINGS_CHANGED.wait())
            .await
            .is_ok()
        {}
        storage.save(&state::settings());
    }
}

/// Keeps the station connected and runs the access point while it cannot connect, or while
/// the button has switched it on.
#[embassy_executor::task]
async fn wifi_task(mut controller: WifiController<'static>, station: Option<StationConfig>) {
    let Some(station) = station else {
        AP_ACTIVE.store(true, Ordering::Relaxed);
        log::info!("Access point '{AP_SSID}' at http://{AP_IP}/");
        // Only the access point runs; there is nothing to manage.
        core::future::pending::<()>().await;
        return;
    };

    let mut disconnected_since = Instant::now();
    let mut ap_forced = false;
    // Set when the button switched the hotspot off, so it does not stay on just because the
    // station is not connected yet; the fallback still returns after FALLBACK_AFTER.
    let mut ap_dismissed = false;
    let mut ap_clients: u32 = 0;
    loop {
        let ap_on = AP_ACTIVE.load(Ordering::Relaxed);
        let connected = controller.is_connected();
        STA_CONNECTED.store(connected, Ordering::Relaxed);
        let want_ap = ap_forced
            || (!connected
                && ((ap_on && !ap_dismissed) || disconnected_since.elapsed() > FALLBACK_AFTER));
        if want_ap != ap_on {
            let config = if want_ap {
                Config::AccessPointStation(station.clone(), access_point_config())
            } else {
                Config::Station(station.clone())
            };
            match controller.set_config(&config) {
                Ok(()) => {
                    AP_ACTIVE.store(want_ap, Ordering::Relaxed);
                    ap_clients = 0;
                    ap_dismissed = false;
                    // Changing the mode drops the station; give it time to reconnect before
                    // the fallback access point counts it as unreachable.
                    disconnected_since = Instant::now();
                    if want_ap {
                        log::info!("Access point '{AP_SSID}' at http://{AP_IP}/");
                    } else {
                        log::info!("Access point stopped");
                    }
                }
                Err(e) => {
                    log::error!("Changing the Wi-Fi mode failed: {e:?}");
                    Timer::after(Duration::from_secs(1)).await;
                }
            }
            // Changing the mode can drop the connection; look again.
            continue;
        }

        if connected {
            if wait_while_connected(&mut controller).await {
                ap_forced = !ap_on;
                ap_dismissed = ap_on;
            } else {
                RSSI.store(0, Ordering::Relaxed);
                disconnected_since = Instant::now();
            }
            continue;
        }

        if ap_on {
            // Scanning for the home network would disturb phones on the access point, so only
            // retry it periodically while nobody is connected.
            let wait = select3(
                Timer::after(AP_STA_RETRY),
                controller.wait_for_access_point_connected_event_async(),
                TOGGLE_HOTSPOT.wait(),
            )
            .await;
            match wait {
                Either3::First(()) if ap_clients == 0 => {}
                Either3::Second(Ok(esp_radio::wifi::ap::EventInfo::Connected(_))) => {
                    ap_clients += 1;
                    continue;
                }
                Either3::Second(Ok(esp_radio::wifi::ap::EventInfo::Disconnected(_))) => {
                    ap_clients = ap_clients.saturating_sub(1);
                    continue;
                }
                Either3::Third(()) => {
                    // The hotspot is on here, so the toggle switches it off. Restart the
                    // fallback timer, or the fallback would switch it straight back on.
                    ap_forced = false;
                    ap_dismissed = true;
                    disconnected_since = Instant::now();
                    continue;
                }
                _ => continue,
            }
        }

        log::info!("Connecting to '{WIFI_SSID}'...");
        match with_timeout(Duration::from_secs(20), controller.connect_async()).await {
            Ok(Ok(_)) => log::info!("Connected to '{WIFI_SSID}'"),
            Ok(Err(e)) => {
                log::warn!("Wi-Fi connection failed: {e:?}");
                Timer::after(Duration::from_secs(3)).await;
            }
            Err(_) => {
                log::warn!("Wi-Fi connection timed out");
                let _ = controller.disconnect_async().await;
            }
        }
    }
}

/// Waits until the station disconnects (returns false) or the button toggles the hotspot
/// (returns true), updating the signal strength meanwhile.
async fn wait_while_connected(controller: &mut WifiController<'static>) -> bool {
    loop {
        if let Ok(rssi) = controller.rssi() {
            RSSI.store(rssi, Ordering::Relaxed);
        }
        let wait = select3(
            controller.wait_for_disconnect_async(),
            Timer::after(Duration::from_secs(5)),
            TOGGLE_HOTSPOT.wait(),
        )
        .await;
        match wait {
            Either3::First(result) => {
                log::warn!("Wi-Fi disconnected: {result:?}");
                return false;
            }
            Either3::Second(()) => {}
            Either3::Third(()) => return true,
        }
    }
}

#[embassy_executor::task(pool_size = 2)]
async fn net_task(mut runner: Runner<'static, Interface>) {
    runner.run().await
}

#[embassy_executor::task]
async fn sta_ip_task(stack: Stack<'static>) {
    loop {
        stack.wait_config_up().await;
        if let Some(config) = stack.config_v4() {
            let ip = config.address.address();
            STA_IP.store(ip.to_bits(), Ordering::Relaxed);
            log::info!("Control page: http://{ip}/ or http://{HOSTNAME}.local/");
        }
        stack.wait_config_down().await;
        STA_IP.store(0, Ordering::Relaxed);
    }
}

#[embassy_executor::task]
async fn mdns_task(stack: Stack<'static>) {
    dns::mdns_responder(stack, HOSTNAME).await
}

#[embassy_executor::task]
async fn captive_dns_task(stack: Stack<'static>) {
    dns::captive_dns(stack, AP_IP).await
}

#[embassy_executor::task]
async fn dhcp_server_task(stack: Stack<'static>) {
    use core::net::{SocketAddr, SocketAddrV4};
    use edge_dhcp::{
        io::{self, DEFAULT_SERVER_PORT},
        server::{Server, ServerOptions},
    };
    use edge_nal::UdpBind;
    use edge_nal_embassy::{Udp, UdpBuffers};

    let mut buf = [0u8; 1500];
    let mut gateway = [Ipv4Addr::UNSPECIFIED];
    let dns = [AP_IP];
    let buffers = UdpBuffers::<1, 1024, 1024, 4>::new();
    let udp = Udp::new(stack, &buffers);
    let mut socket = udp
        .bind(SocketAddr::V4(SocketAddrV4::new(
            Ipv4Addr::UNSPECIFIED,
            DEFAULT_SERVER_PORT,
        )))
        .await
        .unwrap();
    let mut options = ServerOptions::new(AP_IP, Some(&mut gateway));
    options.dns = &dns;
    let mut server = Server::<_, 16>::new_with_et(AP_IP);
    loop {
        if let Err(e) = io::server::run(&mut server, &options, &mut socket, &mut buf).await {
            log::warn!("DHCP server error: {e:?}");
        }
        Timer::after(Duration::from_millis(500)).await;
    }
}

#[embassy_executor::task(pool_size = STA_HTTP_TASKS + AP_HTTP_TASKS)]
async fn http_task(stack: Stack<'static>) {
    http::serve(stack, HOSTNAME).await
}
