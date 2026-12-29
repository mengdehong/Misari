"""Build and install Misari for the current user, without restarting the desktop."""
import argparse
import ctypes
import json
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = ROOT / "tools/wallpaperd/Cargo.toml"


def target_directory(manifest):
    result = subprocess.run(
        ["cargo", "metadata", "--offline", "--no-deps", "--format-version", "1"],
        cwd=manifest.parent, check=True, capture_output=True, text=True,
    )
    return Path(json.loads(result.stdout)["target_directory"])


def steam_library(target, profile):
    output = target / profile
    direct = output / "libsteam_api.so"
    if direct.is_file():
        return direct
    built = [
        library
        for pattern in ("steamworks-sys-*/out/libsteam_api.so", "steamworks-sys/*/out/libsteam_api.so")
        for library in (output / "build").glob(pattern)
        if library.is_file()
    ]
    if len(built) == 1:
        return built[0]

    import tomllib
    lock = tomllib.loads(MANIFEST.with_name("Cargo.lock").read_text())
    version = next(p["version"] for p in lock["package"] if p["name"] == "steamworks-sys")
    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    candidates = sorted((cargo_home / "registry/src").glob(
        f"*/steamworks-sys-{version}/lib/steam/redistributable_bin/linux64/libsteam_api.so"
    ))
    if not candidates:
        raise RuntimeError("找不到此构建使用的 Steam SDK 运行库，请先构建启用 ui 的 wallpaperd。")
    return candidates[0]


def install_dependencies(profile, skip_build, dry_run):
    if not shutil.which("pacman") or not shutil.which("makepkg"):
        raise RuntimeError("--install-deps 需要 Arch Linux 的 pacman 和 makepkg。")
    requirements = {"base-devel"} if not skip_build else set()
    if skip_build and profile == "release" and not (shutil.which("strip") or shutil.which("llvm-strip")):
        requirements.add("binutils")
    arch_suffix = f"_{os.uname().machine}"
    for recipe in ("misari-git", "wallpaperd-git"):
        fields = {"depends"}
        if not skip_build:
            fields.add("makedepends")
        if recipe == "wallpaperd-git":
            fields.add("optdepends")
        info = subprocess.check_output(
            ["makepkg", "--printsrcinfo"], cwd=ROOT / "packaging" / recipe, text=True,
        )
        for line in info.splitlines():
            field, _, requirement = line.strip().partition(" = ")
            if field.removesuffix(arch_suffix) in fields:
                requirements.add(requirement.partition(": ")[0])

    checked = subprocess.run(
        ["pacman", "-T", "--", *sorted(requirements)], stdout=subprocess.PIPE, text=True,
    )
    if checked.returncode not in (0, 127):
        checked.check_returncode()
    missing = checked.stdout.splitlines()
    if missing:
        command = ["sudo", "pacman", "-S", "--needed", "--asdeps", "--", *missing]
        print(shlex.join(command), flush=True)
        if not dry_run:
            subprocess.run(command, check=True)


def check_shaderc():
    for name in ("libshaderc_shared.so.1", "libshaderc_shared.so", "libshaderc.so.1", "libshaderc.so"):
        try:
            getattr(ctypes.CDLL(name), "shaderc_compiler_initialize")
        except (OSError, AttributeError):
            continue
        return
    raise RuntimeError("Scene 渲染需要 shaderc 运行库。Arch Linux 可用 ./install.sh --install-deps 安装。")


def atomic_write(destination, content, mode=0o644):
    destination.parent.mkdir(parents=True, exist_ok=True)
    fd, temporary = tempfile.mkstemp(prefix=f".{destination.name}.", dir=destination.parent)
    try:
        with os.fdopen(fd, "wb") as output:
            output.write(content)
        os.chmod(temporary, mode)
        os.replace(temporary, destination)
    finally:
        Path(temporary).unlink(missing_ok=True)


def atomic_copy(source, destination, mode, *, strip_program=None):
    destination.parent.mkdir(parents=True, exist_ok=True)
    fd, temporary = tempfile.mkstemp(prefix=f".{destination.name}.", dir=destination.parent)
    os.close(fd)
    try:
        if strip_program:
            subprocess.run([strip_program, "--strip-debug", "-o", temporary, source], check=True)
        else:
            shutil.copyfile(source, temporary)
        os.chmod(temporary, mode)
        os.replace(temporary, destination)
    finally:
        Path(temporary).unlink(missing_ok=True)


