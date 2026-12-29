use std::io::{BufRead as _, ErrorKind, Read as _, Write};
use std::iter::Peekable;
use std::path::{Path, PathBuf};
use std::{env, slice};

use anyhow::{anyhow, bail, Context};
use base64::Engine as _;
use niri_config::OutputName;
use niri_ipc::agent::{AgentAction, AgentCapture};
use niri_ipc::socket::{Socket, SOCKET_PATH_ENV};
use niri_ipc::{
    Action, Cast, CastKind, CastTarget, Event, KeyboardLayouts, LogicalOutput, Mode, Output,
    OutputConfigChanged, Overview, Request, Response, Transform, Window, WindowLayout,
};
use serde_json::json;

use crate::cli::Msg;
use crate::utils::version;

pub fn handle_msg(mut msg: Msg, json: bool, print_request: bool) -> anyhow::Result<()> {
    // Shells that niri didn't start, like a coding agent's, don't have NIRI_SOCKET, and long-lived
    // programs keep the one of a niri that has since restarted.
    let socket_exists = env::var_os(SOCKET_PATH_ENV)
        .is_some_and(|path| !path.is_empty() && Path::new(&path).exists());
    if !socket_exists {
        if let Some(path) = find_niri_socket() {
            env::set_var(SOCKET_PATH_ENV, path);
        }
    }

    if json
        && matches!(
            msg,
            Msg::Windows {
                group_by: Some(_),
                ..
            }
        )
    {
        bail!("--group-by is only available for text output; JSON remains a flat window array");
    }
    // For actions taking paths, prepend the niri CLI's working directory.
    if let Msg::Action {
        action:
            Action::Screenshot { path, .. }
            | Action::ScreenshotScreen { path, .. }
            | Action::ScreenshotWindow { path, .. },
    } = &mut msg
    {
        if let Some(path) = path {
            ensure_absolute_path(path).context("error making the path absolute")?;
        }
    }

    let request = match &msg {
        Msg::Version => Request::Version,
        Msg::Outputs => Request::Outputs,
        Msg::FocusedWindow => Request::FocusedWindow,
        Msg::FocusedOutput => Request::FocusedOutput,
        Msg::PickWindow => Request::PickWindow,
        Msg::PickColor => Request::PickColor,
        Msg::Action { action } => Request::Action(action.clone()),
        Msg::Output { output, action } => Request::Output {
            output: output.clone(),
            action: action.clone(),
        },
        Msg::Workspaces => Request::Workspaces,
        Msg::Windows { filter, .. } => {
            if *filter == niri_ipc::WindowFilter::default() {
                Request::Windows
            } else {
                Request::WindowsMatching(filter.clone())
            }
        }
        Msg::Layers => Request::Layers,
        Msg::KeyboardLayouts => Request::KeyboardLayouts,
        Msg::EventStream => Request::EventStream,
        Msg::RequestError => Request::ReturnError,
        Msg::OverviewState => Request::OverviewState,
        Msg::Casts => Request::Casts,
        Msg::Agent { action, image, .. } => Request::Agent(prepare_agent_action(action, image)?),
        Msg::RawRequest => {
            let mut buf = Vec::new();
            let mut stdin = std::io::stdin().lock();
            stdin
                .read_until(b'\n', &mut buf)
                .context("error reading from stdin")?;
            serde_json::from_slice(&buf).context("error parsing request JSON from stdin")?
        }
    };

    if print_request {
        let json_str =
            serde_json::to_string(&request).context("error formatting request as JSON")?;
        println!("{json_str}");
        return Ok(());
    }

    let is_event_stream = matches!(request, Request::EventStream);
    let mut socket = Socket::connect().context("error connecting to the niri socket")?;

    let result = socket.send(request);

    // For errors that can be caused by a version mismatch between the running niri instance and
    // the niri msg CLI, we will try to fetch and compare the versions.
    let check_compositor_version = match &result {
        Err(err) => {
            // Response JSON parsing errors.
            matches!(
                err.kind(),
                ErrorKind::InvalidData | ErrorKind::UnexpectedEof
            )
        }
        // Error returned from niri.
        Ok(Err(_)) => true,
        _ => false,
    };

    let compositor_version = if check_compositor_version && !matches!(msg, Msg::Version) {
        // Reconnect to support older niri versions with one request per connection.
        Socket::connect()
            .and_then(|mut socket| socket.send(Request::Version))
            .ok()
    } else {
        None
    };

    // Default SIGPIPE so that our prints don't panic on stdout closing.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }

    // Check for CLI-server version mismatch to add helpful context.
    match compositor_version {
        Some(Ok(Response::Version(compositor_version))) => {
            let cli_version = version();
            if cli_version != compositor_version {
                eprintln!("Running niri compositor has a different version from the niri CLI:");
                eprintln!("Compositor version: {compositor_version}");
                eprintln!("CLI version:        {cli_version}");
                eprintln!("Did you forget to restart niri after an update?");
                eprintln!();
            }
        }
        Some(_) => {
            eprintln!("Unable to get the running niri compositor version.");
            eprintln!("Did you forget to restart niri after an update?");
            eprintln!();
        }
        None => {
            // Communication error, or the original request was already a version request, or the
            // original request had succeeded. Don't add irrelevant context.
        }
    }

    let reply = result.context("error communicating with niri")?;
    let response = reply.map_err(|err_msg| anyhow!(err_msg).context("niri returned an error"))?;

    match msg {
        Msg::RequestError => {
            bail!("unexpected response: expected an error, got {response:?}");
        }
        Msg::Version => {
            let Response::Version(compositor_version) = response else {
                bail!("unexpected response: expected Version, got {response:?}");
            };

            let cli_version = version();

            if json {
                println!(
                    "{}",
                    json!({
                        "compositor": compositor_version,
                        "cli": cli_version,
                    })
                );
                return Ok(());
            }

            if cli_version != compositor_version {
                eprintln!("Running niri compositor has a different version from the niri CLI.");
                eprintln!("Did you forget to restart niri after an update?");
                eprintln!();
            }

            println!("Compositor version: {compositor_version}");
            println!("CLI version:        {cli_version}");
        }
        Msg::Outputs => {
            let Response::Outputs(outputs) = response else {
                bail!("unexpected response: expected Outputs, got {response:?}");
            };

            if json {
                let output =
                    serde_json::to_string(&outputs).context("error formatting response")?;
                println!("{output}");
                return Ok(());
            }

            let mut outputs = outputs
                .into_values()
                .map(|out| (OutputName::from_ipc_output(&out), out))
                .collect::<Vec<_>>();
            outputs.sort_unstable_by(|a, b| a.0.compare(&b.0));

            for (_name, output) in outputs.into_iter() {
                print_output(output)?;
                println!();
            }
        }
        Msg::FocusedWindow => {
            let Response::FocusedWindow(window) = response else {
                bail!("unexpected response: expected FocusedWindow, got {response:?}");
            };

            if json {
                let window = serde_json::to_string(&window).context("error formatting response")?;
                println!("{window}");
                return Ok(());
            }

            if let Some(window) = window {
                print_window(&window);
            } else {
                println!("No window is focused.");
            }
        }
        Msg::Windows { group_by, .. } => {
            let Response::Windows(mut windows) = response else {
                bail!("unexpected response: expected Windows, got {response:?}");
            };

            if json {
                let windows =
                    serde_json::to_string(&windows).context("error formatting response")?;
                println!("{windows}");
                return Ok(());
            }

            if group_by.is_some() {
                let response = socket
                    .send(Request::Workspaces)
                    .context("error querying workspace names")?
                    .map_err(anyhow::Error::msg)?;
                let Response::Workspaces(workspaces) = response else {
                    bail!("unexpected response: expected Workspaces, got {response:?}");
                };
                print!("{}", format_windows_by_workspace(&windows, workspaces));
                return Ok(());
            }

            windows.sort_unstable_by_key(|window| window.id);
            for window in windows {
                print_window(&window);
                println!();
            }
        }
        Msg::Layers => {
            let Response::Layers(mut layers) = response else {
                bail!("unexpected response: expected Layers, got {response:?}");
            };

            if json {
                let layers = serde_json::to_string(&layers).context("error formatting response")?;
                println!("{layers}");
                return Ok(());
            }

            layers.sort_by(|a, b| {
                Ord::cmp(&a.output, &b.output)
                    .then_with(|| Ord::cmp(&a.layer, &b.layer))
                    .then_with(|| Ord::cmp(&a.namespace, &b.namespace))
            });
            let mut iter = layers.iter().peekable();

            let print = |surface: &niri_ipc::LayerSurface| {
                println!("    Surface:");
                println!("      Namespace: \"{}\"", surface.namespace);

                let interactivity = match surface.keyboard_interactivity {
                    niri_ipc::LayerSurfaceKeyboardInteractivity::None => "none",
                    niri_ipc::LayerSurfaceKeyboardInteractivity::Exclusive => "exclusive",
                    niri_ipc::LayerSurfaceKeyboardInteractivity::OnDemand => "on-demand",
                };
                println!("      Keyboard interactivity: {interactivity}");
            };

            let print_layer = |iter: &mut Peekable<slice::Iter<niri_ipc::LayerSurface>>,
                               output: &str,
                               layer| {
                let mut empty = true;
                while let Some(surface) = iter.next_if(|s| s.output == output && s.layer == layer) {
                    empty = false;
                    println!();
                    print(surface);
                }
                if empty {
                    println!(" (empty)\n");
                } else {
                    println!();
                }
            };

            while let Some(surface) = iter.peek() {
                let output = &surface.output;
                println!("Output \"{output}\":");

                print!("  Background layer:");
                print_layer(&mut iter, output, niri_ipc::Layer::Background);

                print!("  Bottom layer:");
                print_layer(&mut iter, output, niri_ipc::Layer::Bottom);

                print!("  Top layer:");
                print_layer(&mut iter, output, niri_ipc::Layer::Top);

                print!("  Overlay layer:");
                print_layer(&mut iter, output, niri_ipc::Layer::Overlay);
            }
        }
        Msg::FocusedOutput => {
            let Response::FocusedOutput(output) = response else {
                bail!("unexpected response: expected FocusedOutput, got {response:?}");
            };

            if json {
                let output = serde_json::to_string(&output).context("error formatting response")?;
                println!("{output}");
                return Ok(());
            }

            if let Some(output) = output {
                print_output(output)?;
            } else {
                println!("No output is focused.");
            }
        }
        Msg::PickWindow => {
            let Response::PickedWindow(window) = response else {
                bail!("unexpected response: expected PickedWindow, got {response:?}");
            };

            if json {
                let window = serde_json::to_string(&window).context("error formatting response")?;
                println!("{window}");
                return Ok(());
            }

            if let Some(window) = window {
                print_window(&window);
            } else {
                println!("No window selected.");
            }
        }
        Msg::PickColor => {
            let Response::PickedColor(color) = response else {
                bail!("unexpected response: expected PickedColor, got {response:?}");
            };

            if json {
                let color = serde_json::to_string(&color).context("error formatting response")?;
                println!("{color}");
                return Ok(());
            }

            if let Some(color) = color {
                let [r, g, b] = color.rgb.map(|v| (v.clamp(0., 1.) * 255.).round() as u8);

                println!("Picked color: rgb({r}, {g}, {b})",);
                println!("Hex: #{r:02x}{g:02x}{b:02x}");
            } else {
                println!("No color was picked.");
            }
        }
        Msg::Action {
            action: Action::ScreenshotWindow { wait: true, .. },
        } => {
            let Response::ScreenshotSaved { path } = response else {
                bail!("unexpected response: expected ScreenshotSaved, got {response:?}");
            };
            if json {
                println!("{}", json!({ "path": path }));
            } else if let Some(path) = path {
                println!("{path}");
            }
        }
        Msg::Action { .. } => {
            let Response::Handled = response else {
                bail!("unexpected response: expected Handled, got {response:?}");
            };
        }
        Msg::Agent { .. } => match response {
            Response::Handled => (),
            Response::AgentReceipt(receipt) => {
                // Receipts are meant for programs, so they're always JSON.
                let output =
                    serde_json::to_string(&receipt).context("error formatting response")?;
                println!("{output}");

                let unchanged = receipt.changed.is_empty()
                    && receipt.popups_opened.is_empty()
                    && receipt.popups_closed.is_empty()
                    && receipt.windows_opened.is_empty()
                    && receipt.windows_closed.is_empty()
                    && receipt.title.is_none();
                if unchanged
                    && matches!(
                        msg,
                        Msg::Agent {
                            require_change: true,
                            ..
                        }
                    )
                {
                    eprintln!("nothing changed");
                    std::process::exit(3);
                }
            }
            Response::AgentLaunched(window) => {
                let output = serde_json::to_string(&window).context("error formatting response")?;
                println!("{output}");
            }
            Response::AgentInfo(info) => {
                let output = serde_json::to_string(&info).context("error formatting response")?;
                println!("{output}");
            }
            Response::AgentCapture(capture) => {
                if let Msg::Agent {
                    action:
                        AgentAction::Capture {
                            id,
                            path: Some(path),
                            ..
                        },
                    ..
                } = &msg
                {
                    return write_agent_capture(*id, path, &capture);
                }

                if json {
                    let output =
                        serde_json::to_string(&capture).context("error formatting response")?;
                    println!("{output}");
                    return Ok(());
                }

                let png = base64::engine::general_purpose::STANDARD
                    .decode(&capture.png_base64)
                    .context("error decoding capture response")?;
                std::io::stdout()
                    .lock()
                    .write_all(&png)
                    .context("error writing capture to stdout")?;
                eprintln!(
                    "origin: {} {}, scale: {}",
                    capture.origin.0, capture.origin.1, capture.scale
                );
            }
            response => {
                bail!("unexpected response: expected Handled, got {response:?}");
            }
        },
        Msg::Output { output, .. } => {
            let Response::OutputConfigChanged(response) = response else {
                bail!("unexpected response: expected OutputConfigChanged, got {response:?}");
            };

            if json {
                let response =
                    serde_json::to_string(&response).context("error formatting response")?;
                println!("{response}");
                return Ok(());
            }

            if response == OutputConfigChanged::OutputWasMissing {
                println!("Output \"{output}\" is not connected.");
                println!("The change will apply when it is connected.");
            }
        }
        Msg::Workspaces => {
            let Response::Workspaces(mut response) = response else {
                bail!("unexpected response: expected Workspaces, got {response:?}");
            };

            if json {
                let response =
                    serde_json::to_string(&response).context("error formatting response")?;
                println!("{response}");
                return Ok(());
            }

            if response.is_empty() {
                println!("No workspaces.");
                return Ok(());
            }

            response.sort_by_key(|ws| ws.idx);
            response.sort_by(|a, b| a.output.cmp(&b.output));

            let mut current_output = if let Some(output) = response[0].output.as_deref() {
                println!("Output \"{output}\":");
                Some(output)
            } else {
                println!("No output:");
                None
            };

            for ws in &response {
                if ws.output.as_deref() != current_output {
                    let output = ws.output.as_deref().context(
                        "invalid response: workspace with no output \
                         following a workspace with an output",
                    )?;
                    current_output = Some(output);
                    println!("\nOutput \"{output}\":");
                }

                let is_active = if ws.is_active { " * " } else { "   " };
                let idx = ws.idx;
                let name = if let Some(name) = ws.name.as_deref() {
                    format!(" \"{name}\"")
                } else {
                    String::new()
                };
                println!("{is_active}{idx}{name}");
            }
        }
        Msg::KeyboardLayouts => {
            let Response::KeyboardLayouts(response) = response else {
                bail!("unexpected response: expected KeyboardLayouts, got {response:?}");
            };

            if json {
                let response =
                    serde_json::to_string(&response).context("error formatting response")?;
                println!("{response}");
                return Ok(());
            }

            let KeyboardLayouts { names, current_idx } = response;
            let current_idx = usize::from(current_idx);

            println!("Keyboard layouts:");
            for (idx, name) in names.iter().enumerate() {
                let is_active = if idx == current_idx { " * " } else { "   " };
                println!("{is_active}{idx} {name}");
            }
        }
        Msg::EventStream => {
            let Response::Handled = response else {
                bail!("unexpected response: expected Handled, got {response:?}");
            };

            if !json {
                println!("Started reading events.");
            }

            let mut read_event = socket.read_events();
            loop {
                let event = read_event().context("error reading event from niri")?;

                if json {
                    let event = serde_json::to_string(&event).context("error formatting event")?;
                    println!("{event}");
                    continue;
                }

                match event {
                    Event::WorkspacesChanged { workspaces } => {
                        println!("Workspaces changed: {workspaces:?}");
                    }
                    Event::WorkspaceUrgencyChanged { id, urgent } => {
                        println!("Workspace {id}: urgency changed to {urgent}");
                    }
                    Event::WorkspaceActivated { id, focused } => {
                        let word = if focused { "focused" } else { "activated" };
                        println!("Workspace {word}: {id}");
                    }
                    Event::WorkspaceActiveWindowChanged {
                        workspace_id,
                        active_window_id,
                    } => {
                        println!(
                            "Workspace {workspace_id}: \
                             active window changed to {active_window_id:?}"
                        );
                    }
                    Event::WindowsChanged { windows } => {
                        println!("Windows changed: {windows:?}");
                    }
                    Event::WindowOpenedOrChanged { window } => {
                        println!("Window opened or changed: {window:?}");
                    }
                    Event::WindowClosed { id } => {
                        println!("Window closed: {id}");
                    }
                    Event::WindowFocusChanged { id } => {
                        println!("Window focus changed: {id:?}");
                    }
                    Event::WindowFocusTimestampChanged {
                        id,
                        focus_timestamp,
                    } => {
                        println!("Window {id}: focus timestamp changed to {focus_timestamp:?}");
                    }
                    Event::WindowUrgencyChanged { id, urgent } => {
                        println!("Window {id}: urgency changed to {urgent}");
                    }
                    Event::WindowLayoutsChanged { changes } => {
                        println!("Window layouts changed: {changes:?}");
                    }
                    Event::KeyboardLayoutsChanged { keyboard_layouts } => {
                        println!("Keyboard layouts changed: {keyboard_layouts:?}");
                    }
                    Event::KeyboardLayoutSwitched { idx } => {
                        println!("Keyboard layout switched: {idx}");
                    }
                    Event::OverviewOpenedOrClosed { is_open: opened } => {
                        println!("Overview toggled: {opened}");
                    }
                    Event::ConfigLoaded { failed } => {
                        let status = if failed {
                            "with an error"
                        } else {
                            "successfully"
                        };
                        println!("Config loaded {status}");
                    }
                    Event::ScreenshotCaptured { path } => {
                        let mut parts = vec![];
                        parts.push("copied to clipboard".to_string());
                        if let Some(path) = &path {
                            parts.push(format!("saved to {path}"));
                        }
                        let description = parts.join(" and ");
                        println!("Screenshot captured: {description}");
                    }
                    Event::CastsChanged { casts } => {
                        println!("Casts changed: {casts:?}");
                    }
                    Event::CastStartedOrChanged { cast } => {
                        println!("Cast started or changed: {cast:?}");
                    }
                    Event::CastStopped { stream_id } => {
                        println!("Cast stopped: stream id {stream_id}");
                    }
                    Event::TouchpadToggled { on } => {
                        println!("Touchpad enabled: {on}");
                    }
                }
            }
        }
        Msg::OverviewState => {
            let Response::OverviewState(response) = response else {
                bail!("unexpected response: expected Overview, got {response:?}");
            };

            if json {
                let response =
                    serde_json::to_string(&response).context("error formatting response")?;
                println!("{response}");
                return Ok(());
            }

            let Overview { is_open } = response;
            if is_open {
                println!("Overview is open.");
            } else {
                println!("Overview is closed.");
            }
        }
        Msg::Casts => {
            let Response::Casts(mut casts) = response else {
                bail!("unexpected response: expected Casts, got {response:?}");
            };

            if json {
                let casts = serde_json::to_string(&casts).context("error formatting response")?;
                println!("{casts}");
                return Ok(());
            }

            if casts.is_empty() {
                println!("No screencasts.");
                return Ok(());
            }

            casts.sort_by_key(|c| (c.session_id, c.stream_id));
            for cast in casts {
                print_cast(&cast);
                println!();
            }
        }
        Msg::RawRequest => {
            let output = serde_json::to_string(&response).context("error formatting response")?;
            println!("{output}");

            if is_event_stream {
                let mut read_event = socket.read_events();
                loop {
                    let event = read_event().context("error reading event from niri")?;
                    let event = serde_json::to_string(&event).context("error formatting event")?;
                    println!("{event}");
                }
            }
        }
    }

    Ok(())
}

