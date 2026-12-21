//! Edge runtime firmware, step 3b: join Wi-Fi, then run two Wasm containers
//! side by side in WAMR (see wasm.rs) and log what each costs in RAM.
//! Blinks the on-board LED (GPIO2 on most ESP32 DevKit boards) and prints a
//! heartbeat with heap and link state every second.

mod wasm;

use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::delay::FreeRtos;
use esp_idf_svc::hal::gpio::PinDriver;
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::sys::{self, EspError};
use esp_idf_svc::wifi::{AuthMethod, BlockingWifi, ClientConfiguration, Configuration, EspWifi};

/// From the git-ignored wifi.local.toml, via build.rs. Empty means no Wi-Fi.
const SSID: &str = env!("EDGE_WIFI_SSID");
const PASSWORD: &str = env!("EDGE_WIFI_PASSWORD");

fn main() -> Result<(), EspError> {
    // Needed once: links ESP-IDF patches the Rust std runtime depends on.
    sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();

    log::info!("edge-firmware {} starting", env!("CARGO_PKG_VERSION"));
    log_memory("boot");

    let peripherals = Peripherals::take()?;
    let mut led = PinDriver::output(peripherals.pins.gpio2)?;

    let sys_loop = EspSystemEventLoop::take()?;
    let nvs = EspDefaultNvsPartition::take()?;
    let mut wifi = BlockingWifi::wrap(
        EspWifi::new(peripherals.modem, sys_loop.clone(), Some(nvs))?,
        sys_loop,
    )?;

    if SSID.is_empty() {
        log::warn!("no ssid in wifi.local.toml: running without Wi-Fi");
    } else if let Err(e) = connect(&mut wifi) {
        // Keep running: the heartbeat loop retries, so a bad router day is not a boot loop.
        log::error!("Wi-Fi connect to {SSID:?} failed: {e}");
    }

    wasm::demo();

    for beat in 0u32.. {
        led.toggle()?;
        if beat % 2 == 0 {
            let up = wifi.is_connected().unwrap_or(false);
            // SAFETY: FFI queries without arguments.
            let (free, min_free) = unsafe {
                (
                    sys::esp_get_free_heap_size(),
                    sys::esp_get_minimum_free_heap_size(),
                )
            };
            log::info!(
                "heartbeat {} | wifi {} | free heap {free} B | min free {min_free} B",
                beat / 2,
                if up { "up" } else { "down" },
            );
            // Retry every 10 s while the link is down.
            if !up && !SSID.is_empty() && beat % 20 == 0 {
                if let Err(e) = connect(&mut wifi) {
                    log::warn!("Wi-Fi reconnect failed: {e}");
                }
            }
        }
        FreeRtos::delay_ms(500);
    }
    Ok(())
}

fn connect(wifi: &mut BlockingWifi<EspWifi<'static>>) -> Result<(), EspError> {
    if !wifi.is_started()? {
        wifi.set_configuration(&Configuration::Client(ClientConfiguration {
            ssid: SSID.try_into().expect("checked by build.rs"),
            password: PASSWORD.try_into().expect("checked by build.rs"),
            // Minimum accepted: WPA2 also joins WPA2/WPA3 mixed-mode routers.
            auth_method: AuthMethod::WPA2Personal,
            ..Default::default()
        }))?;
        wifi.start()?;
        log_memory("wifi started");
    }
    log::info!("joining {SSID:?}");
    wifi.connect()?;
    wifi.wait_netif_up()?;
    let ip = wifi.wifi().sta_netif().get_ip_info()?;
    log::info!("Wi-Fi up: ip {} gateway {}", ip.ip, ip.subnet.gateway);
    log_memory("wifi connected");
    Ok(())
}

fn log_memory(stage: &str) {
    // SAFETY: FFI queries; the version string is static and NUL-terminated.
    let (idf, internal, largest, psram) = unsafe {
        (
            core::ffi::CStr::from_ptr(sys::esp_get_idf_version()),
            sys::heap_caps_get_free_size(sys::MALLOC_CAP_INTERNAL),
            sys::heap_caps_get_largest_free_block(sys::MALLOC_CAP_INTERNAL),
            sys::heap_caps_get_free_size(sys::MALLOC_CAP_SPIRAM),
        )
    };
    log::info!(
        "[mem {stage}] ESP-IDF {} | free internal {internal} B | largest block {largest} B | PSRAM {psram} B",
        idf.to_string_lossy(),
    );
}
