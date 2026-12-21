use crate::instance::InstanceLock;
use crate::{DEFAULT_DASHBOARD_URL, DEFAULT_PORT, DEFAULT_WEB_PORT};
use exollmapi_core::Config;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::process::{Command, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tao::event::StartCause;
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    platform::run_return::EventLoopExtRunReturn,
    window::{Icon as WindowIcon, Window, WindowBuilder},
};
use tokio::sync::oneshot;
use tray_icon::{
    Icon as TrayIconImage, MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};
use wry::WebViewBuilder;

const MAX_HEALTH_RESPONSE_BYTES: u64 = 2048;
const TRAY_PANEL_URL: &str = "http://127.0.0.1:20087/tray";
const TRAY_PANEL_SIZE: LogicalSize<f64> = LogicalSize::new(420.0, 520.0);
const DASHBOARD_SIZE: LogicalSize<f64> = LogicalSize::new(1440.0, 900.0);
const OPEN_DASHBOARD_MENU_ID: &str = "open-dashboard";
const QUIT_MENU_ID: &str = "quit";

enum AppEvent {
    OpenDashboard,
    ShowTrayPanel,
    ToggleTrayPanel,
    HideTrayPanel,
    Quit,
    AutostartStatus,
    ToggleAutostart(bool),
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let _instance_lock = InstanceLock::acquire()?;
    let mut event_loop_builder = EventLoopBuilder::<AppEvent>::with_user_event();
    #[cfg(target_os = "linux")]
    {
        use tao::platform::unix::EventLoopBuilderExtUnix;
        event_loop_builder.with_app_id("io.exollmai.ExoLlmAI");
    }
    let mut event_loop = event_loop_builder.build();
    let window_builder = WindowBuilder::new();
    #[cfg(target_os = "linux")]
    let window_builder = {
        use tao::platform::unix::WindowBuilderExtUnix;
        window_builder.with_default_vbox(true)
    };
    let window = window_builder
        .with_title("ExoLlmAI")
        .with_window_icon(Some(app_window_icon()?))
        .with_inner_size(TRAY_PANEL_SIZE)
        .with_min_inner_size(LogicalSize::new(360.0, 440.0))
        .with_resizable(false)
        .with_decorations(false)
        .build(&event_loop)?;
    let gateway = ensure_gateway(DEFAULT_PORT)?;
    let event_proxy = event_loop.create_proxy();
    let webview = create_webview(&window, TRAY_PANEL_URL, event_proxy.clone())?;
    eprintln!("ExoLlmAI application ready.");

    let window_and_webview = (window, webview);
    let mut gateway = gateway;
    let mut tray: Option<TrayIcon> = None;
    let mut tray_error = None;
    let mut panel_mode = true;
    let exit_code = event_loop.run_return(|event, _, control_flow| {
        let _keep_alive = &window_and_webview;
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(150));

        if matches!(&event, Event::NewEvents(StartCause::Init))
            && tray.is_none()
            && tray_error.is_none()
        {
            match build_tray() {
                Ok(icon) => {
                    eprintln!("ExoLlmAI is running in the system tray.");
                    tray = Some(icon);
                }
                Err(error) => {
                    tray_error = Some(error.to_string());
                    *control_flow = ControlFlow::Exit;
                }
            }
        }

        let window = &window_and_webview.0;
        let webview = &window_and_webview.1;
        let mut should_quit = false;
        match &event {
            Event::UserEvent(AppEvent::OpenDashboard) => {
                panel_mode = false;
                window.set_title("ExoLlmAI");
                window.set_decorations(true);
                window.set_resizable(true);
                window.set_min_inner_size(Some(LogicalSize::new(960.0, 640.0)));
                window.set_inner_size(DASHBOARD_SIZE);
                if let Err(error) = webview.load_url(DEFAULT_DASHBOARD_URL) {
                    eprintln!("Could not open the ExoLlmAI dashboard: {error}");
                }
                window.set_visible(true);
                window.set_focus();
            }
            Event::UserEvent(AppEvent::ShowTrayPanel) => {
                panel_mode = true;
                window.set_title("ExoLlmAI");
                window.set_decorations(false);
                window.set_resizable(false);
                window.set_min_inner_size(Some(LogicalSize::new(360.0, 440.0)));
                window.set_inner_size(TRAY_PANEL_SIZE);
                if let Err(error) = webview.load_url(TRAY_PANEL_URL) {
                    eprintln!("Could not open the ExoLlmAI quick panel: {error}");
                }
                window.set_visible(true);
                window.set_focus();
            }
            Event::UserEvent(AppEvent::ToggleTrayPanel) => {
                if panel_mode && window.is_visible() {
                    window.set_visible(false);
                } else if let Err(error) = event_proxy.send_event(AppEvent::ShowTrayPanel) {
                    eprintln!("Could not show the ExoLlmAI quick panel: {error}");
                }
            }
            Event::UserEvent(AppEvent::HideTrayPanel) => window.set_visible(false),
            Event::UserEvent(AppEvent::Quit) => should_quit = true,
            Event::UserEvent(AppEvent::AutostartStatus) => {
                let enabled = autostart_enabled();
                let script = format!("window.__exollmaiSetAutostart({enabled})");
                if let Err(error) = webview.evaluate_script(&script) {
                    eprintln!("Could not display the start-at-login setting: {error}");
                }
            }
            Event::UserEvent(AppEvent::ToggleAutostart(enabled)) => {
                let enabled = *enabled;
                let result = set_autostart(enabled);
                let script = match result {
                    Ok(()) => format!("window.__exollmaiAutostartResult({enabled},null)"),
                    Err(error) => {
                        let error = serde_json::to_string(&error.to_string())
                            .unwrap_or_else(|_| "\"Could not update start-at-login.\"".into());
                        format!("window.__exollmaiAutostartResult({enabled},{error})")
                    }
                };
                if let Err(error) = webview.evaluate_script(&script) {
                    eprintln!("Could not display the start-at-login result: {error}");
                }
            }
            _ => {}
        }
        if tray.is_some() {
            while let Ok(event) = MenuEvent::receiver().try_recv() {
                match event.id.as_ref() {
                    OPEN_DASHBOARD_MENU_ID => {
                        if let Err(error) = event_proxy.send_event(AppEvent::OpenDashboard) {
                            eprintln!("Could not open the ExoLlmAI dashboard: {error}");
                        }
                    }
                    QUIT_MENU_ID => should_quit = true,
                    _ => {}
                }
            }

            while let Ok(event) = TrayIconEvent::receiver().try_recv() {
                if matches!(
                    event,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        ..
                    } | TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    }
                ) {
                    if let Err(error) = event_proxy.send_event(AppEvent::ToggleTrayPanel) {
                        eprintln!("Could not toggle the ExoLlmAI quick panel: {error}");
                    }
                }
            }

