use super::*;

#[test]
#[ignore = "requires a Wayland session and WALLPAPERD_TEST_NIRI"]
fn policy_updates_preserve_other_settings() {
    use std::{
        io::{BufRead, BufReader, Write},
        os::unix::net::UnixStream,
    };

    let rig = Rig::new();
    for patch in [
        r#"{"pause_on_battery":true}"#,
        r#"{"mute_on_other_audio":false}"#,
    ] {
        let mut client =
            UnixStream::connect(rig.root().join("run/misari/wallpaperd.sock")).unwrap();
        writeln!(
            client,
            r#"{{"api":1,"method":"set_policy","params":{patch}}}"#
        )
        .unwrap();
        let mut response = String::new();
        BufReader::new(client).read_line(&mut response).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&response).unwrap()["ok"],
            true
        );
    }
    let status = rig.ok(&["status"]);
    assert_eq!(status["state"]["policy_settings"]["pause_on_battery"], true);
    assert_eq!(
        status["state"]["policy_settings"]["mute_on_other_audio"],
        false
    );
}

#[test]
#[ignore = "requires a Wayland session and WALLPAPERD_TEST_NIRI"]
fn restart_engine_restores_wallpaper_and_leaves_released_output_empty() {
    let mut rig = Rig::new();
    let image = rig.root().join("blue.png");
    RgbaImage::from_pixel(8, 8, Rgba([0, 0, 255, 255]))
        .save(&image)
        .unwrap();
    rig.set(&image, "cut", 24);
    rig.ok(&["pause", "--output", "winit"]);
    let before = rig.ok(&["status"])["state"]["outputs"]["winit"].clone();
    assert_eq!(
        rig.ok(&["restart-engine", "--output", "winit"])["output"],
        "winit"
    );
    let after = &rig.ok(&["status"])["state"]["outputs"]["winit"];
    assert_ne!(before["revision"], after["revision"]);
    for key in ["current", "fit", "paused", "fps"] {
        assert_eq!(before[key], after[key], "{key}");
    }
    rig.wait_corner([0, 0, 255]);
    rig.ok(&["release"]);
    assert_eq!(
        rig.ok(&["restart-engine"])["outputs"],
        serde_json::json!([])
    );
    assert!(rig.ok(&["status"])["state"]["outputs"]["winit"]["current"].is_null());
}

#[test]
#[ignore = "requires headless Weston and WALLPAPERD_TEST_NIRI"]
fn static_shm_snapshot_transition_and_worker_recovery() {
    let mut rig = Rig::new();
    let red = rig.root().join("immutable.png");
    let blue = rig.root().join("blue.png");
    RgbaImage::from_pixel(8, 8, Rgba([255, 0, 0, 255]))
        .save(&red)
        .unwrap();
    RgbaImage::from_pixel(8, 8, Rgba([0, 0, 255, 255]))
        .save(&blue)
        .unwrap();
    rig.set(&red, "cut", 60);
    rig.wait_corner([255, 0, 0]);
    let state = rig.wait_state(|state| {
        let output = &state["outputs"]["winit"];
        output["background"]["revision"] == output["revision"]
    });
    let background = image::open(
        state["outputs"]["winit"]["background"]["path"]
            .as_str()
            .unwrap(),
    )
    .unwrap()
    .to_rgba8();
    assert_eq!(background.get_pixel(0, 0).0, [255, 0, 0, 255]);
    fs::write(rig.root().join("niri.kdl"),
        "animations { off; }\nhotkey-overlay { skip-at-startup; }\nlayout { background-color \"transparent\"; }\nlayer-rule { match namespace=\"^wallpaperd$\"; place-within-backdrop true; }\n").unwrap();
    rig.niri_action(&["load-config-file"]);
    rig.niri_action(&["open-overview"]);
    rig.wait_corner([255, 0, 0]);
    rig.niri_action(&["close-overview"]);
    let before = rig.frames();
    thread::sleep(Duration::from_millis(300));
    assert_eq!(
        rig.frames(),
        before,
        "static image must not request frame callbacks"
    );
    fs::remove_file(&red).unwrap();
    let snapshot = rig.ok(&["snapshot"]);
    let pixels = image::open(snapshot["path"].as_str().unwrap())
        .unwrap()
        .to_rgba8();
    assert_eq!(pixels.get_pixel(0, 0).0, [255, 0, 0, 255]);
    rig.set(&blue, "fade", 60);
    rig.wait_corner([0, 0, 255]);
    let state = rig.wait_state(|state| {
        let output = &state["outputs"]["winit"];
        output["background"]["revision"] == output["revision"]
    });
    let background = image::open(
        state["outputs"]["winit"]["background"]["path"]
            .as_str()
            .unwrap(),
    )
    .unwrap()
    .to_rgba8();
    assert_eq!(background.get_pixel(0, 0).0, [0, 0, 255, 255]);
    thread::sleep(Duration::from_millis(300));
    let before = rig.frames();
    thread::sleep(Duration::from_millis(300));
    assert_eq!(
        rig.frames(),
        before,
        "finished transition must return to static SHM"
    );
    let daemon = rig.daemon.as_ref().unwrap().id();
    let children = || {
        fs::read_to_string(format!("/proc/{daemon}/task/{daemon}/children"))
            .unwrap()
            .split_whitespace()
            .map(|pid| pid.parse::<i32>().unwrap())
            .collect::<Vec<_>>()
    };
    let worker = children()
        .into_iter()
        .find(|pid| {
            fs::read(format!("/proc/{pid}/cmdline"))
                .unwrap_or_default()
                .split(|&b| b == 0)
                .any(|arg| arg == b"render-worker")
        })
        .unwrap();
    assert_eq!(unsafe { libc::kill(worker, libc::SIGKILL) }, 0);
    rig.wait_state(|state| state["outputs"]["winit"]["renderer"] == "stopped");
    // During the recovery backoff there is no producer. The supervisor must
    // retain the compositor's last buffer, without a readback or a black gap.
    let frozen = rig.shot();
    assert_eq!(frozen.get_pixel(10, 10).0, [0, 0, 255, 255]);
    rig.wait_state(|state| {
        state["outputs"]["winit"]["backend"] == "image"
            && state["outputs"]["winit"]["pending"].is_null()
            && !children().contains(&worker)
    });
    rig.wait_corner([0, 0, 255]);
    assert_eq!(rig.daemon.as_ref().unwrap().id(), daemon);
    rig.ok(&["release"]);
    rig.wait_state(|state| {
        state["outputs"]["winit"]["current"].is_null()
            && state["outputs"]["winit"]["background"].is_null()
    });
}