def desktop_argument(value):
    # Desktop Exec uses its own quoting rules, not shell single quotes.
    return '"' + value.replace("\\", "\\\\").replace('"', '\\"').replace("`", "\\`").replace("$", "\\$").replace("%", "%%") + '"'


def main():
    parser = argparse.ArgumentParser(description="构建并安装 Misari 和壁纸客户端（含 Web 支持）")
    parser.add_argument("--profile", choices=("release", "debug"), default="release")
    parser.add_argument("--prefix", type=Path, default=Path.home() / ".local")
    parser.add_argument("--target-dir", type=Path)
    parser.add_argument("--skip-build", action="store_true", help="安装已有构建产物")
    parser.add_argument("--install-deps", action="store_true", help="用 pacman 补齐 Arch 依赖及 wallpaperd 视频加速插件")
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args()
    prefix = args.prefix.expanduser().resolve()
    if args.install_deps:
        install_dependencies(args.profile, args.skip_build, args.dry_run)
    manifests = [ROOT / "niri/Cargo.toml", MANIFEST]
    commands = []
    for manifest, binary in zip(manifests, ("niri", "wallpaperd")):
        command = ["cargo", "build", "--locked"]
        if args.profile == "release":
            command.append("--release")
        if args.target_dir:
            command.extend(["--target-dir", str(args.target_dir.expanduser().resolve())])
        command.extend(["--bin", binary])
        if manifest == MANIFEST:
            command.extend(["--features", "ui,web", "--bin", "wallpaperd-ui"])
        commands.append((manifest.parent, command))
    if args.dry_run:
        for directory, command in commands:
            print(f"cd {shlex.quote(str(directory))} && {shlex.join(command)}")
        print(f"安装目录：{prefix}；跳过构建：{args.skip_build}")
        return
    check_shaderc()
    strip_program = None
    if args.profile == "release":
        strip_program = shutil.which("strip") or shutil.which("llvm-strip")
        if not strip_program:
            raise RuntimeError("安装 release 版本需要 strip 或 llvm-strip，以移除 libcef.so 的调试信息。")
    if not args.skip_build:
        for directory, command in commands:
            subprocess.run(command, cwd=directory, check=True)
    targets = [args.target_dir.expanduser().resolve() if args.target_dir else target_directory(manifest) for manifest in manifests]
    target = targets[1]
    binaries = {
        "niri": targets[0] / args.profile / "niri",
        "wallpaperd-ui": target / args.profile / "wallpaperd-ui",
        "wallpaperd": target / args.profile / "wallpaperd",
    }
    for name, path in binaries.items():
        if not path.is_file():
            raise RuntimeError(f"尚未构建 {name}：{path}")
    library = steam_library(target, args.profile)
    env = dict(os.environ)
    library_path = env.get("LD_LIBRARY_PATH")
    env["LD_LIBRARY_PATH"] = os.pathsep.join(
        [str(library.parent), library_path] if library_path else [str(library.parent)]
    )
    for command in ([binaries["wallpaperd"], "ui"], [binaries["wallpaperd-ui"]]):
        result = subprocess.run([*command, "--help"], env=env, stdout=subprocess.DEVNULL)
        if result.returncode:
            raise RuntimeError(f"{command[0].name} 无法运行 UI，请重新构建后安装。")
    wallpaperd = prefix / "bin/wallpaperd"
    runtime = prefix / "lib/wallpaperd"
    cef = runtime / "web"
    cef_source = target / args.profile
    if not (cef_source / "libcef.so").is_file():
        cef_source = cef_source / "build"
    runtime_files = [
        "libcef.so", "libvk_swiftshader.so", "libvulkan.so.1",
        "chrome_100_percent.pak", "chrome_200_percent.pak", "resources.pak",
        "icudtl.dat", "v8_context_snapshot.bin", "vk_swiftshader_icd.json",
        "chrome-sandbox", "LICENSE.txt", "CREDITS.html",
    ]
    for name in runtime_files + ["locales/en-US.pak"]:
        if not (cef_source / name).is_file():
            raise RuntimeError(f"缺少 Web 运行库文件：{cef_source / name}，请先构建启用 web 的 wallpaperd。")
    for name in runtime_files:
        atomic_copy(
            cef_source / name,
            cef / name,
            0o755 if name == "chrome-sandbox" else 0o644,
            strip_program=strip_program if name == "libcef.so" else None,
        )
    for source in (cef_source / "locales").glob("*.pak"):
        atomic_copy(source, cef / "locales" / source.name, 0o644)
    atomic_copy(library, runtime / "libsteam_api.so", 0o755)
    atomic_copy(ROOT / "tools/wallpaperd/crates/wallpaper-ui/assets/lucide/LICENSE", runtime / "LICENSE.lucide", 0o644)
    for name, source in binaries.items():
        atomic_copy(source, prefix / "bin" / name, 0o755)
    desktop = (ROOT / "packaging/misari-wallpaper.desktop").read_text()
    desktop = desktop.replace("Exec=wallpaperd ", f"Exec={desktop_argument(str(wallpaperd))} ")
    atomic_write(prefix / "share/applications/io.misari.wallpaper.desktop", desktop.encode())
    atomic_copy(ROOT / "packaging/misari-wallpaper.svg", prefix / "share/icons/hicolor/scalable/apps/io.misari.wallpaper.svg", 0o644)

    # Remove files installed by earlier wallpaper releases.
    (prefix / "bin/misari-wallpaper").unlink(missing_ok=True)
    old_app = prefix / "lib/misari-wallpaper"
    if old_app.is_dir() and not old_app.is_symlink():
        for name in ("misari-wallpaper", "wallpaperd", "libsteam_api.so", "LICENSE.lucide"):
            (old_app / name).unlink(missing_ok=True)
        if not any(old_app.iterdir()):
            old_app.rmdir()

    resources = ROOT / "niri/resources"
    atomic_copy(resources / "niri-agent-ui", prefix / "bin/niri-agent-ui", 0o755)
    session = (resources / "niri-session").read_text().replace("exec niri --session", f"exec {shlex.quote(str(prefix / 'bin/niri'))} --session")
    atomic_write(prefix / "bin/niri-session", session.encode(), 0o755)
    session_desktop = (resources / "niri.desktop").read_text().replace("Name=Niri", "Name=Misari")
    session_desktop = session_desktop.replace("Exec=niri-session", f"Exec={desktop_argument(str(prefix / 'bin/niri-session'))}")
    atomic_write(prefix / "share/wayland-sessions/misari.desktop", session_desktop.encode())
    desktop = (resources / "rs.bxt.niri.desktop").read_text().replace("Exec=niri", f"Exec={desktop_argument(str(prefix / 'bin/niri'))}")
    atomic_write(prefix / "share/applications/rs.bxt.niri.desktop", desktop.encode())
    atomic_copy(resources / "niri.png", prefix / "share/icons/hicolor/256x256/apps/niri.png", 0o644)
    atomic_copy(resources / "niri.svg", prefix / "share/icons/hicolor/scalable/apps/niri.svg", 0o644)
    units = prefix / "share/systemd/user"
    for name, source, arguments in (
        ("niri", resources / "niri.service", "--session"),
        ("wallpaperd", ROOT / "tools/wallpaperd/configs/wallpaperd.service", "serve"),
    ):
        executable = str(prefix / "bin" / name).replace("\\", "\\\\").replace('"', '\\"').replace("%", "%%").replace("$", "$$")
        service = "\n".join(
            f'ExecStart="{executable}" {arguments}' if line.startswith("ExecStart=") else line
            for line in source.read_text().splitlines()
        ) + "\n"
        atomic_write(units / f"{name}.service", service.encode())
    atomic_copy(resources / "niri-shutdown.target", units / "niri-shutdown.target", 0o644)
    atomic_copy(resources / "niri-portals.conf", prefix / "share/xdg-desktop-portal/niri-portals.conf", 0o644)
    updater = shutil.which("update-desktop-database")
    if updater:
        subprocess.run([updater, str(prefix / "share/applications")], check=False, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if prefix == Path.home() / ".local" and shutil.which("systemctl"):
        subprocess.run(["systemctl", "--user", "daemon-reload"], check=False)
    print(f"安装完成：{prefix}。当前桌面和服务保持运行。")
    print(f"登录器会话入口：{prefix / 'share/wayland-sessions/misari.desktop'}")


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, subprocess.CalledProcessError, StopIteration) as error:
        print(f"安装失败：{error}", file=sys.stderr)
        sys.exit(1)