            if matches!(
                &event,
                Event::WindowEvent {
                    event: WindowEvent::CloseRequested,
                    window_id,
                    ..
                } if *window_id == window.id()
            ) {
                window.set_visible(false);
                if !panel_mode {
                    panel_mode = true;
                    window.set_decorations(false);
                    window.set_resizable(false);
                    window.set_min_inner_size(Some(LogicalSize::new(360.0, 440.0)));
                    window.set_inner_size(TRAY_PANEL_SIZE);
                    if let Err(error) = webview.load_url(TRAY_PANEL_URL) {
                        eprintln!("Could not restore the ExoLlmAI quick panel: {error}");
                    }
                }
                eprintln!(
                    "ExoLlmAI window hidden; the local server is still running in the system tray."
                );
            }

            if panel_mode
                && matches!(
                    &event,
                    Event::WindowEvent {
                        event: WindowEvent::Focused(false),
                        window_id,
                        ..
                    } if *window_id == window.id()
                )
            {
                window.set_visible(false);
            }
        }

        if should_quit {
            *control_flow = ControlFlow::Exit;
            gateway.take();
            tray.take();
        }
    });
    if exit_code != 0 {
        return Err(format!("Native application event loop exited with code {exit_code}").into());
    }
    if let Some(error) = tray_error {
        return Err(format!("Could not create the ExoLlmAI system tray icon: {error}").into());
    }
    Ok(())
}