fn print_output(output: Output) -> anyhow::Result<()> {
    let Output {
        name,
        make,
        model,
        serial,
        physical_size,
        modes,
        current_mode,
        is_custom_mode,
        vrr_supported,
        vrr_enabled,
        logical,
        max_bpc,
    } = output;

    let serial = serial.as_deref().unwrap_or("Unknown");
    println!(r#"Output "{make} {model} {serial}" ({name})"#);

    let print_qualifier = |is_preferred: bool, is_current: bool, is_custom_mode: bool| {
        let mut qualifier = Vec::new();
        if is_current {
            qualifier.push("current");
            if is_custom_mode {
                qualifier.push("custom");
            };
        };

        if is_preferred {
            qualifier.push("preferred");
        };

        if qualifier.is_empty() {
            String::new()
        } else {
            format!(" ({})", qualifier.join(", "))
        }
    };

    if let Some(current) = current_mode {
        let mode = *modes
            .get(current)
            .context("invalid response: current mode does not exist")?;
        let Mode {
            width,
            height,
            refresh_rate,
            is_preferred,
        } = mode;
        let refresh = refresh_rate as f64 / 1000.;

        // This is technically the current mode, but the println below already specifies that.
        let qualifier = print_qualifier(is_preferred, false, is_custom_mode);
        println!("  Current mode: {width}x{height} @ {refresh:.3} Hz{qualifier}");
    } else {
        println!("  Disabled");
    }

    if vrr_supported {
        let enabled = if vrr_enabled { "enabled" } else { "disabled" };
        println!("  Variable refresh rate: supported, {enabled}");
    } else {
        println!("  Variable refresh rate: not supported");
    }

    if let Some((width, height)) = physical_size {
        println!("  Physical size: {width}x{height} mm");
    } else {
        println!("  Physical size: unknown");
    }

    if let Some(logical) = logical {
        let LogicalOutput {
            x,
            y,
            width,
            height,
            scale,
            transform,
        } = logical;
        println!("  Logical position: {x}, {y}");
        println!("  Logical size: {width}x{height}");
        println!("  Scale: {scale}");

        let transform = match transform {
            Transform::Normal => "normal",
            Transform::_90 => "90° counter-clockwise",
            Transform::_180 => "180°",
            Transform::_270 => "270° counter-clockwise",
            Transform::Flipped => "flipped horizontally",
            Transform::Flipped90 => "90° counter-clockwise, flipped horizontally",
            Transform::Flipped180 => "flipped vertically",
            Transform::Flipped270 => "270° counter-clockwise, flipped horizontally",
        };
        println!("  Transform: {transform}");
    }

    if let Some(max_bpc) = max_bpc {
        println!("  Max bits per channel: {max_bpc}");
    }

    println!("  Available modes:");
    for (idx, mode) in modes.into_iter().enumerate() {
        let Mode {
            width,
            height,
            refresh_rate,
            is_preferred,
        } = mode;
        let refresh = refresh_rate as f64 / 1000.;

        let is_current = Some(idx) == current_mode;
        let qualifier = print_qualifier(is_preferred, is_current, is_custom_mode);

        println!("    {width}x{height}@{refresh:.3}{qualifier}");
    }
    Ok(())
}

fn format_windows_by_workspace(
    windows: &[Window],
    mut workspaces: Vec<niri_ipc::Workspace>,
) -> String {
    use std::collections::BTreeMap;
    use std::fmt::Write as _;

    let mut groups = BTreeMap::<Option<u64>, Vec<&Window>>::new();
    for window in windows {
        groups.entry(window.workspace_id).or_default().push(window);
    }
    workspaces.sort_by(|a, b| (&a.output, a.idx, a.id).cmp(&(&b.output, b.idx, b.id)));
    let mut text = String::new();
    let mut write_group = |heading: String, mut windows: Vec<&Window>| {
        writeln!(text, "{heading}").unwrap();
        windows.sort_unstable_by_key(|window| window.id);
        for window in windows {
            writeln!(
                text,
                "  {}  {:?}  {:?}{}{}{}",
                window.id,
                window.app_id.as_deref().unwrap_or("(unset)"),
                window.title.as_deref().unwrap_or("(unset)"),
                if window.is_focused { " [focused]" } else { "" },
                if window.is_floating {
                    " [floating]"
                } else {
                    ""
                },
                if window.is_urgent { " [urgent]" } else { "" },
            )
            .unwrap();
        }
        text.push('\n');
    };
    for workspace in workspaces {
        if let Some(windows) = groups.remove(&Some(workspace.id)) {
            let name = workspace
                .name
                .map(|name| format!(" {name:?}"))
                .unwrap_or_default();
            write_group(
                format!(
                    "{} / Workspace {}{} (ID {})",
                    workspace.output.as_deref().unwrap_or("No output"),
                    workspace.idx,
                    name,
                    workspace.id
                ),
                windows,
            );
        }
    }
    // Workspace metadata is queried separately and may have changed since the window query.
    // Keep windows with missing metadata rather than dropping or misclassifying them.
    for (id, windows) in groups {
        let heading = match id {
            Some(id) => format!("Workspace ID {id} (metadata unavailable)"),
            None => String::from("No workspace"),
        };
        write_group(heading, windows);
    }
    text
}

fn print_window(window: &Window) {
    let focused = if window.is_focused { " (focused)" } else { "" };
    let urgent = if window.is_urgent { " (urgent)" } else { "" };
    println!("Window ID {}:{focused}{urgent}", window.id);

    if let Some(title) = &window.title {
        println!("  Title: \"{title}\"");
    } else {
        println!("  Title: (unset)");
    }

    if let Some(app_id) = &window.app_id {
        println!("  App ID: \"{app_id}\"");
    } else {
        println!("  App ID: (unset)");
    }

    println!(
        "  Is floating: {}",
        if window.is_floating { "yes" } else { "no" }
    );
    println!("  Follow mode: {}", window.follow_mode);
    if let Some(pinned) = window.pinned {
        println!("  Pinned: {}", if pinned { "yes" } else { "no" });
    }
    if window.is_agent {
        println!("  Is agent: yes");
    }

    if let Some(pid) = window.pid {
        println!("  PID: {pid}");
    } else {
        println!("  PID: (unknown)");
    }

    if let Some(workspace_id) = window.workspace_id {
        println!("  Workspace ID: {workspace_id}");
    } else {
        println!("  Workspace ID: (none)");
    }

    let WindowLayout {
        pos_in_scrolling_layout,
        tile_size,
        window_size,
        tile_pos_in_workspace_view,
        window_offset_in_tile,
    } = window.layout;

    println!("  Layout:");
    println!(
        "    Tile size: {} x {}",
        fmt_rounded(tile_size.0),
        fmt_rounded(tile_size.1)
    );

    if let Some(pos) = pos_in_scrolling_layout {
        println!("    Scrolling position: column {}, tile {}", pos.0, pos.1);
    }

    if let Some(pos) = tile_pos_in_workspace_view {
        println!(
            "    Workspace-view position: {}, {}",
            fmt_rounded(pos.0),
            fmt_rounded(pos.1)
        );
    }

    println!("    Window size: {} x {}", window_size.0, window_size.1);
    println!(
        "    Window offset in tile: {} x {}",
        fmt_rounded(window_offset_in_tile.0),
        fmt_rounded(window_offset_in_tile.1)
    );
}

fn print_cast(cast: &Cast) {
    let active = if cast.is_active { "" } else { " (inactive)" };
    println!("Cast stream ID {}:{active}", cast.stream_id);
    println!("  Session ID: {}", cast.session_id);

    let kind = match cast.kind {
        CastKind::PipeWire => "PipeWire",
        CastKind::WlrScreencopy => "wlr-screencopy",
        CastKind::ExtImageCopyCapture => "ext-image-copy-capture",
        CastKind::ExtImageCopyCaptureCursor => "ext-image-copy-capture (cursor)",
    };
    println!("  Kind: {kind}");

    match &cast.target {
        CastTarget::Nothing {} => {
            println!("  Target: nothing (cleared)");
        }
        CastTarget::Output { name } => {
            println!("  Target: output \"{name}\"");
        }
        CastTarget::Window { id } => {
            println!("  Target: window {id}");
        }
    }

    if cast.is_dynamic_target {
        println!("  Dynamic cast target");
    }

    if let Some(pid) = cast.pid {
        println!("  PID: {pid}");
    }

    if let Some(node_id) = cast.pw_node_id {
        println!("  PipeWire node ID: {node_id}");
    }
}

fn fmt_rounded(x: f64) -> String {
    let r = x.round();
    if (r - x).abs() <= 0.005 {
        format!("{r}")
    } else {
        format!("{x:.2}")
    }
}

fn ensure_absolute_path(path: &mut String) -> anyhow::Result<()> {
    let p = Path::new(path);
    if p.is_relative() {
        let mut cwd = env::current_dir().context("error getting current working directory")?;
        cwd.push(p);
        match cwd.into_os_string().into_string() {
            Ok(absolute) => *path = absolute,
            Err(cwd) => bail!("couldn't convert absolute path to string: {cwd:?}"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use insta::assert_snapshot;

    use super::*;

    #[test]
    fn window_selection_grouping_preserves_unknown_and_unassigned_windows() {
        let window = |id, workspace_id| {
            serde_json::from_value(json!({
                "id": id, "workspace_id": workspace_id, "title": "hello\nworld", "app_id": "test",
                "pid": null, "is_focused": false, "is_floating": false, "is_urgent": false,
                "focus_timestamp": null,
                "layout": {"pos_in_scrolling_layout": null, "tile_size": [100, 100],
                    "window_size": [100, 100], "tile_pos_in_workspace_view": null,
                    "window_offset_in_tile": [0, 0]}
            }))
            .unwrap()
        };
        let workspace = |id, output| {
            serde_json::from_value(json!({
                "id": id, "idx": 1, "name": null, "output": output,
                "is_urgent": false, "is_active": true, "is_focused": false, "active_window_id": null
            }))
            .unwrap()
        };
        let text = format_windows_by_workspace(
            &[
                window(3, Some(20)),
                window(2, Some(10)),
                window(1, Some(10)),
                window(4, Some(99)),
                window(5, None),
            ],
            vec![workspace(20, "DP-2"), workspace(10, "DP-1")],
        );
        assert_snapshot!(text, @r#"
        DP-1 / Workspace 1 (ID 10)
          1  "test"  "hello\nworld"
          2  "test"  "hello\nworld"

        DP-2 / Workspace 1 (ID 20)
          3  "test"  "hello\nworld"

        No workspace
          5  "test"  "hello\nworld"

        Workspace ID 99 (metadata unavailable)
          4  "test"  "hello\nworld"
        "#);
    }

    #[test]
    fn test_fmt_rounded() {
        assert_snapshot!(fmt_rounded(1.9), @"1.90");
        assert_snapshot!(fmt_rounded(1.994), @"1.99");
        assert_snapshot!(fmt_rounded(1.996), @"2");
        assert_snapshot!(fmt_rounded(2.0), @"2");
        assert_snapshot!(fmt_rounded(2.004), @"2");
        assert_snapshot!(fmt_rounded(2.006), @"2.01");
        assert_snapshot!(fmt_rounded(2.1), @"2.10");
    }
}

/// Where a capture written with `agent capture --path` sits in its window, saved next to the PNG.
#[derive(serde::Serialize, serde::Deserialize)]
struct AgentCaptureInfo {
    id: u64,
    path: PathBuf,
    width: u32,
    height: u32,
    /// Window coordinates of the image's top-left corner.
    origin: (f64, f64),
    /// Image pixels per logical pixel.
    scale: f64,
}

fn agent_capture_info_path(image: &Path) -> PathBuf {
    let mut path = image.as_os_str().to_owned();
    path.push(".json");
    PathBuf::from(path)
}

fn write_agent_capture(id: u64, path: &Path, capture: &AgentCapture) -> anyhow::Result<()> {
    let png = base64::engine::general_purpose::STANDARD
        .decode(&capture.png_base64)
        .context("error decoding capture response")?;
    // Width and height are the first fields of the IHDR chunk.
    let dim = |at: usize| {
        png.get(at..at + 4)
            .map(|b| u32::from_be_bytes(b.try_into().unwrap()))
    };
    let (Some(width), Some(height)) = (dim(16), dim(20)) else {
        bail!("capture response is not a PNG");
    };

    std::fs::write(path, &png).with_context(|| format!("error writing {path:?}"))?;

    let info = AgentCaptureInfo {
        id,
        path: std::path::absolute(path).unwrap_or_else(|_| path.to_owned()),
        width,
        height,
        origin: capture.origin,
        scale: capture.scale,
    };
    let json = serde_json::to_string(&info).context("error formatting capture info")?;
    let info_path = agent_capture_info_path(path);
    std::fs::write(&info_path, &json).with_context(|| format!("error writing {info_path:?}"))?;

    println!("{json}");
    Ok(())
}

/// Resolves the CLI conveniences of an agent action before sending it.
fn prepare_agent_action(
    action: &AgentAction,
    image: &Option<PathBuf>,
) -> anyhow::Result<AgentAction> {
    let mut action = action.clone();

    if let AgentAction::Type { text, .. } = &mut action {
        if text == "-" {
            text.clear();
            std::io::stdin()
                .read_to_string(text)
                .context("error reading text from stdin")?;
        }
    }

    let Some(image) = image else {
        return Ok(action);
    };

    let info_path = agent_capture_info_path(image);
    let info = std::fs::read(&info_path).with_context(|| {
        format!("error reading {info_path:?}; was the image made with `capture --path`?")
    })?;
    let info: AgentCaptureInfo =
        serde_json::from_slice(&info).with_context(|| format!("error parsing {info_path:?}"))?;

    let (id, x, y) = match &mut action {
        AgentAction::Move { id, x, y }
        | AgentAction::Click { id, x, y, .. }
        | AgentAction::Button { id, x, y, .. }
        | AgentAction::Scroll { id, x, y, .. } => (id, x, y),
        _ => bail!("--image only applies to move, click, button and scroll"),
    };
    if *id != info.id {
        bail!(
            "{image:?} is a capture of window {}, not window {id}",
            info.id
        );
    }

    // Pixel centers, so that pixel (0, 0) maps to the middle of its area.
    *x = info.origin.0 + (*x + 0.5) / info.scale;
    *y = info.origin.1 + (*y + 0.5) / info.scale;

    Ok(action)
}

/// Finds the socket of a running niri for when NIRI_SOCKET isn't set.
///
/// Sockets are named `niri.<wayland display>.<pid>.sock`. Prefers the instance for WAYLAND_DISPLAY,
/// then the only one running, then the only session instance among several (nested ones aside).
fn find_niri_socket() -> Option<PathBuf> {
    let dir = env::var_os("XDG_RUNTIME_DIR")?;
    let wayland_display = env::var("WAYLAND_DISPLAY").ok().filter(|d| !d.is_empty());

    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(rest) = name
            .strip_prefix("niri.")
            .and_then(|r| r.strip_suffix(".sock"))
        else {
            continue;
        };
        let Some((display, pid)) = rest.rsplit_once('.') else {
            continue;
        };
        // Skip sockets left behind by an instance that's gone.
        let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) else {
            continue;
        };
        let is_session = cmdline.split(|b| *b == 0).any(|arg| arg == b"--session");
        found.push((display.to_owned(), is_session, entry.path()));
    }

    if let Some(display) = wayland_display {
        if let Some((_, _, path)) = found.iter().find(|(d, _, _)| *d == display) {
            return Some(path.clone());
        }
    }
    if found.len() == 1 {
        return found.pop().map(|(_, _, path)| path);
    }
    let mut sessions = found.into_iter().filter(|(_, is_session, _)| *is_session);
    match (sessions.next(), sessions.next()) {
        (Some((_, _, path)), None) => Some(path),
        _ => None,
    }
}