#[test]
#[ignore = "requires headless Weston and WALLPAPERD_TEST_NIRI"]
fn library_import_rotation_and_source_safety() {
    use serde_json::json;
    let mut rig = Rig::new();
    let red = rig.root().join("Zebra ' $(literal).png");
    let blue = rig.root().join("aqua.png");
    RgbaImage::from_pixel(32, 32, Rgba([255, 0, 0, 255]))
        .save(&red)
        .unwrap();
    RgbaImage::from_pixel(32, 32, Rgba([0, 0, 255, 255]))
        .save(&blue)
        .unwrap();
    let edit = |rig: &Rig, value: Value| rig.ok(&["library-edit", &value.to_string()]);
    edit(&rig, json!({"action":"import","path":red}));
    edit(&rig, json!({"action":"import","path":blue}));
    edit(&rig, json!({"action":"import","path":red}));
    let catalog = rig.ok(&["list"]);
    let assets = catalog["assets"].as_array().unwrap();
    let id = |path: &Path| {
        assets
            .iter()
            .find(|a| a["path"] == path.to_str().unwrap())
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let red_id = id(&red);
    let blue_id = id(&blue);
    assert_eq!(assets.iter().filter(|a| a["id"] == red_id).count(), 1);
    let playlist = edit(&rig, json!({"action":"create_playlist","name":"工作"}))["created"]
        .as_str()
        .unwrap()
        .to_owned();
    edit(
        &rig,
        json!({"action":"playlist_members","id":playlist,"members":[red_id,blue_id]}),
    );
    let library = rig.ok(&["library"])["library"].clone();
    assert!(
        !rig.cli(&[
            "library-edit",
            &json!({"action":"playlist_members","id":playlist,"members":[red_id,red_id]})
                .to_string()
        ])
        .status
        .success()
    );
    assert_eq!(
        rig.ok(&["library"])["library"],
        library,
        "invalid edits must be atomic"
    );
    rig.ok(&["set", &red_id, "--output", "winit"]);
    let rotation = json!({"source":playlist,"enabled":true,"mode":"ordered","interval_seconds":10,"transition":"cut"});
    rig.ok(&["rotation", &rotation.to_string(), "--output", "winit"]);
    rig.wait_state(|s| {
        s["outputs"]["winit"]["current"] == blue_id && s["outputs"]["winit"]["pending"].is_null()
    });
    rig.wait_corner([0, 0, 255]);
    // No panel or client owns this timer; the daemon advances after the CLI exits.
    rig.wait_state(|s| {
        s["outputs"]["winit"]["current"] == red_id && s["outputs"]["winit"]["pending"].is_null()
    });
    rig.wait_corner([255, 0, 0]);
    edit(&rig, json!({"action":"delete_playlist","id":playlist}));
    assert_eq!(
        rig.ok(&["status"])["state"]["rotations"]["winit"]["settings"]["enabled"],
        false
    );
    edit(&rig, json!({"action":"remove_source","path":red}));
    assert!(
        red.exists() && blue.exists(),
        "management never deletes source files"
    );
    assert!(
        !rig.ok(&["list"])["assets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["id"] == red_id)
    );

    rig.daemon.as_mut().unwrap().kill().unwrap();
    rig.daemon.take().unwrap().wait().unwrap();
    rig.start_daemon();
    assert!(red.exists() && blue.exists());
    assert!(
        !rig.ok(&["list"])["assets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["id"] == red_id),
        "removed sources stay excluded after restart"
    );
}

#[test]
#[ignore = "requires headless Weston and WALLPAPERD_TEST_NIRI"]
fn rust_properties_graph_rollback_pause_and_restore() {
    let mut rig = Rig::new();
    let project = rust_scene_fixture(rig.root());
    let asset = project.to_str().unwrap();
    rig.ok(&["set", asset, "--fit", "stretch", "--fps", "20"]);
    rig.wait_corner([255, 0, 0]);
    let state = rig.ok(&["status"])["state"]["outputs"]["winit"].clone();
    assert_eq!(state["backend"], "rust_scene");
    assert_eq!(state["properties_available"], true);
    // The first candidate frame precedes the playback/resume repaint. Wait
    // for a quiet interval instead of assuming both swaps finish in 150 ms.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut frames = rig.frames();
    let mut quiet_since = Instant::now();
    while quiet_since.elapsed() < Duration::from_millis(400) {
        assert!(
            Instant::now() < deadline,
            "static effect graph never settled"
        );
        thread::sleep(Duration::from_millis(20));
        let current = rig.frames();
        if current != frames {
            frames = current;
            quiet_since = Instant::now();
        }
    }
    thread::sleep(Duration::from_millis(200));
    assert_eq!(
        frames,
        rig.frames(),
        "static effect graphs must stop committing"
    );
    rig.ok(&[
        "set-properties",
        asset,
        r#"{"strength":0.5,"tint":[0,0,1]}"#,
    ]);
    rig.wait_corner([0, 0, 128]);
    let shader = project.join("shaders/tone.frag");
    let original = fs::read(&shader).unwrap();
    fs::write(&shader, b"#error broken replacement").unwrap();
    rig.ok(&["set-properties", asset, r#"{"tint":[1,0,0]}"#]);
    rig.wait_corner([128, 0, 0]); // Uniform edits reuse the compiled shader.
    let failed = rig.cli(&["set-properties", asset, r#"{"style":true,"strength":0.2}"#]);
    assert!(!failed.status.success());
    rig.wait_corner([128, 0, 0]);
    assert_eq!(
        rig.ok(&["properties", asset])["outputs"]["winit"]["values"]["style"],
        false
    );
    fs::write(&shader, original).unwrap();
    rig.ok(&["set-properties", asset, r#"{"style":true}"#]);
    rig.wait_corner([0, 128, 0]);
    rig.ok(&["pause"]);
    thread::sleep(Duration::from_millis(100));
    let paused = rig.shot();
    let frames = rig.frames();
    let snapshot = rig.ok(&["snapshot"]);
    rig.ok(&["set-properties", asset, r#"{"style":false,"strength":1}"#]);
    thread::sleep(Duration::from_millis(150));
    assert_eq!(rig.shot(), paused);
    assert_eq!(rig.frames(), frames);
    assert_eq!(rig.ok(&["snapshot"])["path"], snapshot["path"]);
    rig.ok(&["resume"]);
    rig.wait_corner([255, 0, 0]);
    rig.daemon.as_mut().unwrap().kill().unwrap();
    rig.daemon.take().unwrap().wait().unwrap();
    rig.start_daemon();
    rig.wait_corner([255, 0, 0]);
    assert_eq!(
        rig.ok(&["status"])["state"]["outputs"]["winit"]["backend"],
        "rust_scene"
    );
    let state = rig.root().join("state/misari/wallpaperd/state.json");
    let backup = state.with_extension("backup");
    fs::rename(&state, &backup).unwrap();
    fs::create_dir(&state).unwrap();
    let failed = rig.cli(&["set-properties", asset, r#"{"strength":0.5}"#]);
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("save_failed"));
    rig.wait_corner([128, 0, 0]);
    fs::remove_dir(&state).unwrap();
    fs::rename(&backup, &state).unwrap();
}