fn autostart_path() -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    #[cfg(target_os = "linux")]
    {
        let config_dir = match std::env::var_os("XDG_CONFIG_HOME") {
            Some(path) => std::path::PathBuf::from(path),
            None => std::env::var_os("HOME")
                .map(std::path::PathBuf::from)
                .ok_or("HOME is not set")?
                .join(".config"),
        };
        Ok(config_dir
            .join("autostart")
            .join("io.exollmai.ExoLlmAI.desktop"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("Start at login is not supported on this platform".into())
    }
}

fn autostart_enabled() -> bool {
    autostart_path().is_ok_and(|path| path.is_file())
}

fn set_autostart(enabled: bool) -> Result<(), Box<dyn std::error::Error>> {
    let path = autostart_path()?;
    if enabled {
        let executable = std::env::current_exe()?;
        let executable = executable
            .to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        let contents = format!(
            "[Desktop Entry]\nType=Application\nName=ExoLlmAI\nComment=Start the ExoLlmAI local gateway\nExec=\"{executable}\" desktop\nIcon=io.exollmai.ExoLlmAI\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
        );
        let parent = path
            .parent()
            .ok_or("Autostart path has no parent directory")?;
        std::fs::create_dir_all(parent)?;
        std::fs::write(path, contents)?;
    } else if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

fn build_tray() -> Result<TrayIcon, Box<dyn std::error::Error>> {
    let menu = Menu::new();
    let status = MenuItem::new(
        format!("Server running - 127.0.0.1:{DEFAULT_PORT}"),
        false,
        None,
    );
    let open_dashboard = MenuItem::with_id(OPEN_DASHBOARD_MENU_ID, "Open Dashboard", true, None);
    let separator = PredefinedMenuItem::separator();
    let quit = MenuItem::with_id(QUIT_MENU_ID, "Quit ExoLlmAI", true, None);
    menu.append(&status)?;
    menu.append(&separator)?;
    menu.append(&open_dashboard)?;
    menu.append(&quit)?;

    let icon = TrayIconImage::from_rgba(tray_icon_rgba()?, 32, 32)?;
    TrayIconBuilder::new()
        .with_tooltip("ExoLlmAI - Local server running")
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()
        .map_err(Into::into)
}

fn app_window_icon() -> Result<WindowIcon, Box<dyn std::error::Error>> {
    WindowIcon::from_rgba(
        load_icon_rgba(include_bytes!("../assets/app-icon.png"), 64)?,
        64,
        64,
    )
    .map_err(Into::into)
}

fn tray_icon_rgba() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    load_icon_rgba(include_bytes!("../assets/tray.png"), 32)
}

fn load_icon_rgba(bytes: &[u8], size: u32) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let icon = image::load_from_memory(bytes)?
        .resize_exact(size, size, image::imageops::FilterType::Lanczos3)
        .into_rgba8();
    Ok(icon.into_raw())
}

pub fn run_web() -> Result<(), Box<dyn std::error::Error>> {
    let _instance_lock = InstanceLock::acquire()?;
    let gateway = ensure_gateway(DEFAULT_WEB_PORT)?;
    let url = format!("http://127.0.0.1:{DEFAULT_WEB_PORT}/");
    eprintln!("Web dashboard ready at {url}.");
    open_dashboard(&url)?;
    if let Some(gateway) = gateway {
        gateway.wait()
    } else {
        Ok(())
    }
}

fn create_webview(
    window: &Window,
    url: &str,
    event_proxy: tao::event_loop::EventLoopProxy<AppEvent>,
) -> wry::Result<wry::WebView> {
    let builder = WebViewBuilder::new()
        .with_url(url)
        .with_ipc_handler(move |request| {
            let event = match request.body().as_str() {
                "open-dashboard" => Some(AppEvent::OpenDashboard),
                "hide-panel" => Some(AppEvent::HideTrayPanel),
                "quit" => Some(AppEvent::Quit),
                "autostart-status" => Some(AppEvent::AutostartStatus),
                "autostart:true" => Some(AppEvent::ToggleAutostart(true)),
                "autostart:false" => Some(AppEvent::ToggleAutostart(false)),
                _ => None,
            };
            if let Some(event) = event
                && let Err(error) = event_proxy.send_event(event)
            {
                eprintln!("Could not send a desktop panel action: {error}");
            }
        });
    #[cfg(target_os = "linux")]
    {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let container = window.default_vbox().ok_or_else(|| {
            wry::Error::Io(std::io::Error::other(
                "Native window is missing its GTK content container",
            ))
        })?;
        builder.build_gtk(container)
    }
    #[cfg(not(target_os = "linux"))]
    {
        builder.build(window)
    }
}

