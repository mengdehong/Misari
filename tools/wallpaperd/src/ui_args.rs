#[derive(clap::Parser)]
pub(crate) struct UiArgs {
    /// Open a specific page.
    #[arg(long)]
    pub page: Option<String>,
    /// Print the service and Steam status.
    #[arg(long)]
    pub diagnose: bool,
}
