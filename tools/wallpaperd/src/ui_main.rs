mod ui_args;

use clap::Parser;
use ui_args::UiArgs;

fn main() -> anyhow::Result<()> {
    let UiArgs { page, diagnose } = UiArgs::parse();
    wallpaper_ui::run(page, diagnose)
}