fn ensure_gateway(port: u16) -> Result<Option<RunningServer>, Box<dyn std::error::Error>> {
    if gateway_ready(port) {
        return Ok(None);
    }
    if gateway_port_occupied(port) {
        return Err(format!(
            "Port {port} is in use by a service that is not the ExoLlmAI Rust dashboard"
        )
        .into());
    }

    let (shutdown, shutdown_rx) = oneshot::channel();
    let thread = thread::Builder::new()
        .name("exollmai-server-runtime".into())
        .spawn(move || run_embedded_server(port, shutdown_rx))?;
    let started_at = Instant::now();
    let mut startup_notice_printed = false;

    loop {
        if gateway_ready(port) {
            eprintln!("Dashboard server ready at http://127.0.0.1:{port}/.");
            return Ok(Some(RunningServer {
                shutdown: Some(shutdown),
                thread: Some(thread),
            }));
        }
        if thread.is_finished() {
            return join_gateway_thread(thread).map(|()| None);
        }
        if !startup_notice_printed && started_at.elapsed() >= Duration::from_secs(5) {
            eprintln!("Waiting for the local dashboard server to start...");
            startup_notice_printed = true;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn open_dashboard(url: &str) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    let result = Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();

    #[cfg(target_os = "macos")]
    let result = Command::new("open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();

    #[cfg(target_os = "windows")]
    let result = Command::new("cmd")
        .args(["/C", "start", "", url])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    let result: std::io::Result<std::process::Child> = Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "No browser launcher",
    ));

    result.map(|_| ())
}

fn gateway_ready(port: u16) -> bool {
    let address = match ("127.0.0.1", port).to_socket_addrs() {
        Ok(mut addresses) => match addresses.next() {
            Some(address) => address,
            None => return false,
        },
        Err(_) => return false,
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&address, Duration::from_millis(300)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    if stream
        .write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let response = match read_bounded_response(stream) {
        Ok(response) => response,
        Err(_) => return false,
    };
    let response_lower = String::from_utf8_lossy(&response).to_ascii_lowercase();
    let status_ok =
        response_lower.starts_with("http/1.1 200 ") || response_lower.starts_with("http/1.0 200 ");
    status_ok && response_lower.contains("x-exollmai-dashboard: rust")
}

fn gateway_port_occupied(port: u16) -> bool {
    TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_millis(300),
    )
    .is_ok()
}

fn read_bounded_response(stream: impl Read) -> std::io::Result<Vec<u8>> {
    let mut response = Vec::with_capacity(MAX_HEALTH_RESPONSE_BYTES as usize);
    stream
        .take(MAX_HEALTH_RESPONSE_BYTES)
        .read_to_end(&mut response)?;
    Ok(response)
}

struct RunningServer {
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<Result<(), String>>>,
}

impl RunningServer {
    fn wait(mut self) -> Result<(), Box<dyn std::error::Error>> {
        let Some(thread) = self.thread.take() else {
            return Ok(());
        };
        join_gateway_thread(thread)
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(thread) = self.thread.take() {
            match thread.join() {
                Ok(Ok(())) => {}
                Ok(Err(message)) => eprintln!("Gateway shutdown failed: {message}"),
                Err(_) => eprintln!("Gateway server thread panicked during shutdown"),
            }
        }
    }
}

fn join_gateway_thread(
    thread: JoinHandle<Result<(), String>>,
) -> Result<(), Box<dyn std::error::Error>> {
    match thread.join() {
        Ok(Ok(())) => Ok(()),
        Ok(Err(message)) => Err(std::io::Error::other(message).into()),
        Err(_) => Err("ExoLlmAI server thread panicked".into()),
    }
}

fn run_embedded_server(port: u16, shutdown_rx: oneshot::Receiver<()>) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .thread_name("exollmai-server")
        .build()
        .map_err(|error| format!("Could not start server runtime: {error}"))?;

    runtime.block_on(async move {
        let mut config =
            Config::load().map_err(|error| format!("Could not load configuration: {error}"))?;
        config.server.host = "127.0.0.1".into();
        config.server.port = port;
        let app = exollmapi_server::create_app_with_config(config)
            .await
            .map_err(|error| format!("Could not initialize gateway: {error}"))?;
        let address = format!("127.0.0.1:{port}");
        let listener = tokio::net::TcpListener::bind(&address)
            .await
            .map_err(|error| format!("Could not bind gateway at {address}: {error}"))?;
        let result = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async {
            let _ = shutdown_rx.await;
        })
        .await;
        match result {
            Ok(()) => Ok(()),
            Err(error) => Err(format!("Gateway stopped unexpectedly: {error}")),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn health_response_read_is_bounded() {
        let response = read_bounded_response(std::io::Cursor::new(vec![b'x'; 4096])).unwrap();
        assert_eq!(response.len(), MAX_HEALTH_RESPONSE_BYTES as usize);
    }

    #[test]
    fn dashboard_url_points_to_existing_rust_dashboard() {
        assert_eq!(DEFAULT_DASHBOARD_URL, "http://127.0.0.1:20087/");
    }

    #[test]
    fn embedded_app_and_tray_icons_decode_to_rgba() {
        assert_eq!(
            load_icon_rgba(include_bytes!("../assets/app-icon.png"), 64)
                .unwrap()
                .len(),
            64 * 64 * 4
        );
        assert_eq!(tray_icon_rgba().unwrap().len(), 32 * 32 * 4);
    }

    #[test]
    fn health_poller_accepts_only_a_successful_ready_response() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let responder = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 256];
            let length = stream.read(&mut request).unwrap();
            assert!(request[..length].starts_with(b"GET / HTTP/1.1"));
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nx-exollmai-dashboard: rust\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                )
                .unwrap();
        });

        assert!(gateway_ready(port));
        responder.join().unwrap();
    }

    #[test]
    fn health_poller_rejects_non_success_responses() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let responder = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 256];
            let _ = stream.read(&mut request).unwrap();
            stream
                .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .unwrap();
        });

        assert!(!gateway_ready(port));
        responder.join().unwrap();
    }
}
